//! One pinned loopback peer, HTTP/1 over mutual TLS. No browser credentials.
use super::{Bridge, Config, Frame, dispatch};
use crate::{Api, Shared, Status};
use anyhow::{Result, ensure};
use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, Request, Uri, header},
    response::IntoResponse,
    routing::post,
};
use hyper_util::{rt::TokioIo, service::TowerToHyperService};
use rustls::{
    ClientConfig, RootCertStore, ServerConfig,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
    server::WebPkiClientVerifier,
};
use serde_json::{Value, json};
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::Semaphore,
    time::timeout,
};
use tokio_rustls::{TlsAcceptor, TlsConnector};

const CAP: usize = 256 * 1024;
const BUDGET: Duration = Duration::from_secs(2);
const OFF: Status = Status::SERVICE_UNAVAILABLE;
pub struct Channel {
    accept: TlsAcceptor,
    connect: TlsConnector,
    peer: CertificateDer<'static>,
    permits: Semaphore,
}
impl Bridge {
    pub fn load(root: PathBuf) -> Result<Self> {
        let mut cfg: Config = serde_json::from_slice(&std::fs::read(root.join("bridge.json"))?)?;
        cfg.validate()?;
        if let Some(reader) = cfg.smelter.as_mut() {
            ensure!(cfg.l2, "Smelter evidence requires L2");
            reader.init(&root)?;
        }
        let cert = CertificateDer::from_pem_file(root.join("cert.pem"))?;
        let peer = CertificateDer::from_pem_file(root.join("peer.pem"))?;
        let key = PrivateKeyDer::from_pem_file(root.join("key.pem"))?;
        ensure!(peer != cert, "Separate peer identity required");
        let mut roots = RootCertStore::empty();
        roots.add(peer.clone())?;
        #[allow(
            deprecated,
            reason = "Use the same ring provider as SHARillA PostgreSQL and POTaskUHA"
        )]
        let crypto = Arc::new(rustls::crypto::ring::default_provider());
        let verify =
            WebPkiClientVerifier::builder_with_provider(Arc::new(roots.clone()), crypto.clone())
                .build()?;
        let server = ServerConfig::builder_with_provider(crypto.clone())
            .with_safe_default_protocol_versions()?
            .with_client_cert_verifier(verify)
            .with_single_cert(vec![cert.clone()], key.clone_key())?;
        let client = ClientConfig::builder_with_provider(crypto)
            .with_safe_default_protocol_versions()?
            .with_root_certificates(roots)
            .with_client_auth_cert(vec![cert.clone()], key)?;
        let channel = Channel {
            peer: peer.clone(),
            accept: TlsAcceptor::from(Arc::new(server)),
            connect: TlsConnector::from(Arc::new(client)),
            permits: Semaphore::new(16),
        };
        Ok(Self::new(cfg, channel, &cert, &peer))
    }
    pub async fn listen(&self, app: Shared) -> Result<()> {
        let listener = TcpListener::bind(self.cfg.listen).await?;
        let router = Router::new()
            .route("/bridge/v1", post(incoming))
            .layer(DefaultBodyLimit::max(CAP))
            .with_state(app);
        let gate = Arc::new(Semaphore::new(16));
        let accept = self.channel.accept.clone();
        let peer = self.channel.peer.clone();
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let Ok(permit) = gate.clone().try_acquire_owned() else {
                    continue;
                };
                let (tls, pin, service) = (
                    accept.clone(),
                    peer.clone(),
                    TowerToHyperService::new(router.clone()),
                );
                tokio::spawn(async move {
                    let _permit = permit;
                    let _ = timeout(BUDGET, async move {
                        let Ok(socket) = tls.accept(stream).await else {
                            return;
                        };
                        if socket
                            .get_ref()
                            .1
                            .peer_certificates()
                            .and_then(|c| c.first())
                            != Some(&pin)
                        {
                            return;
                        }
                        let _ = hyper::server::conn::http1::Builder::new()
                            .keep_alive(false)
                            .serve_connection(TokioIo::new(socket), service)
                            .await;
                    })
                    .await;
                });
            }
        });
        Ok(())
    }
    async fn exchange(&self, op: &str, data: Value) -> Result<Value> {
        let _permit = self.channel.permits.try_acquire()?;
        let request = self.frame(op, data);
        let stream = TcpStream::connect(self.cfg.peer).await?;
        let tls = self
            .channel
            .connect
            .connect(self.cfg.peer.ip().into(), stream)
            .await?;
        ensure!(
            tls.get_ref().1.peer_certificates().and_then(|c| c.first()) == Some(&self.channel.peer),
            "peer"
        );
        let (mut client, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tls)).await?;
        tokio::spawn(async move {
            let _ = timeout(BUDGET, conn).await;
        });
        let response = client
            .send_request(
                Request::post("/bridge/v1")
                    .header(header::HOST, self.cfg.peer.to_string())
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::CONNECTION, "close")
                    .body(Body::from(serde_json::to_vec(&request)?))?,
            )
            .await?;
        ensure!(
            response.status() == Status::OK && is_json(response.headers()),
            "invalid response"
        );
        let bytes = to_bytes(Body::new(response.into_body()), CAP).await?;
        let reply: Frame = serde_json::from_slice(&bytes)?;
        ensure!(
            reply.version == 1
                && reply.op == op
                && reply.sender == request.recipient
                && reply.recipient == request.sender
                && reply.project_id == request.project_id
                && reply.space_id == request.space_id
                && reply.request_id == request.request_id
                && reply.data.is_object(),
            "context mismatch"
        );
        match reply.result.as_deref() {
            Some("ok") => Ok(reply.data),
            Some("unavailable" | "revoked") if reply.data == json!({}) => Ok(Value::Null),
            _ => anyhow::bail!("unexpected result"),
        }
    }
    pub async fn call(&self, op: &str, data: Value) -> Api<Value> {
        let exchange = |method, body| async move {
            timeout(BUDGET, self.exchange(method, body))
                .await
                .map_err(|_| OFF)?
                .map_err(|_| OFF)
        };
        let features = exchange("capabilities", json!({})).await?;
        let ops = features["operations"].as_array().ok_or(OFF)?;
        if features.as_object().is_none_or(|o| o.len() != 1)
            || !ops.iter().all(Value::is_string)
            || !ops.iter().any(|v| v == op)
        {
            return Err(OFF.into());
        }
        let result = exchange(op, data).await?;
        if result.is_null() {
            return Err(Status::NOT_FOUND.into());
        }
        Ok(result)
    }
}
fn is_json(h: &HeaderMap) -> bool {
    !h.contains_key(header::CONTENT_ENCODING)
        && h.get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| {
                v.split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .eq_ignore_ascii_case("application/json")
            })
}
async fn incoming(
    State(app): State<Shared>,
    uri: Uri,
    h: HeaderMap,
    body: axum::body::Bytes,
) -> Result<impl IntoResponse, Status> {
    if uri != "/bridge/v1"
        || !is_json(&h)
        || [header::AUTHORIZATION, header::ORIGIN, header::COOKIE]
            .iter()
            .any(|k| h.contains_key(k))
    {
        return Err(Status::BAD_REQUEST);
    }
    let raw: Value = serde_json::from_slice(&body).map_err(|_| Status::BAD_REQUEST)?;
    if raw.get("result").is_some() {
        return Err(Status::BAD_REQUEST);
    }
    let frame: Frame = serde_json::from_slice(&body).map_err(|_| Status::BAD_REQUEST)?;
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(dispatch(app, frame).await),
    ))
}
