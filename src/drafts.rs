//! Private working copies. Publishing and removing the exact saved version
//! share the normal revision transaction, including tree and search updates.
use crate::{
    Api, Ctx, Status, access::Access, db::Connection, document, images, library::Tree, psina, store,
};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::HeaderMap,
};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS drafts(
 id TEXT PRIMARY KEY, author TEXT NOT NULL, version BIGINT NOT NULL,
 updated BIGINT NOT NULL, payload TEXT NOT NULL);
 CREATE INDEX IF NOT EXISTS drafts_author ON drafts(author,updated);
 CREATE TABLE IF NOT EXISTS editor_images(
 id TEXT PRIMARY KEY, draft TEXT, page TEXT, mime TEXT NOT NULL,
 CHECK ((draft IS NULL) <> (page IS NULL)));
 CREATE INDEX IF NOT EXISTS images_draft ON editor_images(draft);";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Data {
    pub page_id: Option<String>,
    parent_id: Option<String>,
    section_id: Option<String>,
    space_id: String,
    pub base_revision: i64,
    stamp: String,
    title: String,
    body: String,
}
#[derive(Serialize)]
pub struct Draft {
    id: String,
    version: i64,
    updated: i64,
    #[serde(flatten)]
    pub data: Data,
}
#[derive(Deserialize)]
pub struct Version {
    version: i64,
}

fn decode(r: &crate::db::Row) -> anyhow::Result<Draft> {
    Ok(Draft {
        id: r.get(0)?,
        version: r.get(1)?,
        updated: r.get(2)?,
        data: serde_json::from_str(&r.get::<String>(3)?)?,
    })
}
impl Data {
    fn check(&self, tree: &Tree, a: &Access) -> Api<()> {
        if !matches!(a.role, "owner" | "member") {
            return Err(Status::FORBIDDEN.into());
        }
        tree.editable_target(
            a,
            self.page_id.as_deref(),
            &self.space_id,
            self.parent_id.as_deref(),
        )
    }
    fn encode(&self, db: &Connection, a: &Access) -> Api<String> {
        self.check(&Tree::load(db)?, a)?;
        if self.title.chars().count() > 180
            || self.body.contains('\0')
            || self.title.contains('\0')
            || self.stamp.is_empty()
            || self.base_revision < 0
            || (self.base_revision == 0) != self.page_id.is_none()
            || self.page_id.is_some() && self.parent_id.is_some()
            || self.section_id.is_some() && self.page_id.is_none()
        {
            return Err(Status::BAD_REQUEST.into());
        }
        if let Some(id) = &self.page_id {
            let base = store::version(db, id, self.base_revision)?.ok_or(Status::CONFLICT)?;
            if let Some(s) = &self.section_id
                && !document::has_section(db, &base, s)?
            {
                return Err(Status::NOT_FOUND.into());
            }
        }
        serde_json::to_string(self).map_err(|_| Status::BAD_REQUEST.into())
    }
}
pub fn get(db: &Connection, a: &Access, id: &str) -> Api<Draft> {
    let d = db
        .optional(
            "SELECT id,version,updated,payload FROM drafts WHERE author=? AND id=?",
            params![a.login, id],
            decode,
        )?
        .ok_or(Status::NOT_FOUND)?;
    d.data
        .check(&Tree::load(db)?, a)
        .map_err(|_| Status::NOT_FOUND)?;
    Ok(d)
}

pub async fn list(State(app): Ctx, h: HeaderMap) -> Api<Json<Vec<Value>>> {
    app.authorized(&h,move|db,a|{
        if !matches!(a.role,"owner"|"member"){return Err(Status::FORBIDDEN.into())}
        let tree=Tree::load(db)?;
        let rows:Vec<Draft>=db.collect("SELECT id,version,updated,payload FROM drafts WHERE author=? ORDER BY updated DESC,id",params![a.login],decode)?;
        let mut visible=vec![];
        for d in rows{
            if d.data.check(&tree,&a).is_ok(){
                visible.push(json!({"id":d.id,"version":d.version,"updated":d.updated,"title":d.data.title,
                    "page_id":d.data.page_id,"section_id":d.data.section_id,"space_id":d.data.space_id,"base_revision":d.data.base_revision}))
            }
        }
        Ok(Json(visible))
    }).await
}

pub async fn read(State(app): Ctx, h: HeaderMap, Path(id): Path<String>) -> Api<Json<Draft>> {
    app.authorized(&h, move |db, a| Ok(Json(get(db, &a, &id)?)))
        .await
}

pub async fn create(State(app): Ctx, h: HeaderMap, Json(data): Json<Data>) -> Api<Json<Value>> {
    app.authorized(&h, move |db, a| {
        let id = psina::random();
        let payload = data.encode(db, &a)?;
        db.execute(
            "INSERT INTO drafts(id,author,version,updated,payload) VALUES(?,?,1,unixepoch(),?)",
            params![id, a.login, payload],
        )?;
        Ok(Json(json!({"id":id,"version":1})))
    })
    .await
}

pub async fn update(
    State(app): Ctx,
    h: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<Version>,
    Json(data): Json<Data>,
) -> Api<Json<Value>> {
    app.authorized(&h, move |db, a| {
        let d = get(db, &a, &id)?;
        if d.version != q.version {
            return Err(Status::CONFLICT.into());
        }
        if (
            d.data.page_id,
            d.data.section_id,
            d.data.parent_id,
            d.data.space_id,
        ) != (
            data.page_id.clone(),
            data.section_id.clone(),
            data.parent_id.clone(),
            data.space_id.clone(),
        ) {
            return Err(Status::BAD_REQUEST.into());
        }
        let payload = data.encode(db, &a)?;
        db.execute(
            "UPDATE drafts SET payload=?,updated=unixepoch(),version=version+1 WHERE id=?",
            params![payload, id],
        )?;
        Ok(Json(json!({"id":id,"version":q.version+1})))
    })
    .await
}

pub async fn remove(
    State(app): Ctx,
    h: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<Version>,
) -> Api<Status> {
    let files = app.files.clone();
    let unused = app
        .authorized(&h, move |db, a| {
            let d = get(db, &a, &id)?;
            if d.version != q.version {
                return Err(Status::CONFLICT.into());
            }
            db.execute("DELETE FROM drafts WHERE id=?", params![id])?;
            images::finish(db, &id, None)
        })
        .await?;
    images::cleanup(&files, unused);
    Ok(Status::NO_CONTENT)
}

pub async fn publish(
    State(app): Ctx,
    h: HeaderMap,
    Path(id): Path<String>,
    Json(q): Json<Version>,
) -> Api<Json<document::View>> {
    let files = app.files.clone();
    let (page, unused) = app
        .authorized(&h, move |db, a| {
            let d = get(db, &a, &id)?;
            if d.version != q.version {
                return Err(Status::CONFLICT.into());
            }
            let Data {
                page_id,
                parent_id,
                section_id,
                space_id,
                base_revision,
                stamp,
                title,
                body,
            } = d.data;
            let result = if let Some(sid) = section_id {
                document::patch_section(
                    db,
                    &a,
                    page_id.ok_or(Status::BAD_REQUEST)?,
                    sid,
                    document::Patch {
                        base_revision,
                        body,
                        stamp: Some(stamp),
                    },
                )?
            } else {
                let create = page_id.is_none();
                crate::publish_edit(
                    db,
                    &a,
                    page_id,
                    store::Edit {
                        title,
                        body,
                        base_revision,
                        stamp: Some(stamp),
                        parent_id,
                        space_id: create.then_some(space_id),
                    },
                )?
            };
            let unused = images::finish(db, &id, Some(&result.0.page))?;
            db.execute("DELETE FROM drafts WHERE id=?", params![id])?;
            Ok((result, unused))
        })
        .await?;
    images::cleanup(&files, unused);
    Ok(page)
}
