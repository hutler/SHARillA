//! Resolve an exact current task key once. Subsequent requests use only
//! the canonical task ID and the same decision path as tracker handoffs.
use super::*;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Start {
    project_id: String,
    task_key: String,
    page_id: String,
    base_revision: i64,
    revision: i64,
    mode: String,
}

pub(super) fn key_hash(key: &str) -> String {
    format!("{:x}", Sha256::digest(key.as_bytes()))
}

pub(super) fn verify(
    db: &Connection,
    b: &Bridge,
    a: &Access,
    source: &Value,
    check_base: bool,
) -> Api<()> {
    let input = &source["input"];
    let page = id(input, "page_id")?;
    let tree = Tree::load(db)?;
    if !tree.in_space(page, &b.cfg.space_id) {
        return Err(HIDDEN.into());
    }
    tree.check(a, page, true, true)?;
    let base = positive(source, "base_revision")?;
    if check_base && store::read(db, page)?.ok_or(HIDDEN)?.revision != base {
        return Err(CONFLICT.into());
    }
    let revision = positive(input, "revision")?;
    match input["mode"].as_str() {
        Some("live") if revision == base => Ok(()),
        Some("pinned") if revision <= base && store::version(db, page, revision)?.is_some() => {
            Ok(())
        }
        _ => Err(BAD.into()),
    }
}

impl Start {
    pub(super) async fn begin(
        self,
        app: Shared,
        h: &HeaderMap,
        b: Arc<Bridge>,
        p: Pair,
    ) -> Api<Value> {
        if self.project_id != b.cfg.project_id || !identifier(&self.task_key) {
            return Err(HIDDEN.into());
        }
        let retry = h
            .get("idempotency-key")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| Uuid::parse_str(s).ok())
            .ok_or(BAD)?;
        let retry = format!("article-{retry}");
        let source = json!({
            "key_hash":key_hash(&self.task_key),"base_revision":self.base_revision,
            "input":{"page_id":self.page_id,"revision":self.revision,"mode":self.mode}
        });
        let (before, binding, article) = (b.clone(), p.clone(), source.clone());
        app.clone()
            .authorized(h, move |db, a| {
                ensure_member(db, &before, &a)?;
                if pair(db, &before, &a.login)? != binding {
                    return Err(HIDDEN.into());
                }
                verify(db, &before, &a, &article, true)
            })
            .await?;
        let task = fetch_preview(&b, &p, &self.task_key, "manage").await?;
        // resolve_in may also accept a historical import alias or an opaque ID.
        if task["task_key"] != self.task_key {
            return Err(HIDDEN.into());
        }
        app.authorized(h, move |db, a| {
            ensure_member(db, &b, &a)?;
            if pair(db, &b, &a.login)? != p {
                return Err(HIDDEN.into());
            }
            verify(db, &b, &a, &source, true)?;
            let payload = json!({
                "intent":"link","binding_id":p.binding,"generation":p.generation,
                "task_id":task["task_id"],"task_revision":task["revision"],"article":source
            });
            let handle = reserve(db, &b, &retry, &payload)?;
            let (_, decision) = context(db, &b, &a, &p, &handle)?;
            if decision.is_some() {
                return Err(CONFLICT.into());
            }
            Ok(json!({"handoff_id":handle,"task":task}))
        })
        .await
    }
}
