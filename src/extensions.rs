//! Explicit loopback grants. No endpoint, credentials or capabilities in Markdown.
use crate::{Api, Ctx, Status, access, document, library::Tree, store};
use axum::{
    Json,
    extract::{Path, State},
    http::HeaderMap,
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sharilla_sdk::{API, Capability, Manifest, Operation, Reply, Request, identifier};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

const DENY: Status = Status::FORBIDDEN;
const HIDDEN: Status = Status::NOT_FOUND;
const BAD: Status = Status::BAD_REQUEST;
type Installed = Arc<Instance>;
pub type Registry = Arc<Mutex<HashMap<String, Installed>>>;
#[derive(Clone)]
pub struct Instance {
    manifest: Manifest,
    port: u16,
    secret: String,
    grants: Vec<Grant>,
}
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    subject: String,
    page_id: String,
    capability: Capability,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Install {
    manifest: Value,
    port: u16,
    secret: String,
}
fn registry(reg: &Registry) -> Api<std::sync::MutexGuard<'_, HashMap<String, Installed>>> {
    reg.lock().map_err(|_| Status::INTERNAL_SERVER_ERROR.into())
}
pub async fn register(State(app): Ctx, h: HeaderMap, Json(data): Json<Value>) -> Api<Response> {
    let owner_key = app.owner.clone();
    let reg = app.extensions.clone();
    app.authorized(&h, move |db, a| {
        if a.role != "owner" {
            return Err(DENY.into());
        }
        let input: Install = serde_json::from_value(data).map_err(|_| BAD)?;
        let error = |reason: &str| {
            (
                Status::UNPROCESSABLE_ENTITY,
                Json(json!({"error":reason,"supported_api":API})),
            )
                .into_response()
        };
        if input.manifest["api"] != API {
            return Ok(error("unsupported_api"));
        }
        let Ok(manifest) = serde_json::from_value::<Manifest>(input.manifest) else {
            return Ok(error("invalid_manifest"));
        };
        if let Err(reason) = manifest.validate() {
            return Ok(error(reason));
        }
        if input.port == 0
            || !identifier(&input.secret)
            || input.secret.len() != 43
            || input.secret == owner_key
        {
            return Err(BAD.into());
        }
        let mut map = registry(&reg)?;
        let id = manifest.id.clone();
        if map.contains_key(&id) || map.values().any(|e| e.secret == input.secret) {
            return Err(Status::CONFLICT.into());
        }
        access::audit(db, &a.login, "extension.register", &id, &manifest.version)?;
        map.insert(
            id,
            Arc::new(Instance {
                manifest,
                secret: input.secret,
                port: input.port,
                grants: vec![],
            }),
        );
        Ok(Status::NO_CONTENT.into_response())
    })
    .await
}
pub async fn grant(
    State(app): Ctx,
    h: HeaderMap,
    Path(id): Path<String>,
    Json(grants): Json<Vec<Grant>>,
) -> Api<Status> {
    let reg = app.extensions.clone();
    app.authorized(&h, move |db, a| {
        if a.role != "owner" {
            return Err(DENY.into());
        }
        let mut map = registry(&reg)?;
        let instance = map.get_mut(&id).ok_or(HIDDEN)?;
        if grants.len() > 256 {
            return Err(BAD.into());
        }
        let tree = Tree::load(db)?;
        for grant in &grants {
            if !instance.manifest.capabilities.contains(&grant.capability)
                || grant.subject.is_empty()
                || grant.subject.len() > 128
            {
                return Err(BAD.into());
            }
            tree.check(&a, &grant.page_id, false, false)?;
        }
        access::audit(
            db,
            &a.login,
            "extension.grants",
            &id,
            &grants.len().to_string(),
        )?;
        Arc::make_mut(instance).grants = grants;
        Ok(Status::NO_CONTENT)
    })
    .await
}
pub async fn disable(State(app): Ctx, h: HeaderMap, Path(id): Path<String>) -> Api<Status> {
    let reg = app.extensions.clone();
    app.authorized(&h, move |db, a| {
        if a.role != "owner" {
            return Err(DENY.into());
        }
        registry(&reg)?.remove(&id).ok_or(HIDDEN)?;
        access::audit(db, &a.login, "extension.disable", &id, "")?;
        Ok(Status::NO_CONTENT)
    })
    .await
}
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Action {
    revision: i64,
    object_id: Option<String>,
}
async fn resolve(
    app: crate::Shared,
    h: &HeaderMap,
    id: String,
    page: String,
    action: Action,
) -> Api<(Installed, Request)> {
    let reg = app.extensions.clone();
    app.authorized(h, move |db, a| {
        if !matches!(a.role, "member" | "owner") {
            return Err(HIDDEN.into());
        }
        let instance = registry(&reg)?.get(&id).cloned().ok_or(HIDDEN)?;
        let op = if action.object_id.is_some() {
            Capability::Card
        } else {
            Capability::Updated
        };
        if !instance
            .grants
            .iter()
            .any(|g| g.capability == op && g.page_id == page && g.subject == a.login)
        {
            return Err(HIDDEN.into());
        }
        Tree::load(db)?.check(&a, &page, op == Capability::Updated, true)?;
        let rev = action.revision;
        let item = store::version(db, &page, rev)?.ok_or(HIDDEN)?;
        let operation = if let Some(object_id) = action.object_id {
            if !document::blocks(&item.body, &format!("sharilla-ext-{id}"))
                .iter()
                .any(|(_, v)| v == &object_id)
            {
                return Err(HIDDEN.into());
            }
            Operation::Card { object_id }
        } else {
            // The immutable publication is the event log. Retrying never changes the event ID.
            let event_id = format!("{:x}", Sha256::digest(format!("v1:{id}:{page}:{rev}")));
            Operation::Updated { event_id }
        };
        Ok((
            instance,
            Request {
                api: API,
                extension: id,
                subject: a.login,
                page_id: page,
                revision: rev,
                operation,
            },
        ))
    })
    .await
}
pub async fn invoke(
    State(app): Ctx,
    h: HeaderMap,
    Path((page, name)): Path<(String, String)>,
    Json(action): Json<Action>,
) -> Api<Json<Reply>> {
    let (installed, request) =
        resolve(app.clone(), &h, name.clone(), page.clone(), action.clone()).await?;
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(2))
        .build()
        .map_err(|_| HIDDEN)?;
    let mut res = client
        .post(format!("http://127.0.0.1:{}/extension/v1", installed.port))
        .bearer_auth(&installed.secret)
        .json(&request)
        .send()
        .await
        .map_err(|_| HIDDEN)?;
    if res.status() != Status::OK {
        return Err(HIDDEN.into());
    }
    let mut buf = vec![];
    while let Some(chunk) = res.chunk().await.map_err(|_| HIDDEN)? {
        if buf.len() + chunk.len() > 16384 {
            return Err(HIDDEN.into());
        }
        buf.extend_from_slice(&chunk)
    }
    let reply: Reply = serde_json::from_slice(&buf).map_err(|_| HIDDEN)?;
    if !request.accepts(&reply) {
        return Err(HIDDEN.into());
    }
    let (current, _) = resolve(app, &h, name, page, action).await?;
    if !Arc::ptr_eq(&installed, &current) {
        return Err(HIDDEN.into());
    }
    Ok(Json(reply))
}
