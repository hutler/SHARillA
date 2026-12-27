//! Browser operations. The user must have a live local session before and
//! after every remote call. No database lock is held across the network.
use super::*;
mod article;

pub(super) struct Review {
    login: String,
    code: String,
    remote: String,
    until: i64,
}
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Status,
    FromPage(article::Start),
    Inspect {
        pairing_code: String,
    },
    Approve {
        confirmation: String,
    },
    Revoke,
    Open {
        link_id: String,
        revision: i64,
    },
    Review {
        handoff_id: String,
    },
    Decide {
        handoff_id: String,
        #[serde(default)]
        page_id: Option<String>,
        #[serde(default)]
        revision: Option<i64>,
        #[serde(default)]
        mode: Option<String>,
    },
}
fn ensure_member(db: &Connection, b: &Bridge, a: &Access) -> Api<()> {
    if a.role != "member" || !Tree::load(db)?.can_enter(a, &b.cfg.space_id) {
        return Err(HIDDEN.into());
    }
    Ok(())
}
pub(super) async fn preview(b: &Bridge, p: &Pair, task: &str, intent: &str) -> Api<Value> {
    let value = fetch_preview(b, p, task, intent).await?;
    if id(&value, "task_id")? != task {
        return Err(HIDDEN.into());
    }
    Ok(value)
}
async fn fetch_preview(b: &Bridge, p: &Pair, task: &str, intent: &str) -> Api<Value> {
    let value = b
        .call(
            "task.preview",
            json!({
                "binding_id":p.binding,"generation":p.generation,"task_id":task,"intent":intent
            }),
        )
        .await?;
    if !fields(
        &value,
        &[
            "project_id",
            "project_key",
            "task_id",
            "task_key",
            "title",
            "status",
            "revision",
        ],
    ) || value["project_id"] != b.cfg.project_id
        || !["project_key", "task_key", "title", "status"]
            .iter()
            .all(|k| value[k].is_string())
    {
        return Err(HIDDEN.into());
    }
    id(&value, "task_id")?;
    positive(&value, "revision")?;
    Ok(value)
}
pub async fn local(State(app): Ctx, h: HeaderMap, Json(action): Json<Action>) -> Api<Json<Value>> {
    let b = app.bridge.clone().ok_or(HIDDEN)?;
    let link = b.clone();
    let revoke = matches!(action, Action::Revoke | Action::Status);
    let (login, p) = app
        .clone()
        .authorized(&h, move |db, a| {
            if a.role != "member" {
                return Err(HIDDEN.into());
            }
            let p = pair(db, &link, &a.login).ok();
            if !revoke || p.is_none() {
                ensure_member(db, &link, &a)?
            }
            Ok((a.login, p))
        })
        .await?;
    let result = match action {
        Action::FromPage(start) => start.begin(app, &h, b, p.ok_or(HIDDEN)?).await?,
        Action::Status => {
            json!({"tracker":b.cfg.peer_id,"project_id":b.cfg.project_id,"space_id":b.cfg.space_id,
            "login":login,"remote":p.as_ref().map(|p|&p.remote),"expires_at":p.as_ref().map(|p|p.expires)})
        }
        Action::Inspect { pairing_code } => {
            if p.is_some() {
                return Err(CONFLICT.into());
            }
            Uuid::parse_str(&pairing_code).map_err(|_| BAD)?;
            let info = b
                .call("pair.inspect", json!({"pairing_code":pairing_code}))
                .await?;
            if !fields(&info, &["username"]) {
                return Err(OFF.into());
            }
            let remote = info["username"].as_str().ok_or(OFF)?.to_string();
            app.authorized(&h,move|db,a|{
                ensure_member(db,&b,&a)?;
                if a.login!=login||pair(db,&b,&login).is_ok(){return Err(CONFLICT.into())}
                let token=psina::random();
                let mut pending=b.pending.lock().map_err(|_|OFF)?;
                pending.retain(|_,r|r.until>now()&&r.login!=login);
                pending.insert(token.clone(),Review{login:login.clone(),remote:remote.clone(),code:pairing_code,until:now()+300});
                Ok(json!({"confirmation":token,"login":login,"username":remote,"tracker":b.cfg.peer_id,"space_id":b.cfg.space_id,"project_id":b.cfg.project_id}))
            }).await?
        }
        Action::Approve { confirmation } => {
            let review = {
                let mut pending = b.pending.lock().map_err(|_| OFF)?;
                let item = pending.get(&confirmation).ok_or(HIDDEN)?;
                if item.login != login || item.until <= now() {
                    return Err(HIDDEN.into());
                }
                if p.is_some() {
                    return Err(CONFLICT.into());
                }
                pending.remove(&confirmation).ok_or(HIDDEN)?
            };
            let binding = psina::random();
            let expires = now() + 29 * 86400;
            let info=b.call("pair.approve",json!({"pairing_code":review.code,"binding_id":binding,"remote_name":login,"expires_at":expires})).await?;
            if !fields(&info, &["username", "generation"]) || info["username"] != review.remote {
                return Err(OFF.into());
            }
            let generation = positive(&info, "generation")?;
            app.authorized(&h,move|db,a|{
                ensure_member(db,&b,&a)?;
                if a.login!=login||pair(db,&b,&login).is_ok(){return Err(CONFLICT.into())}
                db.execute("DELETE FROM pt_pairs WHERE scope=? AND login=?",params![b.scope,login])?;
                db.execute("INSERT INTO pt_pairs(scope,login,binding,generation,expires,remote) VALUES(?,?,?,?,?,?)",
                    params![b.scope,login,binding,generation,expires,review.remote])?;
                access::audit(db,&login,"potask.pair",&b.cfg.peer_id,&b.cfg.space_id)?;
                Ok(json!({"generation":generation,"username":review.remote,"expires_at":expires}))
            }).await?
        }
        Action::Revoke => {
            let p = p.ok_or(HIDDEN)?;
            let scope = b.scope.clone();
            let prior = p.clone();
            app.clone()
                .authorized(&h, move |db, a| {
                    if pair(db, &b, &a.login)? != prior {
                        return Err(HIDDEN.into());
                    }
                    db.execute(
                        "DELETE FROM pt_pairs WHERE scope=? AND login=?",
                        params![scope, a.login],
                    )?;
                    access::audit(
                        db,
                        &a.login,
                        "potask.revoke",
                        &b.cfg.peer_id,
                        &b.cfg.space_id,
                    )
                })
                .await?;
            let result = link_revoke(&app, &p).await;
            json!({"revoked":true,"notified":result})
        }
        Action::Open { link_id, revision } => {
            let p = p.ok_or(HIDDEN)?;
            let bridge = b.clone();
            let key = link_id.clone();
            let task = app
                .clone()
                .authorized(&h, move |db, a| {
                    let link = Link::load(db, &bridge, &key)?;
                    let view = link.view(db, &bridge, &Tree::load(db)?, &a, false)?;
                    if view["revision"] != revision {
                        return Err(HIDDEN.into());
                    }
                    Ok(link.task)
                })
                .await?;
            preview(&b, &p, &task, "read").await?;
            app.authorized(&h, move |db, a| {
                ensure_member(db, &b, &a)?;
                if pair(db, &b, &a.login)? != p {
                    return Err(HIDDEN.into());
                }
                let l = Link::load(db, &b, &link_id)?;
                let view = l.view(db, &b, &Tree::load(db)?, &a, false)?;
                if view["revision"] != revision || l.task != task {
                    return Err(HIDDEN.into());
                }
                Ok(json!({"page_id":l.page,"revision":revision}))
            })
            .await?
        }
        Action::Review { handoff_id } => {
            handoff(app, &h, b, p.ok_or(HIDDEN)?, handoff_id, None).await?
        }
        Action::Decide {
            handoff_id,
            page_id,
            revision,
            mode,
        } => {
            handoff(
                app,
                &h,
                b,
                p.ok_or(HIDDEN)?,
                handoff_id,
                Some(json!({"page_id":page_id,"revision":revision,"mode":mode})),
            )
            .await?
        }
    };
    Ok(Json(result))
}
async fn link_revoke(app: &Shared, p: &Pair) -> bool {
    let Some(b) = app.bridge.as_ref() else {
        return false;
    };
    b.call(
        "pair.revoke",
        json!({"binding_id":p.binding,"generation":p.generation}),
    )
    .await
    .is_ok_and(|v| v == json!({"ok":true}))
}

fn context(
    db: &Connection,
    b: &Bridge,
    a: &Access,
    p: &Pair,
    key: &str,
) -> Api<(Value, Option<String>)> {
    ensure_member(db, b, a)?;
    if pair(db, b, &a.login)? != *p {
        return Err(HIDDEN.into());
    }
    let (data, decision): (String, Option<String>) = db
        .optional(
            "SELECT payload,decision FROM pt_handoffs WHERE id=? AND scope=? AND (until>unixepoch() OR decision IS NOT NULL AND until+86400>unixepoch())",
            params![key, b.scope],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?
        .ok_or(HIDDEN)?;
    let payload: Value = serde_json::from_str(&data).map_err(|_| OFF)?;
    if payload["binding_id"] != p.binding || payload["generation"] != p.generation {
        return Err(HIDDEN.into());
    }
    if let Some(source) = payload.get("article") {
        article::verify(db, b, a, source, decision.is_none())?;
    }
    Ok((payload, decision))
}
async fn handoff(
    app: Shared,
    h: &HeaderMap,
    b: Arc<Bridge>,
    p: Pair,
    key: String,
    input: Option<Value>,
) -> Api<Value> {
    let (before, binding, handle) = (b.clone(), p.clone(), key.clone());
    let payload = app
        .clone()
        .authorized(h, move |db, a| {
            Ok(context(db, &before, &a, &binding, &handle)?.0)
        })
        .await?;
    let task = id(&payload, "task_id")?.to_owned();
    let preview = preview(&b, &p, &task, "manage").await?;
    if preview["revision"] != payload["task_revision"]
        || payload.get("article").is_some_and(|source| {
            source["key_hash"]
                != article::key_hash(preview["task_key"].as_str().unwrap_or_default())
        })
    {
        return Err(CONFLICT.into());
    }
    let change = Decision {
        key,
        input,
        task,
        preview,
        payload,
    };
    app.authorized(h, move |db, a| change.apply(db, &b, &p, a))
        .await
}

struct Decision {
    key: String,
    input: Option<Value>,
    task: String,
    preview: Value,
    payload: Value,
}

impl Decision {
    fn apply(self, db: &Connection, b: &Bridge, p: &Pair, a: Access) -> Api<Value> {
        let Self {
            key,
            input,
            task,
            preview,
            payload,
        } = self;
        let (data, decision) = context(db, b, &a, p, &key)?;
        if data != payload {
            return Err(CONFLICT.into());
        }
        let tree = Tree::load(db)?;
        if let Some(record) = decision {
            let record: Value = serde_json::from_str(&record).map_err(|_| OFF)?;
            let page = id(&record, "page_id")?;
            if !tree.in_space(page, &b.cfg.space_id) {
                return Err(HIDDEN.into());
            }
            tree.check(&a, page, true, true)?;
            if input.as_ref() != Some(&record["input"]) {
                return Err(CONFLICT.into());
            }
            return Ok(record["result"].clone());
        }
        if let (Some(source), Some(request)) = (data.get("article"), input.as_ref())
            && source["input"] != *request
        {
            return Err(CONFLICT.into());
        }
        let unlink = data["intent"] == "unlink";
        let target = if unlink {
            let l = Link::load(db, b, id(&data, "link_id")?)?;
            if l.task != task || data["link_revision"] != 1 {
                return Err(CONFLICT.into());
            }
            let view = l.view(db, b, &tree, &a, true)?;
            Some((l, view))
        } else {
            None
        };
        let Some(input) = input else {
            return Ok(
                json!({"intent":data["intent"],"task":preview,"link":target.map(|t|t.1),"space_id":b.cfg.space_id}),
            );
        };
        let (page, result) = if let Some((l, _)) = target {
            if input != json!({"page_id":null,"revision":null,"mode":null}) {
                return Err(BAD.into());
            }
            db.execute(
                "UPDATE pt_links SET removed=1 WHERE scope=? AND id=? AND removed=0",
                params![b.scope, l.id],
            )?;
            access::audit(db, &a.login, "potask.unlink", &l.page, &l.id)?;
            (l.page, json!({"link_id":l.id,"removed":true}))
        } else {
            let page = id(&input, "page_id")?;
            let revision = positive(&input, "revision")?;
            let pinned = match input["mode"].as_str() {
                Some("live") => 0,
                Some("pinned") => revision,
                _ => return Err(BAD.into()),
            };
            if !tree.in_space(page, &b.cfg.space_id) {
                return Err(HIDDEN.into());
            }
            tree.check(&a, page, true, true)?;
            let doc = if pinned == 0 {
                store::read(db, page)?
            } else {
                store::version(db, page, pinned)?
            }
            .ok_or(HIDDEN)?;
            if doc.revision != revision {
                return Err(CONFLICT.into());
            }
            let key = psina::random();
            let inserted = db.execute(
                "INSERT INTO pt_links(scope,id,task,page,pinned,removed) VALUES(?,?,?,?,?,0)
                 ON CONFLICT DO NOTHING",
                params![b.scope, key, task, page, pinned],
            )?;
            let key = if inserted == 0 {
                // A separate confirmation from either UI may name the same active link.
                db.optional(
                    "SELECT id FROM pt_links WHERE scope=? AND task=? AND page=? AND pinned=? AND removed=0",
                    params![b.scope,task,page,pinned], |r|r.get::<String>(0),
                )?.ok_or(CONFLICT)?
            } else {
                access::audit(db, &a.login, "potask.link", page, &key)?;
                key
            };
            (
                page.to_owned(),
                json!({"link_id":key,"link_revision":1,"revision":revision}),
            )
        };
        let saved = json!({"input":input,"page_id":page,"result":result});
        db.execute(
            "UPDATE pt_handoffs SET decision=? WHERE id=? AND scope=?",
            params![saved.to_string(), key, b.scope],
        )?;
        Ok(result)
    }
}
