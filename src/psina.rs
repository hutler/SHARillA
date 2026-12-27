//! PSina native and confidential web OIDC client. Only the local reader binding grants access.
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
    secret: Option<String>,
    attempts: Mutex<HashMap<String, Attempt>>,
    sessions: Mutex<Sessions>,
}
#[derive(Default)]
struct Sessions {
    live: HashMap<String, Session>,
    notices: HashMap<String, (String, u64)>,
}
#[derive(Clone)]
struct Session {
    token: String,
    sid: String,
    until: u64,
}
impl Sessions {
    fn prune(&mut self, time: u64) {
        self.live.retain(|_, s| s.until > time);
        self.notices.retain(|_, (_, until)| *until > time);
    }
    fn revoke(&mut self, jti: String, sid: String, time: u64) -> Result<()> {
        self.prune(time);
        if let Some((old, _)) = self.notices.get(&jti) {
            ensure!(*old == sid);
        } else {
            ensure!(self.notices.len() < 8192);
        }
        self.live.retain(|_, s| s.sid != sid);
        self.notices.insert(jti, (sid, time + 28800));
        Ok(())
    }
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
        secret: Option<String>,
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
        if let Some(value) = &secret {
            ensure!(
                callback.starts_with("https://")
                    && value.len() == 43
                    && B64.decode(value).is_ok_and(|bytes| bytes.len() == 32)
                    && client_id
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')),
                "Invalid web client ID or secret file"
            );
        }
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
            secret,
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
        if self.secret.is_some() {
            ensure!(
                meta["backchannel_logout_supported"] == true
                    && meta["backchannel_logout_session_supported"] == true
                    && meta["revocation_endpoint"] == format!("{}/oidc/revoke", self.issuer)
                    && meta["token_endpoint_auth_methods_supported"]
                        .as_array()
                        .is_some_and(|v| v.iter().any(|a| a == "client_secret_basic"))
            );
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

    async fn signed(&self, jwt: &str, typ: &str) -> Result<Value> {
        ensure!(jwt.len() <= 16384);
        let h = decode_header(jwt)?;
        ensure!(h.alg == Algorithm::EdDSA && h.typ.as_deref() == Some(typ));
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
        let iat = c["iat"].as_u64().context("iat")?;
        let exp = c["exp"].as_u64().context("exp")?;
        let time = now()?;
        ensure!(
            c["iss"] == self.issuer
                && c["aud"] == self.client_id
                && iat <= time
                && time < exp
                && exp - iat <= 300
                && c["sid"]
                    .as_str()
                    .is_some_and(|s| !s.is_empty() && s.len() <= 256)
                && c.get("azp").is_none_or(|a| a == &self.client_id)
                && c.get("nbf")
                    .is_none_or(|n| n.as_u64().is_some_and(|t| t <= time))
        );
        Ok(c)
    }

    async fn verify(&self, jwt: &str, nonce: &str) -> Result<(u64, String)> {
        let c = self.signed(jwt, "JWT").await?;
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
        Ok((exp, c["sid"].as_str().context("sid")?.to_owned()))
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
        let mut form = vec![
            ("grant_type", "authorization_code"),
            ("code", &cb.code),
            ("redirect_uri", &self.callback),
            ("code_verifier", &a.verifier),
        ];
        let mut request = self.http.post(format!("{}/oidc/token", self.issuer));
        if let Some(secret) = &self.secret {
            request = request.basic_auth(&self.client_id, Some(secret));
        } else {
            form.push(("client_id", &self.client_id));
        }
        let reply = get(request.form(&form)).await?;
        ensure!(reply["token_type"] == "Bearer" && reply["scope"] == "openid");
        let (exp, sid) = self
            .verify(reply["id_token"].as_str().context("id token")?, &a.nonce)
            .await?;
        let access = reply["access_token"].as_str().context("access")?;
        ensure!(self.check(access).await);
        let session = random();
        let time = now()?;
        let mut sessions = self.sessions.lock().await;
        sessions.prune(time);
        ensure!(time < exp && !sessions.notices.values().any(|(s, _)| *s == sid));
        if sessions.live.len() >= 128 {
            bail!("session capacity")
        }
        sessions.live.insert(
            session.clone(),
            Session {
                token: access.to_owned(),
                sid,
                until: exp,
            },
        );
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
        let record = self.sessions.lock().await.live.get(session).cloned();
        if let Some(record) = record {
            if self.check(&record.token).await && now().is_ok_and(|t| t < record.until) {
                return self.sessions.lock().await.live.contains_key(session);
            }
            self.sessions.lock().await.live.remove(session);
        }
        false
    }

    pub async fn logout(&self, session: &str) {
        let old = self.sessions.lock().await.live.remove(session);
        if let (Some(s), Some(secret)) = (old, &self.secret) {
            let _ = self
                .http
                .post(format!("{}/oidc/revoke", self.issuer))
                .basic_auth(&self.client_id, Some(secret))
                .form(&[("token", &s.token)])
                .send()
                .await;
        }
    }

    async fn receive(&self, token: &str) -> Result<()> {
        let c = self.signed(token, "logout+jwt").await?;
        ensure!(
            c.get("nonce").is_none()
                && c["events"] == json!({"http://schemas.openid.net/event/backchannel-logout":{}})
        );
        let jti = c["jti"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 256)
            .context("jti")?;
        let sub = c["sub"].as_str().filter(|s| !s.is_empty()).context("sub")?;
        let sid = c["sid"].as_str().context("sid")?;
        // Only this bound reader can have a session here.
        if sub == self.reader {
            self.sessions
                .lock()
                .await
                .revoke(jti.into(), sid.into(), now()?)?;
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Notice {
    logout_token: String,
}

pub async fn backchannel(
    axum::extract::State(app): crate::Ctx,
    axum::Form(form): axum::Form<Notice>,
) -> crate::Status {
    let Some(p) = app.provider.as_ref().filter(|p| p.secret.is_some()) else {
        return crate::Status::NOT_FOUND;
    };
    match tokio::time::timeout(Duration::from_millis(2500), p.receive(&form.logout_token)).await {
        Ok(Ok(())) => crate::Status::NO_CONTENT,
        Ok(Err(_)) => crate::Status::BAD_REQUEST,
        Err(_) => crate::Status::SERVICE_UNAVAILABLE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn old_logout_is_idempotent_and_does_not_close_a_new_sid() {
        let mut state = Sessions::default();
        for sid in ["old", "new"] {
            state.live.insert(
                sid.into(),
                Session {
                    sid: sid.into(),
                    until: 500,
                    token: random(),
                },
            );
        }
        for t in [10, 11] {
            state.revoke("notice".into(), "old".into(), t).unwrap();
        }
        assert!(state.revoke("notice".into(), "new".into(), 12).is_err());
        assert!(!state.live.contains_key("old") && state.live.contains_key("new"));
    }
}
