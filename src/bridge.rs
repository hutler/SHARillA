//! Local, opt-in T147 bridge. Inbound RPC never issues an outbound RPC.
pub mod l2;
mod local;
mod smelter;
mod transport;
use crate::{
    Api, Ctx, Shared, Status,
    access::{self, Access},
    db::Connection,
    library::Tree,
    psina, store,
};
use axum::{Json, extract::State, http::HeaderMap};
pub use local::local;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sharilla_sdk::identifier;
use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;
const HIDDEN: Status = Status::NOT_FOUND;
const BAD: Status = Status::BAD_REQUEST;
const CONFLICT: Status = Status::CONFLICT;
const OFF: Status = Status::SERVICE_UNAVAILABLE;
pub const SCHEMA:&str="
CREATE TABLE IF NOT EXISTS pt_pairs(
 scope TEXT NOT NULL,login TEXT NOT NULL,binding TEXT NOT NULL,generation BIGINT NOT NULL,
 expires BIGINT NOT NULL,remote TEXT NOT NULL,PRIMARY KEY(scope,login),UNIQUE(scope,binding));
CREATE TABLE IF NOT EXISTS pt_links(
 scope TEXT NOT NULL,id TEXT PRIMARY KEY,task TEXT NOT NULL,page TEXT NOT NULL,pinned BIGINT NOT NULL,removed BIGINT NOT NULL);
CREATE UNIQUE INDEX IF NOT EXISTS pt_active ON pt_links(scope,task,page,pinned) WHERE removed=0;
CREATE TABLE IF NOT EXISTS pt_handoffs(
 scope TEXT NOT NULL,id TEXT PRIMARY KEY,retry TEXT NOT NULL,payload TEXT NOT NULL,until BIGINT NOT NULL,decision TEXT,
 UNIQUE(scope,retry));";
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    installation_id: String,
    peer_id: String,
    project_id: String,
    space_id: String,
    epoch: String,
    #[serde(default)]
    l2: bool,
    #[serde(default)]
    smelter: Option<smelter::Reader>,
    listen: SocketAddr,
    peer: SocketAddr,
}
impl Config {
    fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            [
                &self.installation_id,
                &self.peer_id,
                &self.project_id,
                &self.space_id,
                &self.epoch
            ]
            .iter()
            .all(|v| identifier(v))
                && self.installation_id != self.peer_id
                && self.listen != self.peer
                && [self.listen, self.peer]
                    .iter()
                    .all(|addr| addr.ip().is_loopback() && addr.port() != 0),
            "Invalid local bridge configuration"
        );
        Ok(())
    }
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Frame {
    version: u32,
    sender: String,
    recipient: String,
    request_id: String,
    project_id: String,
    space_id: String,
    op: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<String>,
    data: Value,
}
pub struct Bridge {
    cfg: Config,
    scope: String,
    channel: transport::Channel,
    // Only in-flight grants need a fence. Existing grants are revoked in storage.
    l2_stops: std::sync::atomic::AtomicU64,
    pending: Mutex<HashMap<String, local::Review>>,
}
impl Bridge {
    fn new(cfg: Config, channel: transport::Channel, cert: &[u8], peer: &[u8]) -> Self {
        let mut hash = Sha256::new();
        hash.update(format!(
            "{}:{}:{}:{}:{}",
            cfg.installation_id, cfg.peer_id, cfg.project_id, cfg.space_id, cfg.epoch
        ));
        hash.update(format!("{}:{}", cfg.listen, cfg.peer));
        hash.update(cert);
        hash.update(peer);
        Self {
            cfg,
            channel,
            scope: format!("{:x}", hash.finalize()),
            l2_stops: Default::default(),
            pending: Mutex::default(),
        }
    }
    fn frame(&self, op: &str, data: Value) -> Frame {
        Frame {
            version: 1,
            sender: self.cfg.installation_id.clone(),
            recipient: self.cfg.peer_id.clone(),
            request_id: Uuid::new_v4().to_string(),
            project_id: self.cfg.project_id.clone(),
            space_id: self.cfg.space_id.clone(),
            op: op.into(),
            result: None,
            data,
        }
    }
}
fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}
fn fields(v: &Value, names: &[&str]) -> bool {
    v.as_object()
        .is_some_and(|obj| obj.len() == names.len() && names.iter().all(|k| obj.contains_key(*k)))
}
fn id<'a>(v: &'a Value, k: &str) -> Api<&'a str> {
    v[k].as_str()
        .filter(|s| identifier(s))
        .ok_or_else(|| HIDDEN.into())
}
fn positive(v: &Value, k: &str) -> Api<i64> {
    v[k].as_i64()
        .filter(|n| (1..=9_007_199_254_740_991).contains(n))
        .ok_or_else(|| HIDDEN.into())
}
#[derive(Clone, PartialEq)]
struct Pair {
    binding: String,
    generation: i64,
    remote: String,
    expires: i64,
}
fn pair(db: &Connection, b: &Bridge, login: &str) -> Api<Pair> {
    db.optional("SELECT binding,generation,remote,expires FROM pt_pairs WHERE scope=? AND login=? AND expires>unixepoch()",
    params![b.scope,login],|r|Ok(Pair{binding:r.get(0)?,generation:r.get(1)?,remote:r.get(2)?,expires:r.get(3)?}))?.ok_or_else(||HIDDEN.into())
}
struct Link {
    id: String,
    task: String,
    page: String,
    pinned: i64,
}
impl Link {
    fn load(db: &Connection, b: &Bridge, key: &str) -> Api<Self> {
        db.optional(
            "SELECT id,task,page,pinned FROM pt_links WHERE id=? AND scope=? AND removed=0",
            params![key, b.scope],
            Self::decode,
        )?
        .ok_or_else(|| HIDDEN.into())
    }
    fn decode(r: &crate::db::Row) -> anyhow::Result<Self> {
        Ok(Self {
            id: r.get(0)?,
            task: r.get(1)?,
            page: r.get(2)?,
            pinned: r.get(3)?,
        })
    }
    fn view(
        &self,
        db: &Connection,
        b: &Bridge,
        tree: &Tree,
        a: &Access,
        write: bool,
    ) -> Api<Value> {
        if !tree.in_space(&self.page, &b.cfg.space_id) {
            return Err(HIDDEN.into());
        }
        tree.check(a, &self.page, write, self.pinned != 0)?;
        let p = if self.pinned == 0 {
            store::read(db, &self.page)?
        } else {
            store::version(db, &self.page, self.pinned)?
        }
        .ok_or(HIDDEN)?;
        Ok(
            json!({"link_id":self.id,"link_revision":1,"title":p.title,"mode":if self.pinned==0{"live"}else{"pinned"},"revision":p.revision}),
        )
    }
}
async fn dispatch(app: Shared, mut frame: Frame) -> Frame {
    let b = app.bridge.clone().expect("dedicated port");
    let v = &b.cfg;
    let valid = frame.sender == v.peer_id
        && frame.recipient == v.installation_id
        && frame.project_id == v.project_id
        && frame.space_id == v.space_id
        && identifier(&frame.request_id);
    let mut result = "unavailable";
    let mut answer = json!({});
    if valid && frame.version != 1 {
        result = "unsupported_version"
    } else if valid {
        let op = frame.op.clone();
        let data = frame.data.take();
        let response = app
            .db(move |db| {
                let tx = db.transaction()?;
                let reply = inbound(&tx, &b, &op, &data)?;
                tx.commit()?;
                Ok(reply)
            })
            .await;
        match response {
            Ok(data) => {
                result = "ok";
                answer = data
            }
            Err(e) if e.0 == CONFLICT => result = "conflict",
            Err(e) if e.0 == Status::GONE => result = "revoked",
            _ => {}
        }
    }
    std::mem::swap(&mut frame.sender, &mut frame.recipient);
    frame.result = Some(result.into());
    frame.data = answer;
    frame
}
fn inbound(db: &Connection, b: &Bridge, op: &str, data: &Value) -> Api<Value> {
    if op == "capabilities" && fields(data, &[]) {
        let mut operations = vec!["links.list", "links.resolve", "links.handoff", "pinned"];
        if l2::enabled(db, b)? {
            operations.push("drafts")
        }
        return Ok(json!({"operations":operations}));
    }
    let binding = id(data, "binding_id")?;
    let generation = positive(data, "generation")?;
    let task = id(data, "task_id")?;
    let login:String=db.optional("SELECT login FROM pt_pairs WHERE scope=? AND binding=? AND generation=? AND expires>unixepoch()",params![b.scope,binding,generation],|r|r.get(0))?.ok_or(Status::GONE)?;
    let a = access::member(db, &login)?;
    let tree = Tree::load(db)?;
    if !tree.can_enter(&a, &b.cfg.space_id) {
        return Err(HIDDEN.into());
    }
    let mut out = json!({"binding_id":binding,"generation":generation,"task_id":task});
    let exact = |extra: &[&str]| {
        let mut keys = vec!["binding_id", "generation", "task_id"];
        keys.extend_from_slice(extra);
        fields(data, &keys)
    };
    let link = |write| {
        let l = Link::load(db, b, id(data, "link_id")?)?;
        if l.task != task || positive(data, "link_revision")? != 1 {
            return Err(crate::Failure(HIDDEN));
        }
        l.view(db, b, &tree, &a, write)
    };
    let include = data["include_drafts"] == true && b.cfg.l2;
    match op {
        "links.list"
            if exact(&[])
                || exact(&["cursor"])
                || (include
                    && (exact(&["include_drafts"]) || exact(&["cursor", "include_drafts"]))) =>
        {
            let mut items = vec![];
            let mut cursor = data.get("cursor").map(|_| id(data, "cursor")).transpose()?;
            let mut next = Value::Null;
            let links:Vec<Link>=db.collect("SELECT id,task,page,pinned FROM pt_links WHERE scope=? AND task=? AND removed=0 ORDER BY id",params![b.scope,task],Link::decode)?;
            let token = |id: &str| {
                format!(
                    "{:x}",
                    Sha256::digest(format!("{}:{binding}:{generation}:{task}:{id}", b.scope))
                )
            };
            for row in links {
                let Ok(view) = row.view(db, b, &tree, &a, false) else {
                    continue;
                };
                if let Some(key) = cursor {
                    if token(&row.id) == key {
                        cursor = None
                    }
                    continue;
                }
                if items.len() == 20 {
                    next = json!(token(id(&items[19], "link_id")?));
                    break;
                }
                let mut view = view;
                if include && let Some(meta) = l2::visible(db, b, &a, &row.id, None)? {
                    view["draft"] = meta
                }
                items.push(view)
            }
            if cursor.is_some() {
                return Err(HIDDEN.into());
            }
            out["items"] = json!(items);
            out["next_cursor"] = next;
        }
        "links.resolve"
            if exact(&["link_id", "link_revision", "revision"])
                || (b.cfg.l2
                    && exact(&["link_id", "link_revision", "revision", "assignment_id"])) =>
        {
            let view = link(false)?;
            let revision = positive(data, "revision")?;
            if data["revision"] != view["revision"] {
                return Err(HIDDEN.into());
            }
            for key in ["link_id", "link_revision", "revision"] {
                out[key] = data[key].clone()
            }
            out["path"] = json!(format!(
                "/integrations/potask/links/{}/{revision}",
                id(data, "link_id")?
            ));
            if data.get("assignment_id").is_some() {
                let job = id(data, "assignment_id")?;
                out["draft"] =
                    l2::visible(db, b, &a, id(data, "link_id")?, Some(job))?.ok_or(HIDDEN)?;
                out["path"] = json!(format!(
                    "{}/drafts/{job}",
                    out["path"].as_str().ok_or(HIDDEN)?
                ));
            }
        }
        "links.handoff" => {
            match data["intent"].as_str() {
                Some("link") if exact(&["intent", "task_revision", "idempotency_key"]) => {}
                Some("unlink")
                    if exact(&[
                        "intent",
                        "task_revision",
                        "idempotency_key",
                        "link_id",
                        "link_revision",
                    ]) =>
                {
                    link(true)?;
                }
                _ => return Err(HIDDEN.into()),
            }
            positive(data, "task_revision")?;
            let key = Uuid::parse_str(id(data, "idempotency_key")?)
                .map_err(|_| HIDDEN)?
                .to_string();
            let handle = reserve(db, b, &key, data)?;
            out["handoff_id"] = json!(handle);
            out["path"] = json!(format!("/integrations/potask/handoffs/{handle}"))
        }
        _ => return Err(HIDDEN.into()),
    }
    Ok(out)
}

fn reserve(db: &Connection, b: &Bridge, key: &str, data: &Value) -> Api<String> {
    let payload = data.to_string();
    if let Some((handle, body)) = db.optional(
        "SELECT id,payload FROM pt_handoffs WHERE scope=? AND retry=?",
        params![b.scope, key],
        |r| Ok((r.get::<String>(0)?, r.get::<String>(1)?)),
    )? {
        if body != payload {
            return Err(CONFLICT.into());
        }
        Ok(handle)
    } else {
        let handle = psina::random();
        db.execute(
            "INSERT INTO pt_handoffs(scope,id,retry,payload,until) VALUES(?,?,?,?,?)",
            params![b.scope, handle, key, payload, now() + 300],
        )?;
        Ok(handle)
    }
}
