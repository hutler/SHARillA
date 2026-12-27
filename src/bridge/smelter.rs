//! Optional local evidence reader. It has a dedicated pinned certificate.
//! No URLs, access tokens, article text or binary packages cross this boundary.
use super::*;
use std::path::Path;
use std::time::Duration;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Reader {
    instance_id: String,
    project: String,
    port: u16,
    #[serde(skip)]
    client: Option<reqwest::Client>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Package {
    instance_id: String,
    project: String,
    pipeline_id: String,
    run_id: String,
    attempt_id: String,
    path: String,
    sha256: String,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    pub evidence_id: String,
    pub reference: Package,
}

impl Reader {
    pub(super) fn init(&mut self, root: &Path) -> anyhow::Result<()> {
        anyhow::ensure!(
            identifier(&self.instance_id) && identifier(&self.project) && self.port != 0,
            "Invalid Smelter reader"
        );
        let cert = std::fs::read(root.join("smelter.pem"))?;
        let mut identity = std::fs::read(root.join("cert.pem"))?;
        anyhow::ensure!(
            cert != identity && cert != std::fs::read(root.join("peer.pem"))?,
            "Use a separate Smelter reader certificate"
        );
        identity.push(b'\n');
        identity.extend(std::fs::read(root.join("key.pem"))?);
        self.client = Some(
            reqwest::Client::builder()
                .no_proxy()
                .https_only(true)
                .tls_built_in_root_certs(false)
                .add_root_certificate(reqwest::Certificate::from_pem(&cert)?)
                .identity(reqwest::Identity::from_pem(&identity)?)
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(10))
                .build()?,
        );
        Ok(())
    }

    pub(super) async fn check(&self, evidence: &Evidence, request: Value) -> Api<Value> {
        let r = &evidence.reference;
        if r.instance_id != self.instance_id
            || r.project != self.project
            || ![
                &evidence.evidence_id,
                &r.pipeline_id,
                &r.run_id,
                &r.attempt_id,
            ]
            .iter()
            .all(|s| identifier(s))
            || r.sha256.len() != 64
            || !r
                .sha256
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            || r.path.len() > 1024
            || r.path
                .chars()
                .any(|c| c.is_control() || "\\?#:%".contains(c))
            || r.path.split('/').any(|p| matches!(p, "" | "." | ".."))
        {
            return Err(HIDDEN.into());
        }
        let mut res = self
            .client
            .as_ref()
            .ok_or(HIDDEN)?
            .post(format!("https://127.0.0.1:{}/smelter/v1", self.port))
            .json(&request)
            .send()
            .await
            .map_err(|_| HIDDEN)?;
        if res.status() != Status::OK {
            return Err(HIDDEN.into());
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = res.chunk().await.map_err(|_| HIDDEN)? {
            if bytes.len() + chunk.len() > 8192 {
                return Err(HIDDEN.into());
            }
            bytes.extend_from_slice(&chunk)
        }
        let actual: Value = serde_json::from_slice(&bytes).map_err(|_| HIDDEN)?;
        let mut expected = json!(r);
        expected["allowed"] = json!(true);
        if actual != expected {
            return Err(HIDDEN.into());
        }
        Ok(actual)
    }
}
