//! Public protocol v1. No storage, private service types or owner session.
#![forbid(unsafe_code)]
use axum::{
    Json, Router,
    extract::DefaultBodyLimit,
    http::{HeaderMap, StatusCode},
    routing::post,
};
use serde::{Deserialize, Serialize};
use std::net::Ipv4Addr;
pub const API: u32 = 1;
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum Capability {
    #[serde(rename = "card.read")]
    Card,
    #[serde(rename = "article.updated")]
    Updated,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub id: String,
    pub version: String,
    pub api: u32,
    pub capabilities: Vec<Capability>,
}
pub fn identifier(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 128
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}
impl Manifest {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.api != API {
            return Err("unsupported_api");
        }
        if !identifier(&self.id) {
            return Err("invalid_id");
        }
        let parts: Vec<_> = self.version.split('.').collect();
        if parts.len() != 3
            || !parts
                .iter()
                .all(|v| !v.is_empty() && v.len() <= 9 && v.bytes().all(|b| b.is_ascii_digit()))
        {
            return Err("invalid_version");
        }
        let mut seen = std::collections::HashSet::new();
        if self.capabilities.is_empty() || !self.capabilities.iter().all(|v| seen.insert(*v)) {
            return Err("invalid_capabilities");
        }
        Ok(())
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub api: u32,
    pub extension: String,
    pub subject: String,
    pub page_id: String,
    pub revision: i64,
    pub operation: Operation,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "kind", deny_unknown_fields)]
pub enum Operation {
    #[serde(rename = "card.read")]
    Card { object_id: String },
    #[serde(rename = "article.updated")]
    Updated { event_id: String },
}
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", deny_unknown_fields)]
pub enum Reply {
    #[serde(rename = "card")]
    Card { title: String, detail: String },
    #[serde(rename = "ack")]
    Ack { event_id: String },
}
impl Request {
    pub fn valid(&self) -> bool {
        self.api == API
            && identifier(&self.extension)
            && identifier(&self.page_id)
            && self.revision > 0
            && !self.subject.is_empty()
            && self.subject.len() <= 128
            && match &self.operation {
                Operation::Card { object_id } => identifier(object_id),
                Operation::Updated { event_id } => identifier(event_id),
            }
    }
    pub fn accepts(&self, reply: &Reply) -> bool {
        match (&self.operation, reply) {
            (Operation::Card { .. }, Reply::Card { title, detail }) => {
                !title.trim().is_empty()
                    && title.chars().count() <= 180
                    && detail.chars().count() <= 500
            }
            (Operation::Updated { event_id }, Reply::Ack { event_id: id }) => event_id == id,
            _ => false,
        }
    }
}

/// Serve one extension identity. The handler must check source permissions
/// on each call and commit an event only once under its stable event ID.
pub async fn serve<F>(id: String, secret: String, port: u16, handler: F) -> std::io::Result<()>
where
    F: Fn(&Request) -> Option<Reply> + Clone + Send + Sync + 'static,
{
    if !identifier(&id) || !identifier(&secret) || secret.len() != 43 {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await?;
    let auth = format!("Bearer {secret}");
    let router = Router::new()
        .route(
            "/extension/v1",
            post(move |h: HeaderMap, Json(req): Json<Request>| {
                let valid = h.get("authorization").and_then(|v| v.to_str().ok())
                    == Some(auth.as_str())
                    && req.extension == id
                    && req.valid();
                let callback = handler.clone();
                async move {
                    if !valid {
                        return Err(StatusCode::UNAUTHORIZED);
                    }
                    tokio::task::spawn_blocking(move || callback(&req).filter(|r| req.accepts(r)))
                        .await
                        .ok()
                        .flatten()
                        .map(Json)
                        .ok_or(StatusCode::NOT_FOUND)
                }
            }),
        )
        .layer(DefaultBodyLimit::max(16384));
    println!("{}", listener.local_addr()?.port());
    axum::serve(listener, router).await
}

/// Record an event once in a private inbox. A duplicate delivery acknowledges
/// the original durable record, including after a worker process restart.
pub fn receive(dir: &std::path::Path, req: &Request) -> std::io::Result<Reply> {
    use std::{
        fs,
        io::{ErrorKind, Write},
    };
    let Operation::Updated { event_id } = &req.operation else {
        return Err(ErrorKind::InvalidInput.into());
    };
    if !req.valid() {
        return Err(ErrorKind::InvalidInput.into());
    }
    fs::create_dir_all(dir)?;
    let path = dir.join(format!("event-{event_id}.json"));
    let entry = serde_json::to_vec(
        &serde_json::json!({"api":API,"extension":req.extension,"page_id":req.page_id,"revision":req.revision,"event_id":event_id}),
    )?;
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let temp = dir.join(format!(
        ".{}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        event_id
    ));
    let mut f = fs::File::create_new(&temp)?;
    let result = (|| {
        f.write_all(&entry)?;
        f.sync_all()?;
        drop(f);
        match fs::hard_link(&temp, &path) {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::AlreadyExists && fs::read(path)? == entry => {}
            Err(e) => return Err(e),
        }
        Ok(Reply::Ack {
            event_id: event_id.clone(),
        })
    })();
    let _ = fs::remove_file(temp);
    result
}
