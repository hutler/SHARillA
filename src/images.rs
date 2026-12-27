//! An attachment ID is scoped to a draft or page. Only the physical payload
//! is shared. Never accept a digest, a path or a physical key from a reader.
use crate::{
    Api, Ctx, Status, access::Access, db::Connection, document, drafts, library::Tree, psina, store,
};
use axum::{
    Json,
    body::Bytes,
    extract::{MatchedPath, Path, Query, State},
    http::{HeaderMap, header},
    response::{IntoResponse, Response},
};
use pulldown_cmark::{Event, Tag};
use rusqlite::params;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    io::{Read, Write},
    path::{Path as Dir, PathBuf},
};

const MISSING: Status = Status::NOT_FOUND;
const ERROR: Status = Status::INTERNAL_SERVER_ERROR;
const LARGE: Status = Status::PAYLOAD_TOO_LARGE;
const BAD: Status = Status::BAD_REQUEST;
const MAX: u64 = 64 * 1024 * 1024;
pub const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS file_versions(
 id TEXT PRIMARY KEY REFERENCES editor_images(id) ON DELETE CASCADE,
 series TEXT NOT NULL, ordinal BIGINT NOT NULL, filename TEXT NOT NULL,
 size_bytes BIGINT NOT NULL, digest TEXT NOT NULL, object_id TEXT NOT NULL,
 provider TEXT NOT NULL);
 CREATE INDEX IF NOT EXISTS file_digests ON file_versions(provider,digest);
 CREATE INDEX IF NOT EXISTS file_objects ON file_versions(provider,object_id);
 CREATE INDEX IF NOT EXISTS file_series ON file_versions(series,ordinal);";

#[derive(Clone)]
pub struct Policy {
    pub limit: usize,
    pub quota: i64,
    pub catalog: Option<PathBuf>,
}

fn refs(text: &str) -> HashSet<String> {
    document::markdown(text)
        .filter_map(|event| {
            let Event::Start(Tag::Image { dest_url, .. }) = event else {
                return None;
            };
            dest_url
                .strip_prefix("sharilla-image:")
                .or_else(|| dest_url.strip_prefix("sharilla-file:"))
                .filter(|s| document::valid_id(s))
                .map(str::to_owned)
        })
        .collect()
}
fn mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("image/png");
    }
    if bytes.starts_with(&[255, 216, 255]) {
        return Some("image/jpeg");
    }
    if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        return Some("image/webp");
    }
    if bytes.starts_with(b"%PDF-") {
        return Some("application/pdf");
    }
    if bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06") {
        return Some("application/zip");
    }
    if !bytes.contains(&0) && std::str::from_utf8(bytes).is_ok() {
        return Some("text/plain");
    }
    None
}
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn read_file(dir: &Dir, key: &str, max: u64) -> anyhow::Result<Vec<u8>> {
    anyhow::ensure!(document::valid_id(key), "Invalid file key");
    let path = dir.join(key);
    anyhow::ensure!(path.symlink_metadata()?.is_file(), "Invalid attachment");
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(max + 1)
        .read_to_end(&mut bytes)?;
    anyhow::ensure!(
        !bytes.is_empty() && bytes.len() as u64 <= max,
        "Invalid attachment size"
    );
    Ok(bytes)
}

// Keep M06 physical filenames so existing backups, image links and IDs work.
// An unavailable old disk must not prevent access to the rest of the library.
pub fn prepare(db: &mut Connection, root: &Dir) -> anyhow::Result<()> {
    let tx = db.transaction()?;
    let old:Vec<String>=tx.collect("SELECT e.id FROM editor_images e LEFT JOIN file_versions v ON v.id=e.id WHERE v.id IS NULL",&[],|r|r.get(0))?;
    for id in old {
        let Ok(bytes) = read_file(root, &id, MAX) else {
            continue;
        };
        tx.execute("INSERT INTO file_versions(id,series,ordinal,filename,size_bytes,digest,object_id,provider)
            VALUES(?,?,1,'image',?,?,?,'local')",params![id,id,bytes.len() as i64,digest(&bytes),id])?;
    }
    tx.commit()
}

pub fn verify(db: &Connection, root: &Dir) -> anyhow::Result<usize> {
    let mut count = 0;
    for r in db.query(
        "SELECT provider,object_id,digest,size_bytes,mime
         FROM editor_images e LEFT JOIN file_versions v ON v.id=e.id",
        &[],
    )? {
        match r.get::<Option<String>>(0)?.as_deref() {
            Some("catalog") => continue,
            Some("local") => {}
            _ => anyhow::bail!(
                "Missing version metadata. Open an M06 backup with M07 before verification."
            ),
        }
        let bytes = read_file(root, &r.get::<String>(1)?, MAX)?;
        anyhow::ensure!(
            digest(&bytes) == r.get::<String>(2)?
                && bytes.len() as i64 == r.get::<i64>(3)?
                && mime(&bytes) == Some(r.get::<String>(4)?.as_str()),
            "Attachment integrity check failed"
        );
        count += 1;
    }
    Ok(count)
}

trait Source {
    fn fetch(&self, user: &Access, key: &str) -> Api<Vec<u8>>;
}
// A trusted read-only directory acts as an optional reference adapter.
// Re-read the grant on every request. Never fall back to a cached copy.
struct Catalog<'a>(&'a Policy);
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Grant {
    readers: Vec<String>,
}
impl Source for Catalog<'_> {
    fn fetch(&self, user: &Access, key: &str) -> Api<Vec<u8>> {
        let dir = self.0.catalog.as_ref().ok_or(MISSING)?;
        if !matches!(user.role, "owner" | "member") || !document::valid_id(key) {
            return Err(MISSING.into());
        }
        let acl = read_file(&dir.join("access"), key, 65536).map_err(|_| MISSING)?;
        let grant: Grant = serde_json::from_slice(&acl).map_err(|_| MISSING)?;
        if !grant.readers.contains(&user.login) {
            return Err(MISSING.into());
        }
        read_file(&dir.join("objects"), key, self.0.limit as u64).map_err(|_| MISSING.into())
    }
}
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Upload {
    name: Option<String>,
    previous: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reference {
    object: String,
}

enum Input {
    Local(Bytes, Upload, bool),
    Catalog(String),
}
pub async fn upload(
    State(app): Ctx,
    h: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Api<Json<Value>> {
    add(app, h, id, Input::Local(body, Upload::default(), true)).await
}
pub async fn upload_file(
    State(app): Ctx,
    h: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<Upload>,
    body: Bytes,
) -> Api<Json<Value>> {
    add(app, h, id, Input::Local(body, q, false)).await
}
pub async fn reference(
    State(app): Ctx,
    h: HeaderMap,
    Path(id): Path<String>,
    Json(r): Json<Reference>,
) -> Api<Json<Value>> {
    add(app, h, id, Input::Catalog(r.object)).await
}
fn save_blob(db: &Connection, dir: &Dir, hash: &str, bytes: &[u8]) -> Api<String> {
    if let Some(key) = db.optional(
        "SELECT object_id FROM file_versions WHERE provider='local' AND digest=? LIMIT 1",
        params![hash],
        |r| r.get::<String>(0),
    )? && read_file(dir, &key, MAX).is_ok_and(|v| v == bytes)
    {
        return Ok(key);
    }
    std::fs::create_dir_all(dir).map_err(|_| ERROR)?;
    let key = psina::random();
    let path = dir.join(&key);
    let mut file = std::fs::File::create_new(&path).map_err(|_| ERROR)?;
    if file.write_all(bytes).and_then(|_| file.sync_all()).is_err() {
        drop(file);
        let _ = std::fs::remove_file(path);
        return Err(ERROR.into());
    }
    Ok(key)
}
async fn add(app: crate::Shared, h: HeaderMap, id: String, input: Input) -> Api<Json<Value>> {
    let files = app.files.clone();
    let policy = app.policy.clone();
    app.authorized(&h, move |db, a| {
        store_attachment(db, &a, &files, &policy, id, input)
    })
    .await
}

fn store_attachment(
    db: &Connection,
    a: &Access,
    files: &Dir,
    policy: &Policy,
    id: String,
    input: Input,
) -> Api<Json<Value>> {
    let d = drafts::get(db, a, &id)?;
    if db.query_row(
        "SELECT COUNT(*) FROM editor_images WHERE draft=?",
        params![id],
        |r| r.get::<i64>(0),
    )? >= 20
    {
        return Err(LARGE.into());
    }
    let (body, q, image, remote) = match input {
        Input::Local(body, q, image) => (body, q, image, None),
        Input::Catalog(obj) => (
            Bytes::from(Catalog(policy).fetch(a, &obj)?),
            Upload::default(),
            false,
            Some(obj),
        ),
    };
    if body.is_empty() {
        return Err(BAD.into());
    }
    let kind = mime(&body).ok_or(Status::UNSUPPORTED_MEDIA_TYPE)?;
    if image && !kind.starts_with("image/") {
        return Err(Status::UNSUPPORTED_MEDIA_TYPE.into());
    }
    let name = q
        .name
        .unwrap_or_else(|| if image { "image" } else { "attachment" }.to_owned());
    if name.trim().is_empty()
        || name.chars().count() > 180
        || name.contains(['\\', '/', ':'])
        || name.chars().any(char::is_control)
        || matches!(name.as_str(), "." | "..")
    {
        return Err(BAD.into());
    }
    let key = psina::random();
    let (series, n) = if let Some(prev) = q.previous {
        let page = d.data.page_id.as_deref().ok_or(MISSING)?;
        let base = store::version(db, page, d.data.base_revision)?.ok_or(MISSING)?;
        if !refs(&base.body).contains(&prev) {
            return Err(MISSING.into());
        }
        let series:String=db.optional("SELECT v.series FROM file_versions v JOIN editor_images e ON v.id=e.id WHERE v.id=? AND e.page=? AND v.provider='local'",params![prev,page],|r|r.get(0))?.ok_or(MISSING)?;
        let n:i64=db.query_row("SELECT MAX(v.ordinal) FROM file_versions v JOIN editor_images e ON e.id=v.id WHERE v.series=? AND e.page=?",params![series,page],|r|r.get(0))?;
        (series, n + 1)
    } else {
        (key.clone(), 1)
    };
    let hash = digest(&body);
    let (provider, object) = if let Some(obj) = remote {
        ("catalog", obj)
    } else {
        // Count logical bytes even when another page already owns this payload.
        let used:i64=db.query_row("SELECT CAST(COALESCE(SUM(size_bytes),0) AS BIGINT) FROM file_versions WHERE provider='local'",&[],|r|r.get(0))?;
        if body.len() as i64 > policy.quota - used {
            return Err(LARGE.into());
        }
        ("local", save_blob(db, files, &hash, &body)?)
    };
    db.execute(
        "INSERT INTO editor_images(id,draft,mime) VALUES(?,?,?)",
        params![key, id, kind],
    )?;
    db.execute("INSERT INTO file_versions(id,series,ordinal,filename,size_bytes,digest,object_id,provider) VALUES(?,?,?,?,?,?,?,?)",params![key,series,n,name,body.len() as i64,hash,object,provider])?;
    Ok(Json(
        json!({"id":key,"mime":kind,"version":n,"size":body.len(),"name":name,"provider":provider}),
    ))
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
            // Two competing drafts may have prepared the same ordinal. Only
            // the next version in a series can be published, even after rebase.
            if db.query_row("SELECT EXISTS(SELECT 1 FROM file_versions v JOIN file_versions other ON other.series=v.series
              JOIN editor_images e ON e.id=other.id WHERE v.id=? AND e.page=? AND other.ordinal>=v.ordinal)",
              params![id,p.id],|r|r.get::<bool>(0))?{return Err(Status::CONFLICT.into())}
            db.execute(
                "UPDATE editor_images SET draft=NULL,page=? WHERE id=?",
                params![p.id, id],
            )?;
        } else {
            let object: Option<String> = db.optional(
                "SELECT object_id FROM file_versions WHERE id=? AND provider='local'",
                params![id],
                |r| r.get(0),
            )?;
            db.execute("DELETE FROM file_versions WHERE id=?", params![id])?;
            db.execute("DELETE FROM editor_images WHERE id=?", params![id])?;
            if let Some(key)=object && !db.query_row("SELECT EXISTS(SELECT 1 FROM file_versions WHERE provider='local' AND object_id=?)",params![key],|r|r.get::<bool>(0))?{
                unused.push(key)
            }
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

fn send(
    db: &Connection,
    dir: &Dir,
    policy: &Policy,
    a: &Access,
    key: &str,
    info: bool,
    inline: bool,
) -> Api<Response> {
    let row=db.query("SELECT provider,object_id,digest,filename,ordinal,size_bytes,e.mime FROM file_versions v JOIN editor_images e ON e.id=v.id WHERE v.id=?",params![key])?.pop().ok_or(MISSING)?;
    let source: String = row.get(0)?;
    if inline && (source != "local" || !row.get::<String>(6)?.starts_with("image/")) {
        return Err(MISSING.into());
    }
    let object: String = row.get(1)?;
    let bytes = match source.as_str() {
        "local" => read_file(dir, &object, MAX).map_err(|_| MISSING)?,
        "catalog" => Catalog(policy).fetch(a, &object)?,
        _ => return Err(MISSING.into()),
    };
    if digest(&bytes) != row.get::<String>(2)? || bytes.len() as i64 != row.get::<i64>(5)? {
        return Err(MISSING.into());
    }
    let kind = mime(&bytes).ok_or(MISSING)?;
    if kind != row.get::<String>(6)? {
        return Err(MISSING.into());
    }
    if info {
        return Ok(Json(json!({"id":key,"name":row.get::<String>(3)?,"version":row.get::<i64>(4)?,"size":bytes.len(),"mime":kind,"provider":source})).into_response());
    }
    Ok((
        [
            (header::CONTENT_TYPE, kind),
            (header::CONTENT_DISPOSITION, "attachment"),
        ],
        bytes,
    )
        .into_response())
}

pub async fn draft(
    State(app): Ctx,
    h: HeaderMap,
    Path((id, key)): Path<(String, String)>,
    Query(q): Query<Selection>,
    route: MatchedPath,
) -> Api<Response> {
    let policy = app.policy.clone();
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
        send(
            db,
            &files,
            &policy,
            &a,
            &key,
            q.info.unwrap_or(false),
            route.as_str().contains("/images/"),
        )
    })
    .await
}

#[derive(Deserialize)]
pub struct Selection {
    revision: Option<i64>,
    info: Option<bool>,
}
pub async fn published(
    State(app): Ctx,
    h: HeaderMap,
    Path((id, key)): Path<(String, String)>,
    Query(q): Query<Selection>,
    route: MatchedPath,
) -> Api<Response> {
    let policy = app.policy.clone();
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
        send(
            db,
            &files,
            &policy,
            &a,
            &key,
            q.info.unwrap_or(false),
            route.as_str().contains("/images/"),
        )
    })
    .await
}
