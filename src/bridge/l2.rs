//! Opt-in L2. Each independent bearer can read one base revision and seal
//! one proposal. Only an independently paired human can take a decision.
use super::*;
use axum::extract::Path;
use std::sync::atomic::Ordering;

pub const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS pt_stop(id TEXT PRIMARY KEY);
CREATE TABLE IF NOT EXISTS pt_l2(
 id TEXT PRIMARY KEY,scope TEXT NOT NULL,token TEXT NOT NULL UNIQUE,
 link TEXT NOT NULL,job TEXT NOT NULL,expires BIGINT NOT NULL,
 revoked BIGINT NOT NULL,prepared BIGINT NOT NULL,payload TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS pt_l2_link ON pt_l2(scope,link,prepared);
CREATE INDEX IF NOT EXISTS pt_l2_job ON pt_l2(scope,job);";

pub(super) fn enabled(db: &Connection, b: &Bridge) -> Api<bool> {
    Ok(b.cfg.l2
        && !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM pt_stop WHERE id='all')",
            &[],
            |r| r.get::<bool>(0),
        )?)
}
fn hash(data: &str) -> String {
    format!("{:x}", Sha256::digest(data.as_bytes()))
}
fn retry(h: &HeaderMap) -> Api<String> {
    let s = h
        .get("idempotency-key")
        .and_then(|v| v.to_str().ok())
        .ok_or(BAD)?;
    Ok(Uuid::parse_str(s).map_err(|_| BAD)?.to_string())
}

#[derive(Clone, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Basis {
    project_id: String,
    task_id: String,
    task_revision: i64,
    assignment_id: String,
    agent_id: String,
    page_id: String,
    base_revision: i64,
    link_id: String,
    link_revision: i64,
}
#[derive(Clone, Deserialize, Serialize)]
struct Challenge {
    id: String,
    key: String,
    generation: i64,
    until: i64,
}
#[derive(Clone, Deserialize, Serialize)]
struct Proposal {
    key: String,
    fingerprint: String,
    patch: String,
    digest: String,
    attempt_ref: String,
}
#[derive(Clone, Deserialize, Serialize)]
struct Decision {
    key: String,
    reviewer: String,
    binding: String,
    accept: bool,
    revision: i64,
}
#[derive(Clone, Deserialize, Serialize)]
struct Grant {
    id: String,
    local_agent_id: String,
    binding_generation: i64,
    login: String,
    binding: String,
    basis: Basis,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    smelter: Option<smelter::Evidence>,
    challenge: Option<Challenge>,
    proposal: Option<Proposal>,
    decision: Option<Decision>,
}
impl Grant {
    fn fetch(db: &Connection, b: &Bridge, key: &str, by_token: bool) -> Api<Self> {
        if !enabled(db, b)? {
            return Err(HIDDEN.into());
        }
        let field = if by_token { "token" } else { "id" };
        let row: String = db.optional(
            &format!("SELECT payload FROM pt_l2 WHERE scope=? AND {field}=? AND revoked=0 AND expires>unixepoch()"),
            params![b.scope,key],|r|r.get(0),
        )?.ok_or(HIDDEN)?;
        serde_json::from_str(&row).map_err(|_| OFF.into())
    }
    fn save(&self, db: &Connection) -> Api<()> {
        db.execute(
            "UPDATE pt_l2 SET payload=? WHERE id=?",
            params![serde_json::to_string(self).map_err(|_| OFF)?, self.id],
        )?;
        Ok(())
    }
    fn owner(&self, db: &Connection, b: &Bridge, check_base: bool) -> Api<Pair> {
        let s = &self.basis;
        let p = pair(db, b, &self.login)?;
        let a = access::member(db, &self.login)?;
        let l = Link::load(db, b, &s.link_id)?;
        if p.binding != self.binding
            || p.generation != self.binding_generation
            || l.task != s.task_id
            || l.page != s.page_id
            || s.project_id != b.cfg.project_id
            || s.link_revision != 1
        {
            return Err(HIDDEN.into());
        }
        let item = l.view(db, b, &Tree::load(db)?, &a, true)?;
        if check_base
            && (item["revision"] != s.base_revision
                || store::read(db, &s.page_id)?.ok_or(HIDDEN)?.revision != s.base_revision)
        {
            return Err(CONFLICT.into());
        }
        Ok(p)
    }
    fn reviewer(&self, db: &Connection, b: &Bridge, a: &Access) -> Api<Pair> {
        if a.role != "member" || a.login == self.login {
            return Err(HIDDEN.into());
        }
        self.owner(db, b, self.decision.is_none())?;
        Tree::load(db)?.check(a, &self.basis.page_id, true, true)?;
        let saved = self.proposal.as_ref().ok_or(HIDDEN)?;
        if hash(&saved.patch) != saved.digest {
            return Err(CONFLICT.into());
        }
        pair(db, b, &a.login)
    }
    async fn evidence(&self, b: &Bridge, reviewer: Option<&str>) -> Api<Option<Value>> {
        let Some(source) = &self.smelter else {
            return Ok(None);
        };
        let reader = b.cfg.smelter.as_ref().ok_or(HIDDEN)?;
        let s = &self.basis;
        let request = json!({
            "project_id":s.project_id,"task_id":s.task_id,"task_revision":s.task_revision,
            "assignment_id":s.assignment_id,"agent_id":s.agent_id,
            "owner":self.login,"reviewer":reviewer,"smelter":source
        });
        reader.check(source, request).await.map(Some)
    }
    fn challenge(&self) -> Api<&Challenge> {
        self.challenge.as_ref().ok_or(HIDDEN.into())
    }
    fn validate_scope(&self, data: &Value, prepare: bool) -> Api<i64> {
        let mut v = data.clone();
        let fields = v.as_object_mut().ok_or(BAD)?;
        fields.remove("generation");
        if prepare {
            if fields.remove("smelter") != self.smelter.as_ref().map(|s| json!(s.reference)) {
                return Err(HIDDEN.into());
            }
            for k in ["patch", "attestation", "challenge_id"] {
                fields.remove(k);
            }
        }
        if v != json!(&self.basis) {
            return Err(HIDDEN.into());
        }
        positive(data, "generation")
    }
    async fn attempt(&self, b: &Bridge, p: &Pair, proof: Option<String>) -> Api<String> {
        let s = &self.basis;
        let ch = self.challenge()?;
        let mut req = json!({"binding_id":p.binding,"binding_generation":p.generation,
            "task_id":s.task_id,"task_revision":s.task_revision,"assignment_id":s.assignment_id,
            "agent_id":s.agent_id,"generation":ch.generation});
        let status = if let Some(token) = proof {
            req["mode"] = json!("prepare");
            req["challenge_id"] = json!(ch.id);
            req["attestation"] = json!(token);
            "running"
        } else {
            req["mode"] = json!("review");
            req["attempt_ref"] = json!(self.proposal.as_ref().ok_or(HIDDEN)?.attempt_ref);
            "submitted"
        };
        let res = b.call("knowledge.assignment_check", req.clone()).await?;
        if !fields(
            &res,
            &[
                "project_id",
                "task_id",
                "task_revision",
                "assignment_id",
                "generation",
                "agent_id",
                "status",
                "attempt_ref",
            ],
        ) || res["project_id"] != s.project_id
            || res["status"] != status
            || [
                "task_id",
                "task_revision",
                "assignment_id",
                "generation",
                "agent_id",
            ]
            .iter()
            .any(|k| res[*k] != req[*k])
            || status == "submitted" && res["attempt_ref"] != req["attempt_ref"]
        {
            return Err(HIDDEN.into());
        }
        Ok(id(&res, "attempt_ref")?.into())
    }
}

async fn inspect(app: &Shared, b: &Arc<Bridge>, token: &str) -> Api<(Grant, Pair)> {
    let (b, key) = (b.clone(), token.to_string());
    app.clone()
        .db(move |db| {
            let tx = db.transaction()?;
            let grant = Grant::fetch(&tx, &b, &key, true)?;
            let p = grant.owner(&tx, &b, true)?;
            Ok((grant, p))
        })
        .await
}
fn replay(grant: &Grant, key: &str, fingerprint: &str) -> Api<Option<Json<Value>>> {
    if let Some(old) = &grant.proposal {
        if old.key != key || old.fingerprint != fingerprint {
            return Err(CONFLICT.into());
        }
        return Ok(Some(Json(json!({"draft_id":grant.id}))));
    }
    Ok(None)
}
pub async fn agent(
    State(app): Ctx,
    h: HeaderMap,
    Path(op): Path<String>,
    Json(data): Json<Value>,
) -> Api<Json<Value>> {
    let b = app.bridge.clone().ok_or(HIDDEN)?;
    let raw = crate::bearer(&h)?;
    if !raw.starts_with("l2.") {
        return Err(HIDDEN.into());
    }
    let token = hash(raw);
    let (grant, p) = inspect(&app, &b, &token).await?;
    if op == "smelter" {
        let s = &grant.basis;
        let evidence = grant.smelter.as_ref().ok_or(HIDDEN)?;
        if data != json!(evidence.reference) {
            return Err(HIDDEN.into());
        }
        let task = local::preview(&b, &p, &s.task_id, "manage").await?;
        if task["revision"] != s.task_revision {
            return Err(CONFLICT.into());
        }
        let result = grant.evidence(&b, None).await?.ok_or(HIDDEN)?;
        inspect(&app, &b, &token).await?;
        return Ok(Json(result));
    }
    if op == "read" || op == "challenge" {
        let s = &grant.basis;
        let check = if op == "read" {
            if data != json!({"page_id":s.page_id,"revision":s.base_revision}) {
                return Err(HIDDEN.into());
            }
            None
        } else {
            Some((retry(&h)?, grant.validate_scope(&data, false)?))
        };
        let task = local::preview(&b, &p, &s.task_id, "manage").await?;
        if task["revision"] != s.task_revision {
            return Err(CONFLICT.into());
        }
        return app
            .db(move |db| {
                let tx = db.transaction()?;
                let mut active = Grant::fetch(&tx, &b, &token, true)?;
                active.owner(&tx, &b, true)?;
                if let Some((key, generation)) = check {
                    if let Some(ch) = active.challenge {
                        if ch.key != key || ch.generation != generation || ch.until <= now() {
                            return Err(CONFLICT.into());
                        }
                        return Ok(Json(json!({"challenge_id":ch.id})));
                    }
                    let ch = psina::random();
                    active.challenge = Some(Challenge {
                        id: ch.clone(),
                        key,
                        generation,
                        until: now() + 120,
                    });
                    active.save(&tx)?;
                    tx.commit()?;
                    Ok(Json(json!({"challenge_id":ch})))
                } else {
                    let page = store::read(&tx, &active.basis.page_id)?.ok_or(HIDDEN)?;
                    Ok(Json(
                        json!({"id":page.id,"revision":page.revision,"body":page.body}),
                    ))
                }
            })
            .await;
    }
    if op != "prepare" {
        return Err(HIDDEN.into());
    }
    let key = retry(&h)?;
    let ch = grant.challenge()?;
    if grant.validate_scope(&data, true)? != ch.generation || id(&data, "challenge_id")? != ch.id {
        return Err(HIDDEN.into());
    }
    let patch = data["patch"]
        .as_str()
        .filter(|v| !v.trim().is_empty() && !v.contains('\0'))
        .ok_or(BAD)?
        .to_string();
    let digest = hash(&patch);
    let fingerprint = hash(&data.to_string());
    let proof = id(&data, "attestation")?.to_owned();
    if let Some(reply) = replay(&grant, &key, &fingerprint)? {
        if grant.smelter.is_some() {
            grant.evidence(&b, None).await?;
            inspect(&app, &b, &token).await?;
        }
        return Ok(reply);
    }
    if ch.until <= now() {
        return Err(HIDDEN.into());
    }
    grant.evidence(&b, None).await?;
    // Check the lease after the potentially slow package verification.
    let attempt_ref = grant.attempt(&b, &p, Some(proof)).await?;
    app.db(move |db| {
        let tx = db.transaction()?;
        let mut active = Grant::fetch(&tx, &b, &token, true)?;
        active.owner(&tx, &b, true)?;
        if let Some(reply) = replay(&active, &key, &fingerprint)? {
            return Ok(reply);
        }
        let current = active.challenge()?;
        if current.until <= now() || current.id != grant.challenge()?.id {
            return Err(HIDDEN.into());
        }
        let others: Vec<String> = tx.collect(
            "SELECT payload FROM pt_l2 WHERE scope=? AND job=? AND prepared>0",
            params![b.scope, active.basis.assignment_id],
            |r| r.get(0),
        )?;
        for body in others {
            let other: Grant = serde_json::from_str(&body).map_err(|_| OFF)?;
            if other.challenge()?.generation == current.generation {
                return Err(CONFLICT.into());
            }
        }
        active.proposal = Some(Proposal {
            key,
            patch,
            fingerprint,
            digest,
            attempt_ref,
        });
        active.save(&tx)?;
        tx.execute(
            "UPDATE pt_l2 SET prepared=unixepoch() WHERE id=?",
            params![active.id],
        )?;
        access::audit(
            &tx,
            &active.local_agent_id,
            "l2.prepare",
            &active.basis.page_id,
            &active.id,
        )?;
        tx.commit()?;
        Ok(Json(json!({"draft_id":active.id})))
    })
    .await
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Human {
    Switch {
        enabled: bool,
    },
    Grant {
        basis: Basis,
        ttl: i64,
        smelter: Option<Box<smelter::Evidence>>,
    },
    Revoke {
        grant_id: String,
    },
    Review {
        link_id: String,
        revision: i64,
        assignment_id: String,
    },
    Decide {
        draft_id: String,
        digest: String,
        accept: bool,
    },
}

pub async fn human(State(app): Ctx, h: HeaderMap, Json(action): Json<Human>) -> Api<Json<Value>> {
    let b = app.bridge.clone().ok_or(HIDDEN)?;
    if !b.cfg.l2 {
        return Err(HIDDEN.into());
    }
    match action {
        Human::Switch { enabled } => {
            app.authorized(&h, move |db, a| {
                if a.role != "owner" {
                    return Err(HIDDEN.into());
                }
                if enabled {
                    db.execute("DELETE FROM pt_stop", &[])?;
                } else {
                    db.execute(
                        "INSERT INTO pt_stop(id) VALUES('all') ON CONFLICT DO NOTHING",
                        &[],
                    )?;
                    db.execute("UPDATE pt_l2 SET revoked=1 WHERE revoked=0", &[])?;
                    // Serialized with both grant checks by the application's DB lock.
                    b.l2_stops.fetch_add(1, Ordering::SeqCst);
                }
                access::audit(
                    db,
                    &a.login,
                    "l2.switch",
                    "all",
                    if enabled { "on" } else { "off" },
                )?;
                Ok(Json(json!({"enabled":enabled})))
            })
            .await
        }
        Human::Revoke { grant_id } => {
            app.authorized(&h, move |db, a| {
                let g = Grant::fetch(db, &b, &grant_id, false)?;
                if a.role != "owner" && a.login != g.login {
                    return Err(HIDDEN.into());
                }
                db.execute("UPDATE pt_l2 SET revoked=1 WHERE id=?", params![g.id])?;
                access::audit(db, &a.login, "l2.revoke", &g.basis.page_id, &g.id)?;
                Ok(Json(json!({"revoked":true})))
            })
            .await
        }
        Human::Grant {
            basis,
            ttl,
            smelter,
        } => {
            if !(1..=86400).contains(&ttl)
                || !identifier(&basis.agent_id)
                || !identifier(&basis.assignment_id)
                || !identifier(&basis.link_id)
                || basis.task_revision <= 0
            {
                return Err(BAD.into());
            }
            let prior = b.clone();
            let (g, p, stops) = app
                .clone()
                .authorized(&h, move |db, a| {
                    if !enabled(db, &prior)? || a.role != "member" {
                        return Err(HIDDEN.into());
                    }
                    let p = pair(db, &prior, &a.login)?;
                    let g = Grant {
                        id: psina::random(),
                        local_agent_id: Uuid::new_v4().to_string(),
                        binding_generation: p.generation,
                        login: a.login,
                        binding: p.binding.clone(),
                        basis,
                        smelter: smelter.map(|s| *s),
                        challenge: None,
                        proposal: None,
                        decision: None,
                    };
                    g.owner(db, &prior, true)?;
                    Ok((g, p, prior.l2_stops.load(Ordering::SeqCst)))
                })
                .await?;
            let task = local::preview(&b, &p, &g.basis.task_id, "manage").await?;
            if task["revision"] != g.basis.task_revision {
                return Err(CONFLICT.into());
            }
            g.evidence(&b, None).await?;
            app.authorized(&h, move |db, a| {
                if stops != b.l2_stops.load(Ordering::SeqCst)
                    || !enabled(db, &b)?
                    || a.login != g.login
                    || p != g.owner(db, &b, true)?
                {
                    return Err(HIDDEN.into());
                }
                let token = format!("l2.{}", psina::random());
                let expires = (now() + ttl).min(p.expires);
                let payload = serde_json::to_string(&g).map_err(|_| OFF)?;
                db.execute(
                    "INSERT INTO pt_l2(id,scope,token,link,job,expires,revoked,prepared,payload)
                     VALUES(?,?,?,?,?,?,0,0,?)",
                    params![
                        g.id,
                        b.scope,
                        hash(&token),
                        g.basis.link_id,
                        g.basis.assignment_id,
                        expires,
                        payload
                    ],
                )?;
                access::audit(db, &a.login, "l2.grant", &g.basis.page_id, &g.id)?;
                Ok(Json(json!({
                    "grant_id":g.id, "local_agent_id":g.local_agent_id,
                    "token":token, "expires_at":expires
                })))
            })
            .await
        }
        Human::Review {
            link_id,
            revision,
            assignment_id,
        } => {
            let prior = b.clone();
            let (g, p, reviewer) = app
                .clone()
                .authorized(&h, move |db, a| {
                    let g =
                        candidate(db, &prior, &a, &link_id, Some(&assignment_id))?.ok_or(HIDDEN)?;
                    if g.basis.base_revision != revision {
                        return Err(CONFLICT.into());
                    }
                    let p = g.reviewer(db, &prior, &a)?;
                    Ok((g, p, a.login))
                })
                .await?;
            g.evidence(&b, Some(&reviewer)).await?;
            g.attempt(&b, &p, None).await?;
            app.authorized(&h, move |db, a| {
                let g = Grant::fetch(db,&b,&g.id,false)?;
                if g.decision.is_some() || g.reviewer(db,&b,&a)? != p {
                    return Err(HIDDEN.into());
                }
                let page = store::read(db,&g.basis.page_id)?.ok_or(HIDDEN)?;
                let saved = g.proposal.ok_or(HIDDEN)?;
                let mut reply=json!({
                    "draft_id":g.id, "local_agent_id":g.local_agent_id, "basis":g.basis,
                    "before":page.body, "after":saved.patch, "digest":saved.digest, "title":page.title
                });
                if let Some(source)=g.smelter{reply["smelter"]=json!(source.reference)}
                Ok(Json(reply))
            }).await
        }
        Human::Decide {
            draft_id,
            digest,
            accept,
        } => {
            let key = retry(&h)?;
            let prior = b.clone();
            let (g, p, reviewer) = app
                .clone()
                .authorized(&h, move |db, a| {
                    let g = Grant::fetch(db, &prior, &draft_id, false)?;
                    let p = g.reviewer(db, &prior, &a)?;
                    if g.proposal.as_ref().ok_or(HIDDEN)?.digest != digest {
                        return Err(CONFLICT.into());
                    }
                    Ok((g, p, a.login))
                })
                .await?;
            g.evidence(&b, Some(&reviewer)).await?;
            g.attempt(&b, &p, None).await?;
            app.authorized(&h, move |db, a| {
                let mut g = Grant::fetch(db, &b, &g.id, false)?;
                if g.reviewer(db, &b, &a)? != p {
                    return Err(HIDDEN.into());
                }
                if let Some(done) = g.decision {
                    if done.key != key
                        || done.reviewer != a.login
                        || done.accept != accept
                        || done.binding != p.binding
                    {
                        return Err(CONFLICT.into());
                    }
                    return Ok(Json(json!({"accepted":accept,"revision":done.revision})));
                }
                let s = &g.basis;
                let rev = if accept {
                    let page = store::read(db, &s.page_id)?.ok_or(HIDDEN)?;
                    let edit = store::Edit {
                        base_revision: s.base_revision,
                        title: page.title,
                        body: g.proposal.as_ref().ok_or(HIDDEN)?.patch.clone(),
                        parent_id: None,
                        space_id: None,
                        stamp: None,
                    };
                    crate::publish_edit(db, &a, Some(s.page_id.clone()), edit)?
                        .0
                        .page
                        .revision
                } else {
                    s.base_revision
                };
                access::audit(
                    db,
                    &a.login,
                    if accept { "l2.accept" } else { "l2.reject" },
                    &s.page_id,
                    &g.id,
                )?;
                g.decision = Some(Decision {
                    key,
                    reviewer: a.login,
                    binding: p.binding,
                    accept,
                    revision: rev,
                });
                g.save(db)?;
                Ok(Json(json!({"accepted":accept,"revision":rev})))
            })
            .await
        }
    }
}

fn candidate(
    db: &Connection,
    b: &Bridge,
    a: &Access,
    link: &str,
    job: Option<&str>,
) -> Api<Option<Grant>> {
    if !enabled(db, b)? {
        return Ok(None);
    }
    let ids: Vec<String> = db.collect(
        "SELECT id FROM pt_l2 WHERE scope=? AND link=? AND prepared>0 AND revoked=0
         AND expires>unixepoch() ORDER BY prepared DESC,id DESC",
        params![b.scope, link],
        |r| r.get(0),
    )?;
    for key in ids {
        let g = Grant::fetch(db, b, &key, false)?;
        if g.decision.is_none()
            && job.is_none_or(|v| v == g.basis.assignment_id)
            && g.reviewer(db, b, a).is_ok()
        {
            return Ok(Some(g));
        }
    }
    Ok(None)
}

// The tracker checks submitted status on the inbound path. Only local
// checks run here: no recursive RPC. Review and decision recheck both sides.
pub(super) fn visible(
    db: &Connection,
    b: &Bridge,
    a: &Access,
    link: &str,
    job: Option<&str>,
) -> Api<Option<Value>> {
    let Some(g) = candidate(db, b, a, link, job)? else {
        return Ok(None);
    };
    let s = &g.basis;
    Ok(Some(
        json!({"status":"review","assignment_id":s.assignment_id,"generation":g.challenge()?.generation,
      "agent_id":s.agent_id,"attempt_ref":g.proposal.as_ref().ok_or(HIDDEN)?.attempt_ref,
      "task_revision":s.task_revision,"base_revision":s.base_revision,"link_id":s.link_id,"link_revision":s.link_revision}),
    ))
}
