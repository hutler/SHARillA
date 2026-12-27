//! Local raster images. A random ID is a locator, never an authorization token.
use crate::{Api, Ctx, Status, db::Connection, document, drafts, library::Tree, psina, store};
use axum::{
    Json,
    body::Bytes,
    extract::{Path, Query, State},
    http::{HeaderMap, header},
    response::{IntoResponse, Response},
};
use pulldown_cmark::{Event, Tag};
use rusqlite::params;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::HashSet, io::Write, path::Path as Dir};

const MISSING: Status = Status::NOT_FOUND;
const ERROR: Status = Status::INTERNAL_SERVER_ERROR;

fn refs(text: &str) -> HashSet<String> {
    document::markdown(text)
        .filter_map(|event| {
            if let Event::Start(Tag::Image { dest_url, .. }) = event {
                dest_url
                    .strip_prefix("sharilla-image:")
                    .filter(|s| document::valid_id(s))
                    .map(str::to_owned)
            } else {
                None
            }
        })
        .collect()
}
fn mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[255, 216, 255]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some("image/webp")
    } else {
        None
    }
}
pub async fn upload(
    State(app): Ctx,
    h: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Api<Json<Value>> {
    let files = app.files.clone();
    app.authorized(&h, move |db, a| {
        drafts::get(db, &a, &id)?;
        let kind = mime(&body).ok_or(Status::UNSUPPORTED_MEDIA_TYPE)?;
        if db.query_row(
            "SELECT COUNT(*) FROM editor_images WHERE draft=?",
            params![id],
            |r| r.get::<i64>(0),
        )? >= 20
        {
            return Err(Status::PAYLOAD_TOO_LARGE.into());
        }
        let key = psina::random();
        db.execute(
            "INSERT INTO editor_images(id,draft,mime) VALUES(?,?,?)",
            params![key, id, kind],
        )?;
        std::fs::create_dir_all(&files).map_err(|_| ERROR)?;
        let path = files.join(&key);
        let mut file = std::fs::File::create_new(&path).map_err(|_| ERROR)?;
        if file.write_all(&body).and_then(|_| file.sync_all()).is_err() {
            drop(file);
            let _ = std::fs::remove_file(path);
            return Err(ERROR.into());
        }
        Ok(Json(json!({"id":key,"mime":kind})))
    })
    .await
}

pub fn finish(db: &Connection, draft: &str, page: Option<&store::Page>) -> Api<Vec<String>> {
    let ids: Vec<String> = db.collect(
        "SELECT id FROM editor_images WHERE draft=?",
        params![draft],
        |r| r.get(0),
    )?;
    if ids.is_empty() {
        return Ok(ids);
    }
    let mut unused = vec![];
    let used = page.map(|p| refs(&p.body)).unwrap_or_default();
    for id in ids {
        if let Some(p) = page
            && used.contains(&id)
        {
            db.execute(
                "UPDATE editor_images SET draft=NULL,page=? WHERE id=?",
                params![p.id, id],
            )?;
        } else {
            db.execute("DELETE FROM editor_images WHERE id=?", params![id])?;
            unused.push(id)
        }
    }
    Ok(unused)
}
pub fn cleanup(dir: &Dir, keys: Vec<String>) {
    for key in keys {
        if document::valid_id(&key) {
            let _ = std::fs::remove_file(dir.join(key));
        }
    }
}

fn send(dir: &Dir, key: &str) -> Api<Response> {
    if !document::valid_id(key) {
        return Err(MISSING.into());
    }
    let bytes = std::fs::read(dir.join(key)).map_err(|_| MISSING)?;
    let kind = mime(&bytes).ok_or(MISSING)?;
    Ok(([(header::CONTENT_TYPE, kind)], bytes).into_response())
}

pub async fn draft(
    State(app): Ctx,
    h: HeaderMap,
    Path((id, key)): Path<(String, String)>,
) -> Api<Response> {
    let files = app.files.clone();
    app.authorized(&h, move |db, a| {
        let d = drafts::get(db, &a, &id)?;
        let attached = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM editor_images WHERE id=? AND (draft=? OR page=?))",
            params![key, id, d.data.page_id],
            |r| r.get::<bool>(0),
        )?;
        if !attached {
            return Err(MISSING.into());
        }
        send(&files, &key)
    })
    .await
}

#[derive(Deserialize)]
pub struct Selection {
    revision: Option<i64>,
}
pub async fn published(
    State(app): Ctx,
    h: HeaderMap,
    Path((id, key)): Path<(String, String)>,
    Query(q): Query<Selection>,
) -> Api<Response> {
    let files = app.files.clone();
    app.authorized(&h, move |db, a| {
        Tree::load(db)?.check(&a, &id, false, q.revision.is_some())?;
        let p = match q.revision {
            Some(n) => store::version(db, &id, n)?,
            None => store::read(db, &id)?,
        }
        .ok_or(MISSING)?;
        if !refs(&p.body).contains(&key)
            || !db.query_row(
                "SELECT EXISTS(SELECT 1 FROM editor_images WHERE id=? AND page=?)",
                params![key, id],
                |r| r.get::<bool>(0),
            )?
        {
            return Err(MISSING.into());
        }
        if a.role == "operator" {
            crate::access::audit(db, &a.login, "read", &id, &p.revision.to_string())?
        }
        send(&files, &key)
    })
    .await
}
