//! The tree and all permissions used by a request share its SQLite transaction.
use crate::db::Connection;
use crate::{
    Api, Ctx, Failure, Status,
    access::{self, Access},
    psina, store,
};
use axum::{Json, extract::State, http::HeaderMap};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

const BAD: Failure = Failure(Status::BAD_REQUEST);
const DENIED: Failure = Failure(Status::FORBIDDEN);
const MISSING: Failure = Failure(Status::NOT_FOUND);
const CONFLICT: Failure = Failure(Status::CONFLICT);
const INTERNAL: Failure = Failure(Status::INTERNAL_SERVER_ERROR);
const MAX_DEPTH: usize = 64;

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    // None includes future groups. An empty set grants no local group access.
    #[serde(deserialize_with = "Option::deserialize")]
    groups: Option<BTreeSet<String>>,
    psina: bool,
}

impl Policy {
    fn restrict(&mut self, rule: &Self) {
        self.psina &= rule.psina;
        if let Some(allowed) = &rule.groups {
            if let Some(groups) = &mut self.groups {
                groups.retain(|g| allowed.contains(g))
            } else {
                self.groups = Some(allowed.clone())
            }
        }
    }
    fn validate(&self, tree: &Tree) -> Api<String> {
        if let Some(groups) = &self.groups
            && groups.iter().any(|g| !tree.teams.contains_key(g))
        {
            return Err(BAD);
        }
        serde_json::to_string(self).map_err(|_| INTERNAL)
    }
}

#[derive(Clone, Serialize)]
struct Space {
    id: String,
    title: String,
    manager: Option<String>,
    policy: Policy,
    stamp: String,
    archived: bool,
}

#[derive(Clone, Serialize)]
struct Node {
    space: String,
    parent: Option<String>,
    policy: Option<Policy>,
    archived: bool,
}

#[derive(Clone)]
pub struct Tree {
    spaces: BTreeMap<String, Space>,
    nodes: BTreeMap<String, Node>,
    teams: BTreeMap<String, String>,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Level {
    Hidden,
    Read,
    Write,
    Manage,
}

impl Space {
    fn manages(&self, a: &Access) -> bool {
        a.role == "owner" || (a.role == "member" && self.manager.as_deref() == Some(&a.login))
    }
    fn level(&self, a: &Access, policy: &Policy) -> Level {
        if self.archived {
            return Level::Hidden;
        }
        if self.manages(a) {
            return Level::Manage;
        }
        if a.role == "psina" && policy.psina {
            return Level::Read;
        }
        let mut level = Level::Hidden;
        for (team, write) in &a.teams {
            if policy
                .groups
                .as_ref()
                .is_none_or(|groups| groups.contains(team))
            {
                if *write {
                    return Level::Write;
                }
                level = Level::Read;
            }
        }
        level
    }
}

struct Scope<'a> {
    space: &'a Space,
    policy: Policy,
    depth: usize,
    archived: bool,
}

impl Tree {
    pub fn load(db: &Connection) -> Api<Self> {
        let mut spaces = BTreeMap::new();
        for r in db.query(
            "SELECT id,title,manager,policy,stamp,archived FROM spaces ORDER BY id",
            &[],
        )? {
            let id: String = r.get(0)?;
            spaces.insert(
                id.clone(),
                Space {
                    id,
                    title: r.get(1)?,
                    manager: r.get(2)?,
                    policy: serde_json::from_str(&r.get::<String>(3)?).map_err(|_| INTERNAL)?,
                    stamp: r.get(4)?,
                    archived: r.get(5)?,
                },
            );
        }
        let mut nodes = BTreeMap::new();
        for r in db.query("SELECT id,space,parent,policy,archived FROM locations", &[])? {
            nodes.insert(
                r.get(0)?,
                Node {
                    space: r.get(1)?,
                    parent: r.get(2)?,
                    policy: r
                        .get::<Option<String>>(3)?
                        .map(|s| serde_json::from_str(&s))
                        .transpose()
                        .map_err(|_| INTERNAL)?,
                    archived: r.get(4)?,
                },
            );
        }
        let teams: BTreeMap<String, String> =
            db.collect("SELECT name,permission FROM teams", &[], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?;
        Ok(Self {
            spaces,
            nodes,
            teams,
        })
    }

    fn scope(&self, space: &str, start: Option<&str>) -> Api<Scope<'_>> {
        let mut id = start;
        let s = self.spaces.get(space).ok_or(MISSING)?;
        let mut scope = Scope {
            space: s,
            depth: 0,
            policy: s.policy.clone(),
            archived: s.archived,
        };
        while let Some(key) = id {
            let n = self.nodes.get(key).ok_or(MISSING)?;
            if n.space != space {
                return Err(MISSING);
            }
            if scope.depth >= MAX_DEPTH {
                return Err(BAD);
            }
            scope.depth += 1;
            scope.archived |= n.archived;
            if let Some(rule) = &n.policy {
                scope.policy.restrict(rule)
            }
            id = n.parent.as_deref();
        }
        Ok(scope)
    }

    fn page_scope(&self, id: &str) -> Api<Scope<'_>> {
        self.scope(&self.nodes.get(id).ok_or(MISSING)?.space, Some(id))
    }
    pub fn in_space(&self, id: &str, space: &str) -> bool {
        self.nodes.get(id).is_some_and(|node| node.space == space)
    }
    pub fn can_enter(&self, a: &Access, space: &str) -> bool {
        self.spaces
            .get(space)
            .is_some_and(|s| s.level(a, &s.policy) >= Level::Read)
    }
    pub fn active(&self, id: &str) -> bool {
        self.page_scope(id).is_ok_and(|s| !s.archived)
    }
    fn level(&self, a: &Access, id: &str) -> Api<Level> {
        let s = self.page_scope(id)?;
        if s.archived {
            return Ok(Level::Hidden);
        }
        if a.role == "operator" && a.limited.contains(id) {
            return Ok(Level::Read);
        }
        Ok(s.space.level(a, &s.policy))
    }
    pub fn check(&self, a: &Access, id: &str, write: bool, history: bool) -> Api<()> {
        let lvl = self.level(a, id)?;
        if lvl == Level::Hidden || (history && !a.history()) {
            return Err(MISSING);
        }
        if write && lvl < Level::Write {
            return Err(DENIED);
        }
        Ok(())
    }
    pub fn editable_target(
        &self,
        a: &Access,
        page: Option<&str>,
        space: &str,
        parent: Option<&str>,
    ) -> Api<()> {
        if let Some(id) = page {
            self.check(a, id, true, false)?;
            if self.page_scope(id)?.space.id != space {
                return Err(MISSING);
            }
            return Ok(());
        }
        let s = self.scope(space, parent)?;
        let level = s.space.level(a, &s.policy);
        if s.archived || level == Level::Hidden {
            return Err(MISSING);
        }
        if level < Level::Write {
            return Err(DENIED);
        }
        if s.depth >= MAX_DEPTH {
            return Err(BAD);
        }
        Ok(())
    }
    pub fn attach(
        &self,
        db: &Connection,
        a: &Access,
        id: &str,
        space: &str,
        parent: Option<&str>,
    ) -> Api<()> {
        self.editable_target(a, None, space, parent)?;
        db.execute(
            "INSERT INTO locations(id,space,parent) VALUES(?,?,?)",
            params![id, space, parent],
        )?;
        Ok(())
    }
    pub fn check_stamp(&self, id: Option<&str>, space: &str, stamp: Option<&str>) -> Api<()> {
        if let Some(expected) = stamp {
            let target = match id {
                Some(key) => self.page_scope(key)?.space,
                None => self.spaces.get(space).ok_or(MISSING)?,
            };
            if expected != target.stamp {
                return Err(CONFLICT);
            }
        }
        Ok(())
    }

    pub fn listing(&self, db: &Connection, a: &Access, needle: &str) -> Api<Value> {
        let mut spaces = vec![];
        let mut archived = vec![];
        let mut manage = false;
        let mut write = false;
        for s in self.spaces.values() {
            if s.archived {
                if s.manages(a) {
                    archived.push(json!({"space_id":s.id,"title":s.title,"stamp":s.stamp}))
                }
                continue;
            }
            let level = s.level(a, &s.policy);
            if level == Level::Hidden {
                continue;
            }
            let mut item = json!({"id":s.id,"title":s.title,"manage":level==Level::Manage,
                "write":level>=Level::Write,"stamp":s.stamp});
            if level == Level::Manage {
                manage = true;
                item["policy"] = json!(s.policy);
                item["manager"] = json!(s.manager);
            }
            write |= level >= Level::Write;
            spaces.push(item)
        }
        let mut pages = vec![];
        for p in store::list(db)? {
            let n = self.nodes.get(&p.id).ok_or(INTERNAL)?;
            let s = self.page_scope(&p.id)?;
            if n.archived
                && s.space.manages(a)
                && !self.scope(&n.space, n.parent.as_deref())?.archived
            {
                archived.push(
                    json!({"id":p.id,"title":p.title,"space_id":n.space,"stamp":s.space.stamp}),
                );
            }
            let level = self.level(a, &p.id)?;
            if level == Level::Hidden || !p.title.to_lowercase().contains(needle) {
                continue;
            }
            let mut item = json!({"id":p.id,"title":p.title,"revision":p.revision,"write":level>=Level::Write});
            if a.role == "operator" {
                item["space_id"] = json!("shared");
            } else {
                item["space_id"] = json!(n.space);
                item["parent_id"] = json!(n.parent);
                if level == Level::Manage {
                    item["policy"] = json!(n.policy);
                    item["effective"] = json!(s.policy);
                }
            }
            pages.push(item)
        }
        if a.role == "operator" && !pages.is_empty() {
            spaces.push(json!({"id":"shared","title":"Временный доступ","manage":false,"write":false,"stamp":""}));
        }
        spaces.sort_by_key(|s| (s["id"] != "main", s["title"].to_string()));
        let mut result = json!({"login":a.login,"role":a.role,"write":write,
            "history":a.history(),"full":!spaces.is_empty()&&a.role!="operator",
            "pages":pages,"spaces":spaces,"archived":archived});
        if manage || a.role == "owner" {
            result["teams"] = json!(self.teams)
        }
        if a.role == "owner" {
            result["members"] = json!(db.collect::<_, Vec<_>>(
                "SELECT login FROM accounts WHERE kind='member' ORDER BY login",
                &[],
                |r| r.get::<String>(0)
            )?);
        }
        Ok(result)
    }
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Change {
    CreateSpace {
        title: String,
    },
    Settings {
        space_id: String,
        stamp: String,
        title: String,
        manager: String,
        policy: Policy,
    },
    Policy {
        id: String,
        stamp: String,
        rule: Value,
    },
    Archive {
        space_id: String,
        stamp: String,
        id: Option<String>,
        archived: bool,
    },
    Move {
        id: String,
        stamp: String,
        space_id: String,
        parent_id: Option<String>,
        confirm: Option<String>,
    },
}

fn title_ok(title: &str) -> Api<()> {
    if title.is_empty() || title.chars().count() > 100 || title.chars().any(char::is_control) {
        return Err(BAD);
    }
    Ok(())
}

fn unique_title(db: &Connection, title: &str, except: &str) -> Api<()> {
    title_ok(title)?;
    if db.query_row(
        "SELECT EXISTS(SELECT 1 FROM spaces WHERE title=? AND id<>?)",
        params![title, except],
        |r| r.get::<bool>(0),
    )? {
        return Err(CONFLICT);
    }
    Ok(())
}

fn bump(db: &Connection, id: &str) -> Api<()> {
    db.execute(
        "UPDATE spaces SET stamp=? WHERE id=?",
        params![psina::random(), id],
    )?;
    Ok(())
}

fn descendants(db: &Connection, id: &str) -> Api<Vec<String>> {
    Ok(db.collect("WITH RECURSIVE branch(id) AS (
        SELECT id FROM locations WHERE id=? UNION SELECT l.id FROM locations l JOIN branch b ON l.parent=b.id
    ) SELECT id FROM branch ORDER BY id",params![id],|r|r.get(0))?)
}

fn revoke(db: &Connection, space: &str, root: Option<&str>) -> Api<()> {
    if let Some(id) = root {
        db.execute("WITH RECURSIVE branch(id) AS (
            SELECT id FROM locations WHERE id=? UNION SELECT l.id FROM locations l JOIN branch b ON l.parent=b.id
        ) DELETE FROM grants WHERE page IN (SELECT id FROM branch)",params![id])?;
    } else {
        db.execute(
            "DELETE FROM grants WHERE page IN (SELECT id FROM locations WHERE space=?)",
            params![space],
        )?;
    }
    Ok(())
}

impl Tree {
    fn management(&self, a: &Access, space: &str, stamp: &str) -> Api<&Space> {
        let s = self.spaces.get(space).ok_or(MISSING)?;
        if !s.manages(a) {
            return Err(MISSING);
        }
        if s.stamp != stamp {
            return Err(CONFLICT);
        }
        Ok(s)
    }

    fn change(&self, db: &Connection, a: &Access, change: Change) -> Api<Value> {
        if a.role != "owner" && !self.spaces.values().any(|s| s.manages(a)) {
            return Err(DENIED);
        }
        match change {
            Change::CreateSpace { title } => {
                if a.role != "owner" {
                    return Err(DENIED);
                }
                let title = title.trim();
                unique_title(db, title, "")?;
                let id = psina::random();
                let private = Policy {
                    groups: Some(BTreeSet::new()),
                    psina: false,
                };
                db.execute(
                    "INSERT INTO spaces(id,title,policy,stamp) VALUES(?,?,?,?)",
                    params![id, title, private.validate(self)?, psina::random()],
                )?;
                access::audit(db, &a.login, "create_space", &id, title)?;
                return Ok(json!({"space_id":id}));
            }
            Change::Settings {
                space_id,
                stamp,
                title,
                manager,
                policy,
            } => {
                let space = self.management(a, &space_id, &stamp)?;
                if space.archived {
                    return Err(CONFLICT);
                }
                let manager = (!manager.is_empty()).then_some(manager);
                if a.role != "owner" && (manager != space.manager || title != space.title) {
                    return Err(DENIED);
                }
                if let Some(login) = &manager
                    && !db.query_row(
                        "SELECT EXISTS(SELECT 1 FROM accounts WHERE kind='member' AND login=?)",
                        params![login],
                        |r| r.get::<bool>(0),
                    )?
                {
                    return Err(BAD);
                }
                let title = title.trim();
                unique_title(db, title, &space_id)?;
                let encoded = policy.validate(self)?;
                if policy != space.policy || manager != space.manager {
                    revoke(db, &space_id, None)?
                }
                db.execute(
                    "UPDATE spaces SET title=?,manager=?,policy=? WHERE id=?",
                    params![title, manager, encoded, space_id],
                )?;
                bump(db, &space_id)?;
                access::audit(
                    db,
                    &a.login,
                    "settings",
                    &space_id,
                    &json!({"manager":manager,"policy":policy,"title":title}).to_string(),
                )?;
            }
            Change::Policy { id, stamp, rule } => {
                let s = self.page_scope(&id)?;
                self.management(a, &s.space.id, &stamp)?;
                if s.archived {
                    return Err(CONFLICT);
                }
                let policy: Option<Policy> = serde_json::from_value(rule).map_err(|_| BAD)?;
                let encoded = policy.map(|p| p.validate(self)).transpose()?;
                db.execute(
                    "UPDATE locations SET policy=? WHERE id=?",
                    params![encoded, id],
                )?;
                revoke(db, &s.space.id, Some(&id))?;
                bump(db, &s.space.id)?;
                access::audit(
                    db,
                    &a.login,
                    "policy",
                    &id,
                    encoded.as_deref().unwrap_or("inherit"),
                )?;
            }
            Change::Archive {
                space_id,
                stamp,
                id,
                archived,
            } => {
                let space = self.management(a, &space_id, &stamp)?;
                if let Some(root) = &id {
                    let n = self.nodes.get(root).ok_or(MISSING)?;
                    if n.space != space_id {
                        return Err(MISSING);
                    }
                    if n.archived == archived
                        || self.scope(&space_id, n.parent.as_deref())?.archived
                    {
                        return Err(CONFLICT);
                    }
                    db.execute(
                        "UPDATE locations SET archived=? WHERE id=?",
                        params![archived, root],
                    )?;
                } else {
                    if space.archived == archived {
                        return Err(CONFLICT);
                    }
                    db.execute(
                        "UPDATE spaces SET archived=? WHERE id=?",
                        params![archived, space_id],
                    )?;
                }
                revoke(db, &space_id, id.as_deref())?;
                bump(db, &space_id)?;
                access::audit(
                    db,
                    &a.login,
                    if archived { "archive" } else { "restore" },
                    id.as_ref().unwrap_or(&space_id),
                    "",
                )?;
            }
            Change::Move {
                id,
                stamp,
                space_id,
                parent_id,
                confirm,
            } => {
                let source = self.page_scope(&id)?;
                let from = &source.space.id;
                self.management(a, from, &stamp)?;
                if from != &space_id && a.role != "owner" {
                    return Err(DENIED);
                }
                let dest = self.scope(&space_id, parent_id.as_deref())?;
                if source.archived || dest.archived {
                    return Err(CONFLICT);
                }
                let ids = descendants(db, &id)?;
                if parent_id.as_ref().is_some_and(|p| ids.contains(p)) {
                    return Err(BAD);
                }
                let mut next = self.clone();
                for key in &ids {
                    let n = next.nodes.get_mut(key).ok_or(INTERNAL)?;
                    n.space = space_id.clone();
                    if key == &id {
                        n.parent = parent_id.clone()
                    }
                }
                let preview = self.preview(db, &next, &ids, &id)?;
                if let Some(ticket) = confirm {
                    if preview["confirm"] != ticket {
                        return Err(CONFLICT);
                    }
                } else {
                    return Ok(preview);
                }
                // Foreign keys are deferred only until the entire subtree has moved.
                revoke(db, from, Some(&id))?;
                for key in &ids {
                    db.execute(
                        "UPDATE locations SET space=? WHERE id=?",
                        params![space_id, key],
                    )?;
                }
                db.execute(
                    "UPDATE locations SET parent=? WHERE id=?",
                    params![parent_id, id],
                )?;
                bump(db, from)?;
                if from != &space_id {
                    bump(db, &space_id)?
                }
                access::audit(
                    db,
                    &a.login,
                    "move",
                    &id,
                    &json!({"from":from,"to":space_id,"parent":parent_id,"count":ids.len()})
                        .to_string(),
                )?;
            }
        }
        Ok(json!({"applied":true}))
    }

    fn preview(&self, db: &Connection, next: &Tree, ids: &[String], root: &str) -> Api<Value> {
        let mut changes = Vec::new();
        let mut digest = Sha256::new();

        for key in ids {
            let before = self.page_scope(key)?;
            let after = next.page_scope(key)?;
            let revision: i64 = db.query_row(
                "SELECT MAX(revision) FROM pages WHERE id=?",
                params![key],
                |r| r.get(0),
            )?;
            let old = &self.nodes[key];
            let new = &next.nodes[key];
            digest.update(
                serde_json::to_vec(&(key, revision, old, new, before.space, after.space))
                    .map_err(|_| INTERNAL)?,
            );
            if key == root
                || before.policy != after.policy
                || before.space.manager != after.space.manager
            {
                changes.push(json!({"id":key,"before":before.policy,"after":after.policy,
                    "old_manager":before.space.manager,"new_manager":after.space.manager,"archived":after.archived}));
            }
        }
        // Include group changes without revealing the user directory to delegated managers.
        for r in db.query("SELECT m.login,m.team,t.permission,a.enabled FROM memberships m
            JOIN teams t ON t.name=m.team JOIN accounts a ON a.login=m.login ORDER BY m.login,m.team",&[])? {
            digest.update(
                serde_json::to_vec(&(
                    r.get::<String>(0)?,
                    r.get::<String>(1)?,
                    r.get::<String>(2)?,
                    r.get::<bool>(3)?,
                ))
                .map_err(|_| INTERNAL)?,
            );
        }
        // A replacement or extension of a grant also invalidates a preview.
        let mut count = 0;
        for r in db.query("WITH RECURSIVE branch(id) AS (
            SELECT id FROM locations WHERE id=? UNION SELECT l.id FROM locations l JOIN branch b ON l.parent=b.id
        ) SELECT login,page,revision,until FROM grants g WHERE page IN (SELECT id FROM branch) AND until>unixepoch()
        AND revision=(SELECT MAX(revision) FROM pages WHERE id=g.page) ORDER BY page,login",params![root])? {
            digest.update(
                serde_json::to_vec(&(
                    r.get::<String>(0)?,
                    r.get::<String>(1)?,
                    r.get::<i64>(2)?,
                    r.get::<i64>(3)?,
                ))
                .map_err(|_| INTERNAL)?,
            );
            count += 1;
        }
        Ok(
            json!({"confirm":format!("{:x}",digest.finalize()),"count":ids.len(),"changes":changes,"operator_grants":count}),
        )
    }
}

pub async fn change(State(app): Ctx, h: HeaderMap, Json(change): Json<Change>) -> Api<Json<Value>> {
    app.authorized(&h, move |db, a| {
        Ok(Json(Tree::load(db)?.change(db, &a, change)?))
    })
    .await
}
