//! One explicit HTTPS origin. No proxy header can select an origin or redirect.
use anyhow::{Context, Result, ensure};
use axum::Router;
use hyper_util::{rt::TokioIo, service::TowerToHyperService};
use reqwest::Url;
use rustls::{
    ServerConfig,
    client::verify_server_name,
    pki_types::{CertificateDer, PrivateKeyDer, ServerName, pem::PemObject},
    server::ParsedCertificate,
};
use std::{
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};
use tokio::{net::TcpListener, sync::Semaphore, time::timeout};
use tokio_rustls::TlsAcceptor;

#[derive(clap::Args)]
pub struct Network {
    /// Enable TLS on a specific private or loopback IP and fixed port.
    #[arg(long, requires_all=["origin","tls_cert","tls_key"],conflicts_with="port")]
    listen: Option<SocketAddr>,
    /// Canonical URL clients will use, e.g. https://kb.studio.test:8443.
    #[arg(long, requires = "listen")]
    origin: Option<String>,
    /// PEM leaf certificate followed by intermediate certificates.
    #[arg(long, requires = "listen")]
    tls_cert: Option<PathBuf>,
    /// PEM private key. Restrict access to the service identity.
    #[arg(long, requires = "listen")]
    tls_key: Option<PathBuf>,
}

fn validate(addr: SocketAddr, origin: &str) -> Result<Url> {
    let url = Url::parse(origin).context("Invalid --origin")?;
    ensure!(
        url.scheme() == "https"
            && url.origin().ascii_serialization() == origin
            && addr.port() != 0
            && url.port_or_known_default() == Some(addr.port()),
        "Use canonical https://host[:port] without a trailing slash and the fixed listen port"
    );
    let local = match addr.ip() {
        IpAddr::V4(ip) => ip.is_private() || ip.is_loopback(),
        IpAddr::V6(ip) => ip.is_unique_local() || ip.is_loopback(),
    };
    ensure!(
        local,
        "Select a private LAN or loopback IP, not a wildcard or public address"
    );
    if let Ok(ip) = url
        .host_str()
        .context("Missing host")?
        .trim_matches(['[', ']'])
        .parse::<IpAddr>()
    {
        ensure!(ip == addr.ip(), "Literal origin IP must match --listen");
    }
    Ok(url)
}

pub struct Endpoint {
    pub listener: TcpListener,
    pub origin: String,
    pub tls: Option<TlsAcceptor>,
}
impl Network {
    pub async fn bind(self, port: u16) -> Result<Endpoint> {
        let Some(addr) = self.listen else {
            let listener = TcpListener::bind(("127.0.0.1", port)).await?;
            let origin = format!("http://{}", listener.local_addr()?);
            return Ok(Endpoint {
                listener,
                origin,
                tls: None,
            });
        };
        let origin = self.origin.context("Missing --origin")?;
        let url = validate(addr, &origin)?;
        let chain =
            CertificateDer::pem_file_iter(self.tls_cert.context("Missing TLS certificate")?)?
                .collect::<Result<Vec<_>, _>>()?;
        let leaf = ParsedCertificate::try_from(chain.first().context("Empty certificate chain")?)?;
        let name = ServerName::try_from(
            url.host_str()
                .context("Missing hostname")?
                .trim_matches(['[', ']']),
        )?;
        verify_server_name(&leaf, &name).context("TLS certificate does not cover --origin")?;
        let key = PrivateKeyDer::from_pem_file(self.tls_key.context("Missing TLS key")?)?;
        #[allow(
            deprecated,
            reason = "Use the same explicit ring provider as the existing mTLS listener"
        )]
        let crypto = Arc::new(rustls::crypto::ring::default_provider());
        let mut config = ServerConfig::builder_with_provider(crypto)
            .with_safe_default_protocol_versions()?
            .with_no_client_auth()
            .with_single_cert(chain, key)
            .context("Invalid TLS certificate or mismatched key")?;
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        let listener = TcpListener::bind(addr)
            .await
            .context("Cannot bind HTTPS address")?;
        Ok(Endpoint {
            listener,
            origin,
            tls: Some(TlsAcceptor::from(Arc::new(config))),
        })
    }
}

impl Endpoint {
    pub async fn serve(self, app: Router) -> Result<()> {
        println!("{}", self.origin);
        let Some(tls) = self.tls else {
            axum::serve(self.listener, app).await?;
            return Ok(());
        };
        let slots = Arc::new(Semaphore::new(128));
        loop {
            let (socket, _) = match self.listener.accept().await {
                Ok(pair) => pair,
                Err(_) => {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                }
            };
            let Ok(permit) = slots.clone().try_acquire_owned() else {
                continue;
            };
            let acceptor = tls.clone();
            let service = TowerToHyperService::new(app.clone());
            tokio::spawn(async move {
                let _slot = permit;
                let Ok(Ok(stream)) = timeout(Duration::from_secs(8), acceptor.accept(socket)).await
                else {
                    return;
                };
                let _ = timeout(
                    Duration::from_secs(120),
                    hyper::server::conn::http1::Builder::new()
                        .keep_alive(false)
                        .max_headers(64)
                        .max_buf_size(64 * 1024)
                        .serve_connection(TokioIo::new(stream), service),
                )
                .await;
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fixed_origin_and_private_interface() {
        let addr = "192.168.10.2:8443".parse().unwrap();
        assert!(validate(addr, "https://kb.studio.test:8443").is_ok());
        for origin in [
            "http://kb.studio.test:8443",
            "https://kb.studio.test:8443/",
            "https://kb.studio.test",
            "https://u@kb.studio.test:8443",
            "https://kb.studio.test:8443/a",
            "https://kb.studio.test:8443?bad",
            "https://192.168.10.3:8443",
        ] {
            assert!(validate(addr, origin).is_err());
        }
        for address in [
            "0.0.0.0:8443",
            "[::]:8443",
            "203.0.113.1:8443",
            "127.0.0.1:0",
        ] {
            assert!(validate(address.parse().unwrap(), "https://kb.studio.test:8443").is_err());
        }
    }
}
