#![forbid(unsafe_code)]
mod psina;
mod store;

use anyhow::{Result, ensure};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, Request, State},
    http::{HeaderMap, StatusCode as Status, header},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post, put},
};
use clap::Parser;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

#[derive(Parser)]
#[command(version, about = "SHARillA - local knowledge base")]
struct Options {
    #[arg(long, default_value = "sharilla.db")]
    db: String,
    #[arg(long, default_value_t = 0)]
    port: u16,
    #[arg(long,env="SHARILLA_PSINA_ISSUER",requires_all=["client","reader"])]
    issuer: Option<String>,
    #[arg(long, env = "SHARILLA_PSINA_CLIENT", requires = "issuer")]
    client: Option<String>,
    #[arg(long, env = "SHARILLA_PSINA_READER", requires = "issuer")]
    reader: Option<String>,
    #[arg(long, requires = "issuer")]
    ca: Option<String>,
    #[arg(long)]
    generate_key: bool,
}

struct App {
    store: Mutex<rusqlite::Connection>,
    owner: String,
    provider: Option<psina::Provider>,
}
type Shared = Arc<App>;
type Api<T> = Result<T, Status>;
type Ctx = State<Shared>;

fn bearer(h: &HeaderMap) -> Api<&str> {
    h.get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .ok_or(Status::UNAUTHORIZED)
}

impl App {
    async fn owner(&self, h: &HeaderMap) -> Api<bool> {
        let key = bearer(h)?;
        if key == self.owner {
            return Ok(true);
        }
        if let Some(p) = &self.provider
            && p.active(key).await
        {
            return Ok(false);
        }
        Err(Status::UNAUTHORIZED)
    }

    async fn query<T: Send + 'static>(
        self: Arc<Self>,
        f: impl FnOnce(&mut rusqlite::Connection) -> rusqlite::Result<T> + Send + 'static,
    ) -> Api<Json<T>> {
        tokio::task::spawn_blocking(move || {
            let mut db = self
                .store
                .lock()
                .map_err(|_| Status::INTERNAL_SERVER_ERROR)?;
            f(&mut db)
                .map(Json)
                .map_err(|_| Status::INTERNAL_SERVER_ERROR)
        })
        .await
        .map_err(|_| Status::INTERNAL_SERVER_ERROR)?
    }
}

async fn list(State(app): Ctx, h: HeaderMap) -> Api<Json<Value>> {
    let write = app.owner(&h).await?;
    app.query(move |db| Ok(json!({"write":write,"pages":store::list(db)?})))
        .await
}

async fn read(State(app): Ctx, h: HeaderMap, Path(id): Path<String>) -> Api<Json<store::Page>> {
    app.owner(&h).await?;
    app.query(move |db| store::read(db, &id))
        .await?
        .0
        .map(Json)
        .ok_or(Status::NOT_FOUND)
}

async fn save(
    app: Shared,
    h: HeaderMap,
    id: Option<String>,
    edit: store::Edit,
) -> Api<Json<store::Page>> {
    if !app.owner(&h).await? {
        return Err(Status::FORBIDDEN);
    }
    if edit.title.trim().is_empty()
        || edit.title.chars().count() > 180
        || edit.base_revision < 0
        || (edit.base_revision == 0) != id.is_none()
    {
        return Err(Status::BAD_REQUEST);
    }
    app.query(move |db| store::save(db, id.unwrap_or_else(psina::random), edit))
        .await?
        .0
        .map(Json)
        .ok_or(Status::CONFLICT)
}
async fn update(
    State(app): Ctx,
    h: HeaderMap,
    Path(id): Path<String>,
    Json(edit): Json<store::Edit>,
) -> Api<Json<store::Page>> {
    save(app, h, Some(id), edit).await
}
async fn create(
    State(app): Ctx,
    h: HeaderMap,
    Json(edit): Json<store::Edit>,
) -> Api<Json<store::Page>> {
    save(app, h, None, edit).await
}

async fn start(State(app): Ctx) -> Api<Json<Value>> {
    app.provider
        .as_ref()
        .ok_or(Status::NOT_FOUND)?
        .start()
        .await
        .map(Json)
        .map_err(|_| Status::BAD_GATEWAY)
}
async fn finish(State(app): Ctx, Json(cb): Json<psina::Callback>) -> Api<Json<Value>> {
    let session = app
        .provider
        .as_ref()
        .ok_or(Status::NOT_FOUND)?
        .finish(cb)
        .await
        .map_err(|_| Status::UNAUTHORIZED)?;
    Ok(Json(json!({"session":session})))
}
async fn logout(State(app): Ctx, h: HeaderMap) -> Api<Status> {
    if let Some(p) = &app.provider {
        p.logout(bearer(&h)?).await
    }
    Ok(Status::NO_CONTENT)
}

async fn guard(State(host): State<String>, req: Request, next: Next) -> Response {
    if req
        .headers()
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        != Some(host.as_str())
        || (req.method() != "GET"
            && req
                .headers()
                .get(header::ORIGIN)
                .is_some_and(|o| *o != format!("http://{host}")))
    {
        return Status::FORBIDDEN.into_response();
    }
    let mut res = next.run(req).await;
    for (name, value) in [
        ("cache-control", "no-store"),
        ("referrer-policy", "no-referrer"),
        ("x-content-type-options", "nosniff"),
        (
            "content-security-policy",
            "default-src 'self'; style-src 'self' 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'; object-src 'none'",
        ),
    ] {
        res.headers_mut()
            .insert(name, header::HeaderValue::from_static(value));
    }
    res
}

#[tokio::main]
async fn main() -> Result<()> {
    let o = Options::parse();
    if o.generate_key {
        println!("{}", psina::random());
        return Ok(());
    }
    let owner = std::env::var("SHARILLA_OWNER_KEY").unwrap_or_default();
    ensure!(
        owner.len() == 43
            && owner
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')),
        "Set SHARILLA_OWNER_KEY using sharilla --generate-key"
    );
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", o.port)).await?;
    let host = listener.local_addr()?.to_string();
    let provider = match (o.issuer, o.client, o.reader) {
        (Some(issuer), Some(client), Some(reader)) => Some(psina::Provider::new(
            issuer,
            client,
            reader,
            format!("http://{host}/callback"),
            o.ca.map(std::fs::read).transpose()?,
        )?),
        _ => None,
    };
    let db = rusqlite::Connection::open(o.db)?;
    store::init(&db)?;
    let enabled = provider.is_some();
    let state = Arc::new(App {
        store: Mutex::new(db),
        owner,
        provider,
    });
    let index = || async { Html(include_str!("../web/dist/index.html")) };
    let app = Router::new()
        .route("/", get(index))
        .route("/callback", get(index))
        .route(
            "/app.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/dist/app.js"),
                )
            }),
        )
        .route(
            "/app.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css")],
                    include_str!("../web/dist/app.css"),
                )
            }),
        )
        .route(
            "/healthz",
            get(move || async move { Json(json!({"ready":true,"psina":enabled})) }),
        )
        .route("/api/v1/pages", get(list).post(create))
        .route("/api/v1/pages/{id}", get(read).merge(put(update)))
        .route("/auth/psina/start", post(start))
        .route("/auth/psina/finish", post(finish))
        .route("/auth/logout", post(logout))
        .layer(DefaultBodyLimit::max(1024 * 1024))
        .layer(middleware::from_fn_with_state(host.clone(), guard))
        .with_state(state);
    println!("http://{host}");
    axum::serve(listener, app).await?;
    Ok(())
}
