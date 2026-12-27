#![forbid(unsafe_code)]
mod access;
mod bridge;
mod db;
mod document;
mod drafts;
mod extensions;
mod images;
mod library;
mod psina;
mod search;
mod server;
mod storage;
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
    #[arg(long,conflicts_with_all=["db","migrate_to_postgres"])]
    postgres: bool,
    #[arg(long)]
    migrate_to_postgres: bool,
    #[arg(long, default_value_t = 0)]
    port: u16,
    #[command(flatten)]
    network: server::Network,
    /// Read the owner key from a protected file instead of the environment.
    #[arg(long)]
    owner_key_file: Option<std::path::PathBuf>,
    /// Protected PSina web client secret. Required with HTTPS and --issuer.
    #[arg(long, requires_all=["issuer","listen"])]
    client_secret_file: Option<std::path::PathBuf>,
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
    #[arg(long)]
    no_page_cards: bool,
    #[arg(long)]
    files: Option<std::path::PathBuf>,
    /// Maximum bytes per upload (legacy image route is also limited to 5 MiB).
    #[arg(long, default_value_t=16_777_216, value_parser=clap::value_parser!(u64).range(1..=67_108_864))]
    file_limit: u64,
    /// Logical quota including retained versions and drafts.
    #[arg(long, default_value_t=1_073_741_824, value_parser=clap::value_parser!(i64).range(1..))]
    file_quota: i64,
    /// Trusted, read-only local catalog. Disabled by default.
    #[arg(long)]
    file_catalog: Option<std::path::PathBuf>,
    /// Verify the local files in an offline restored database and exit.
    #[arg(long,conflicts_with_all=["migrate_to_postgres","generate_key"])]
    verify_files: bool,
    /// Dedicated local POTaskUHA mTLS endpoint, disabled by default.
    #[arg(long)]
    potask: Option<std::path::PathBuf>,
}

struct App {
    store: Mutex<db::Connection>,
    owner: String,
    dummy: String,
    provider: Option<psina::Provider>,
    page_cards: bool,
    files: std::path::PathBuf,
    policy: images::Policy,
    extensions: extensions::Registry,
    bridge: Option<Arc<bridge::Bridge>>,
}
type Shared = Arc<App>;
#[derive(Debug)]
struct Failure(Status);
impl From<Status> for Failure {
    fn from(s: Status) -> Self {
        Self(s)
    }
}
impl From<anyhow::Error> for Failure {
    fn from(_: anyhow::Error) -> Self {
        Self(Status::INTERNAL_SERVER_ERROR)
    }
}
impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        self.0.into_response()
    }
}
type Api<T> = Result<T, Failure>;
type Ctx = State<Shared>;

fn bearer(h: &HeaderMap) -> Api<&str> {
    h.get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .ok_or(Failure(Status::UNAUTHORIZED))
}

impl App {
    async fn db<T: Send + 'static>(
        self: Arc<Self>,
        f: impl FnOnce(&mut db::Connection) -> Api<T> + Send + 'static,
    ) -> Api<T> {
        tokio::task::spawn_blocking(move || {
            let mut db = self
                .store
                .lock()
                .map_err(|_| Status::INTERNAL_SERVER_ERROR)?;
            f(&mut db)
        })
        .await
        .map_err(|_| Status::INTERNAL_SERVER_ERROR)?
    }

    async fn authorized<T: Send + 'static>(
        self: Arc<Self>,
        h: &HeaderMap,
        f: impl FnOnce(&db::Transaction<'_>, access::Access) -> Api<T> + Send + 'static,
    ) -> Api<T> {
        let key = bearer(h)?;
        let identity = if key == self.owner {
            access::Identity::Owner
        } else if key.starts_with("local.") {
            access::Identity::Local(key.to_owned())
        } else if !key.starts_with("l2.")
            && let Some(p) = &self.provider
            && p.active(key).await
        {
            access::Identity::Psina
        } else {
            return Err(Status::UNAUTHORIZED.into());
        };
        self.db(move |db| {
            // Resolve membership and grants in the same snapshot as the operation.
            let tx = db.transaction()?;
            let who = identity.resolve(&tx)?;
            let result = f(&tx, who)?;
            tx.commit()?;
            Ok(result)
        })
        .await
    }
}

#[derive(serde::Deserialize, Default)]
struct Filter {
    q: Option<String>,
}

async fn list(
    State(app): Ctx,
    h: HeaderMap,
    axum::extract::Query(filter): axum::extract::Query<Filter>,
) -> Api<Json<Value>> {
    app.authorized(&h, move |db, a| {
        let needle = filter.q.unwrap_or_default().to_lowercase();
        Ok(Json(library::Tree::load(db)?.listing(db, &a, &needle)?))
    })
    .await
}
async fn read(State(app): Ctx, h: HeaderMap, Path(id): Path<String>) -> Api<Json<document::View>> {
    app.authorized(&h, move |db, a| {
        library::Tree::load(db)?.check(&a, &id, false, false)?;
        let page = store::read(db, &id)?.ok_or(Status::NOT_FOUND)?;
        if a.role == "operator" {
            access::audit(db, &a.login, "read", &id, &page.revision.to_string())?
        }
        Ok(Json(document::view(db, page)?))
    })
    .await
}

async fn history(
    State(app): Ctx,
    h: HeaderMap,
    Path(id): Path<String>,
) -> Api<Json<Vec<store::Entry>>> {
    app.authorized(&h, move |db, a| {
        library::Tree::load(db)?.check(&a, &id, false, true)?;
        let rows = store::history(db, &id)?;
        if rows.is_empty() {
            return Err(Status::NOT_FOUND.into());
        }
        Ok(Json(rows))
    })
    .await
}
async fn version(
    State(app): Ctx,
    h: HeaderMap,
    Path((id, rev)): Path<(String, i64)>,
) -> Api<Json<document::View>> {
    app.authorized(&h, move |db, a| {
        library::Tree::load(db)?.check(&a, &id, false, true)?;
        let page = store::version(db, &id, rev)?.ok_or(Status::NOT_FOUND)?;
        Ok(Json(document::view(db, page)?))
    })
    .await
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Export {
    portable: Option<bool>,
    revision: Option<i64>,
}
async fn export(
    State(app): Ctx,
    h: HeaderMap,
    Path(id): Path<String>,
    axum::extract::Query(q): axum::extract::Query<Export>,
) -> Api<Response> {
    let expand = app.page_cards && q.portable.unwrap_or(false);
    app.authorized(&h, move |db, a| {
        let tree = library::Tree::load(db)?;
        tree.check(&a, &id, false, true)?;
        let p = match q.revision {
            Some(rev) => store::version(db, &id, rev)?,
            None => store::read(db, &id)?,
        }
        .ok_or(Status::NOT_FOUND)?;
        let body = if expand {
            document::portable(db, &a, &tree, &p.body)?
        } else {
            p.body
        };
        Ok((
            [
                (header::CONTENT_TYPE, "text/markdown; charset=utf-8"),
                (header::CONTENT_DISPOSITION, "attachment; filename=page.md"),
            ],
            body,
        )
            .into_response())
    })
    .await
}
async fn diagnostics(State(app): Ctx, h: HeaderMap) -> Api<Json<Value>> {
    let enabled = app.provider.is_some();
    app.authorized(&h, move |db, a| {
        if !matches!(a.role, "operator" | "owner") {
            return Err(Status::FORBIDDEN.into());
        }
        let sql = if db.is_pg() {
            "SELECT current_setting('server_version')"
        } else {
            "SELECT sqlite_version()"
        };
        let version: String = db.query_row(sql, &[], |r| r.get(0))?;
        let mut info = json!({"version":env!("CARGO_PKG_VERSION"),"psina":enabled});
        info[if db.is_pg() { "postgres" } else { "sqlite" }] = json!(version);
        Ok(Json(info))
    })
    .await
}
async fn save(
    app: Shared,
    h: HeaderMap,
    id: Option<String>,
    edit: store::Edit,
) -> Api<Json<document::View>> {
    app.authorized(&h, move |db, a| publish_edit(db, &a, id, edit))
        .await
}
fn publish_edit(
    db: &db::Transaction<'_>,
    a: &access::Access,
    id: Option<String>,
    edit: store::Edit,
) -> Api<Json<document::View>> {
    let tree = library::Tree::load(db)?;
    if let Some(key) = &id {
        tree.check(a, key, true, false)?;
        if edit.parent_id.is_some() || edit.space_id.is_some() {
            return Err(Status::BAD_REQUEST.into());
        }
    } else if matches!(a.role, "psina" | "operator") {
        return Err(Status::FORBIDDEN.into());
    }
    if edit.body.contains('\0')
        || edit.title.contains('\0')
        || edit.title.trim().is_empty()
        || edit.title.chars().count() > 180
        || edit.base_revision < 0
        || (edit.base_revision == 0) != id.is_none()
    {
        return Err(Status::BAD_REQUEST.into());
    }
    let space = edit.space_id.as_deref().unwrap_or("main");
    let key = match id {
        Some(key) => {
            tree.check_stamp(Some(&key), space, edit.stamp.as_deref())?;
            key
        }
        None => {
            let key = psina::random();
            tree.attach(db, a, &key, space, edit.parent_id.as_deref())?;
            tree.check_stamp(None, space, edit.stamp.as_deref())?;
            key
        }
    };
    let p = store::save(db, key, edit)?.ok_or(Status::CONFLICT)?;
    document::publish(db, a, p)
}
async fn update(
    State(app): Ctx,
    h: HeaderMap,
    Path(id): Path<String>,
    Json(edit): Json<store::Edit>,
) -> Api<Json<document::View>> {
    save(app, h, Some(id), edit).await
}
async fn create(
    State(app): Ctx,
    h: HeaderMap,
    Json(edit): Json<store::Edit>,
) -> Api<Json<document::View>> {
    save(app, h, None, edit).await
}

async fn start(State(app): Ctx) -> Api<Json<Value>> {
    app.provider
        .as_ref()
        .ok_or(Status::NOT_FOUND)?
        .start()
        .await
        .map(Json)
        .map_err(|_| Failure(Status::BAD_GATEWAY))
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
    let token = bearer(&h)?.to_owned();
    if token.starts_with("local.") {
        app.db(move |db| access::logout(db, &token)).await?
    } else if let Some(p) = &app.provider {
        p.logout(&token).await
    }
    Ok(Status::NO_CONTENT)
}

async fn guard(State(origin): State<String>, req: Request, next: Next) -> Response {
    let host = origin.split_once("://").unwrap().1;
    let headers = req.headers();
    let valid = headers.get_all(header::HOST).iter().count() == 1
        && headers
            .get(header::HOST)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|s| s.eq_ignore_ascii_case(host))
        && req.uri().authority().is_none()
        && headers.get_all(header::ORIGIN).iter().count() <= 1
        && headers
            .get(header::ORIGIN)
            .is_none_or(|value| value == origin.as_str());
    let mut res = if valid {
        next.run(req).await
    } else {
        Status::FORBIDDEN.into_response()
    };
    for (name, value) in [
        ("cache-control", "no-store"),
        ("referrer-policy", "no-referrer"),
        ("x-content-type-options", "nosniff"),
        (
            "content-security-policy",
            "default-src 'self'; img-src 'self' blob:; style-src 'self' 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'; object-src 'none'",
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
    if o.migrate_to_postgres {
        tokio::task::spawn_blocking(move || storage::migrate(&o.db)).await??;
        println!("Migration verified. Use --postgres to select PostgreSQL.");
        return Ok(());
    }
    let files = o.files.unwrap_or_else(|| {
        if o.postgres || o.db == ":memory:" {
            "sharilla.files".into()
        } else {
            format!("{}.files", o.db).into()
        }
    });
    if o.verify_files {
        let count = tokio::task::spawn_blocking(move || {
            let db = if o.postgres {
                db::Connection::postgres()?
            } else {
                db::Connection::SQLite(rusqlite::Connection::open_with_flags(
                    o.db,
                    rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
                )?)
            };
            images::verify(&db, &files)
        })
        .await??;
        println!("Verified {count} local attachment versions.");
        return Ok(());
    }
    let owner = match o.owner_key_file {
        Some(file) => std::fs::read_to_string(file)?.trim().to_owned(),
        None => std::env::var("SHARILLA_OWNER_KEY").unwrap_or_default(),
    };
    ensure!(
        owner.len() == 43
            && owner
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')),
        "Set SHARILLA_OWNER_KEY using sharilla --generate-key"
    );
    let endpoint = o.network.bind(o.port).await?;
    ensure!(
        endpoint.tls.is_none() || o.issuer.is_none() || o.client_secret_file.is_some(),
        "HTTPS with PSina requires --client-secret-file and a web client"
    );
    let provider = match (o.issuer, o.client, o.reader) {
        (Some(issuer), Some(client), Some(reader)) => Some(psina::Provider::new(
            issuer,
            client,
            reader,
            format!("{}/callback", endpoint.origin),
            o.client_secret_file
                .map(std::fs::read_to_string)
                .transpose()?
                .map(|s| s.trim().to_owned()),
            o.ca.map(std::fs::read).transpose()?,
        )?),
        _ => None,
    };
    let root = files.clone();
    let db = tokio::task::spawn_blocking(move || {
        let mut db = if o.postgres {
            storage::postgres()
        } else {
            storage::sqlite(&o.db)
        }?;
        images::prepare(&mut db, &root)?;
        anyhow::Ok(db)
    })
    .await??;

    let limit = o.file_limit as usize;
    let dummy =
        access::dummy().map_err(|_| anyhow::anyhow!("Cannot initialise password hashing"))?;
    let enabled = provider.is_some();
    let page_cards = !o.no_page_cards;
    let bridge = o
        .potask
        .map(bridge::Bridge::load)
        .transpose()?
        .map(Arc::new);
    let linked = bridge.is_some();
    let state = Arc::new(App {
        bridge,
        page_cards,
        store: Mutex::new(db),
        extensions: Default::default(),
        files,
        policy: images::Policy {
            limit,
            quota: o.file_quota,
            catalog: o.file_catalog,
        },
        owner,
        dummy,
        provider,
    });
    if let Some(b) = &state.bridge {
        b.listen(state.clone()).await?;
    }
    let index = || async { Html(include_str!("../web/dist/index.html")) };
    let app = Router::new()
        .route("/", get(index))
        .route("/callback", get(index))
        .route("/integrations/potask/links/{key}/{rev}", get(index))
        .route("/integrations/potask/handoffs/{key}", get(index))
        .route("/api/v1/potask", post(bridge::local))
        .route(
            "/integrations/potask/links/{key}/{rev}/drafts/{assignment}",
            get(index),
        )
        .route("/api/v1/l2", post(bridge::l2::human))
        .route("/api/v1/l2/{operation}", post(bridge::l2::agent))
        .route(
            "/pdf.mjs",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/dist/pdf.mjs"),
                )
            }),
        )
        .route(
            "/pdf.worker.mjs",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/dist/pdf.worker.mjs"),
                )
            }),
        )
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
            get(move || async move {
                Json(json!({"ready":true,"psina":enabled,"page_cards":page_cards,"potask":linked}))
            }),
        )
        .route("/api/v1/drafts", get(drafts::list).post(drafts::create))
        .route(
            "/api/v1/drafts/{id}",
            get(drafts::read).put(drafts::update).delete(drafts::remove),
        )
        .route("/api/v1/drafts/{id}/publish", post(drafts::publish))
        .route(
            "/api/v1/drafts/{id}/images",
            post(images::upload).layer(DefaultBodyLimit::max(limit.min(5 * 1024 * 1024))),
        )
        .route("/api/v1/drafts/{id}/images/{image}", get(images::draft))
        .route("/api/v1/pages/{id}/images/{image}", get(images::published))
        .route(
            "/api/v1/drafts/{id}/files",
            post(images::upload_file).layer(DefaultBodyLimit::max(limit)),
        )
        .route("/api/v1/drafts/{id}/references", post(images::reference))
        .route("/api/v1/drafts/{id}/files/{image}", get(images::draft))
        .route("/api/v1/pages/{id}/files/{image}", get(images::published))
        .route("/api/v1/extensions", post(extensions::register))
        .route(
            "/api/v1/extensions/{name}",
            put(extensions::grant).delete(extensions::disable),
        )
        .route(
            "/api/v1/pages/{page}/extensions/{name}",
            post(extensions::invoke),
        )
        .route("/api/v1/search", get(search::find))
        .route("/api/v1/pages/{id}/backlinks", get(search::backlinks))
        .route("/api/v1/tree", post(library::change))
        .route("/api/v1/pages", get(list).post(create))
        .route("/api/v1/pages/{id}", get(read).merge(put(update)))
        .route(
            "/api/v1/pages/{id}/sections/{sid}",
            get(document::read_section).patch(document::patch),
        )
        .route(
            "/api/v1/pages/{id}/revisions/{rev}/restore",
            post(document::restore),
        )
        .route("/api/v1/pages/{id}/history", get(history))
        .route("/api/v1/pages/{id}/revisions/{rev}", get(version))
        .route("/api/v1/pages/{id}/export", get(export))
        .route("/api/v1/diagnostics", get(diagnostics))
        .route("/api/v1/admin", get(access::dashboard).post(access::change))
        .route("/auth/local", post(access::login))
        .route("/auth/psina/start", post(start))
        .route("/auth/psina/finish", post(finish))
        .route("/auth/logout", post(logout))
        .route(
            "/backchannel",
            post(psina::backchannel).layer(DefaultBodyLimit::max(32768)),
        )
        .layer(DefaultBodyLimit::max(1024 * 1024))
        .layer(middleware::from_fn_with_state(
            endpoint.origin.clone(),
            guard,
        ))
        .with_state(state);
    endpoint.serve(app).await
}
