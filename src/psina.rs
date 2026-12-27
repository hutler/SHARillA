//! PSina native OIDC client. Only the local reader binding grants access.
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header};
use reqwest::{Client, RequestBuilder, Url};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::Mutex;

pub fn random() -> String {
    B64.encode(rand::random::<[u8; 32]>())
}
fn now() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}

pub struct Provider {
    issuer: String,
    client_id: String,
    reader: String,
    callback: String,
    http: Client,
    attempts: Mutex<HashMap<String, Attempt>>,
    sessions: Mutex<HashMap<String, (String, u64)>>,
}
struct Attempt {
    state: String,
    nonce: String,
    verifier: String,
    created: Instant,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Callback {
    proof: String,
    state: String,
    iss: String,
    code: String,
}

async fn get(request: RequestBuilder) -> Result<Value> {
    let mut res = request.send().await?;
    ensure!(res.status() == 200);
    let mut body = Vec::new();
    while let Some(bytes) = res.chunk().await? {
        ensure!(bytes.len() + body.len() <= 65536);
        body.extend_from_slice(&bytes);
    }
    Ok(serde_json::from_slice(&body)?)
}
impl Provider {
    pub fn new(
        issuer: String,
        client_id: String,
        reader: String,
        callback: String,
        ca: Option<Vec<u8>>,
    ) -> Result<Self> {
        let url = Url::parse(&issuer)?;
        ensure!(
            url.scheme() == "https" && url.origin().ascii_serialization() == issuer,
            "Use the canonical PSina HTTPS origin"
        );
        ensure!(
            !client_id.is_empty() && !reader.is_empty(),
            "Missing PSina binding"
        );
        let mut builder = Client::builder()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(8))
            .no_proxy();
        if let Some(cert) = ca {
            builder = builder.add_root_certificate(reqwest::Certificate::from_pem(&cert)?)
        }
        Ok(Self {
            issuer,
            client_id,
            reader,
            callback,
            http: builder.build()?,
            attempts: Mutex::default(),
            sessions: Mutex::default(),
        })
    }

    pub async fn start(&self) -> Result<Value> {
        let meta = get(self
            .http
            .get(format!("{}/.well-known/openid-configuration", self.issuer)))
        .await?;
        ensure!(meta["issuer"] == self.issuer);
        for (field, path) in [
            ("authorization_endpoint", "authorize"),
            ("token_endpoint", "token"),
            ("jwks_uri", "jwks"),
            ("userinfo_endpoint", "userinfo"),
        ] {
            ensure!(meta[field] == format!("{}/oidc/{path}", self.issuer));
        }
        let attempt = Attempt {
            state: random(),
            nonce: random(),
            verifier: random(),
            created: Instant::now(),
        };
        let mut url = Url::parse(&format!("{}/oidc/authorize", self.issuer))?;
        url.query_pairs_mut().extend_pairs([
            ("response_type", "code"),
            ("scope", "openid"),
            ("client_id", &self.client_id),
            ("redirect_uri", &self.callback),
            ("state", &attempt.state),
            ("nonce", &attempt.nonce),
            ("code_challenge_method", "S256"),
            (
                "code_challenge",
                &B64.encode(Sha256::digest(attempt.verifier.as_bytes())),
            ),
        ]);
        let proof = random();
        let mut pending = self.attempts.lock().await;
        pending.retain(|_, a| a.created.elapsed().as_secs() < 300);
        ensure!(pending.len() < 64);
        pending.insert(proof.clone(), attempt);
        Ok(json!({"url":url.as_str(),"proof":proof}))
    }

    async fn verify(&self, jwt: &str, nonce: &str) -> Result<u64> {
        let h = decode_header(jwt)?;
        ensure!(h.alg == Algorithm::EdDSA && h.typ.as_deref() == Some("JWT"));
        let kid = h.kid.context("missing kid")?;
        let keys = get(self.http.get(format!("{}/oidc/jwks", self.issuer))).await?;
        let mut matches = keys["keys"]
            .as_array()
            .context("missing keys")?
            .iter()
            .filter(|k| k["kid"] == kid);
        let key = matches.next().context("unknown kid")?;
        ensure!(
            matches.next().is_none()
                && key["kty"] == "OKP"
                && key["crv"] == "Ed25519"
                && key["alg"] == "EdDSA"
                && key["use"] == "sig"
        );
        let x = key["x"].as_str().context("missing key")?;
        let raw = B64.decode(x)?;
        ensure!(raw.len() == 32 && format!("{:x}", Sha256::digest(raw)) == kid);
        let mut v = Validation::new(Algorithm::EdDSA);
        v.set_audience(&[&self.client_id]);
        v.set_issuer(&[&self.issuer]);
        v.leeway = 0;
        v.validate_nbf = true;
        let c = decode::<Value>(jwt, &DecodingKey::from_ed_components(x)?, &v)?.claims;
        ensure!(
            c["sub"] == self.reader
                && c["aud"] == self.client_id
                && c["azp"] == self.client_id
                && c["nonce"] == nonce
                && c["acr"] == "urn:psina:mfa"
                && c.get("events").is_none()
                && c["sid"].as_str().is_some_and(|s| !s.is_empty())
        );
        let amr = &c["amr"];
        ensure!(
            amr == &json!(["pwd", "otp"])
                || amr == &json!(["pwd", "recovery"])
                || amr == &json!(["federated", "mfa"])
        );
        let time = now()?;
        let iat = c["iat"].as_u64().context("iat")?;
        let exp = c["exp"].as_u64().context("exp")?;
        let auth = c["auth_time"].as_u64().context("auth_time")?;
        ensure!(
            auth <= iat
                && iat <= time
                && time - auth < 28800
                && exp > time
                && exp - iat <= 300
                && c["nbf"] == iat
        );
        Ok(exp)
    }

    pub async fn finish(&self, cb: Callback) -> Result<String> {
        let a = self
            .attempts
            .lock()
            .await
            .remove(&cb.proof)
            .context("unknown attempt")?;
        ensure!(
            a.created.elapsed().as_secs() < 300
                && a.state == cb.state
                && cb.iss == self.issuer
                && cb.code.len() == 43
                && B64.decode(&cb.code)?.len() == 32
        );
        let reply = get(self
            .http
            .post(format!("{}/oidc/token", self.issuer))
            .form(&[
                ("grant_type", "authorization_code"),
                ("code", &cb.code),
                ("client_id", &self.client_id),
                ("redirect_uri", &self.callback),
                ("code_verifier", &a.verifier),
            ]))
        .await?;
        ensure!(reply["token_type"] == "Bearer" && reply["scope"] == "openid");
        let exp = self
            .verify(reply["id_token"].as_str().context("id token")?, &a.nonce)
            .await?;
        let access = reply["access_token"].as_str().context("access")?;
        ensure!(self.check(access).await);
        let session = random();
        let time = now()?;
        let mut sessions = self.sessions.lock().await;
        sessions.retain(|_, (_, end)| *end > time);
        if sessions.len() >= 128 {
            bail!("session capacity")
        }
        sessions.insert(session.clone(), (access.to_owned(), exp));
        Ok(session)
    }

    async fn check(&self, access: &str) -> bool {
        get(self
            .http
            .get(format!("{}/oidc/userinfo", self.issuer))
            .bearer_auth(access))
        .await
        .is_ok_and(|v| v["sub"] == self.reader)
    }

    pub async fn active(&self, session: &str) -> bool {
        let record = self.sessions.lock().await.get(session).cloned();
        if let Some((access, exp)) = record {
            if self.check(&access).await && now().is_ok_and(|t| t < exp) {
                return true;
            }
            self.logout(session).await;
        }
        false
    }

    pub async fn logout(&self, session: &str) {
        self.sessions.lock().await.remove(session);
    }
}
