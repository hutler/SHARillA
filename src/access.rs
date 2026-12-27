use crate::db::Connection;
use crate::{Api, App, Ctx, Failure, Status, bearer, psina};
use argon2::{
    Argon2, PasswordHash, PasswordHasher, PasswordVerifier,
    password_hash::{SaltString, rand_core::OsRng},
};
use axum::{Json, extract::State, http::HeaderMap};
use rusqlite::params;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use tokio::sync::Semaphore;

const BAD: Failure = Failure(Status::BAD_REQUEST);
const DENIED: Failure = Failure(Status::FORBIDDEN);
const UNKNOWN: Failure = Failure(Status::UNAUTHORIZED);
const MISSING: Failure = Failure(Status::NOT_FOUND);
const CONFLICT: Failure = Failure(Status::CONFLICT);
const BUSY: Failure = Failure(Status::TOO_MANY_REQUESTS);
static WORKERS: Semaphore = Semaphore::const_new(2);

pub fn audit(db: &Connection, actor: &str, action: &str, target: &str, detail: &str) -> Api<()> {
    db.execute(
        "INSERT INTO audit(actor,action,target,detail) VALUES (?,?,?,?)",
        params![actor, action, target, detail],
    )?;
    Ok(())
}

pub struct Access {
    pub login: String,
    pub role: &'static str,
    pub teams: BTreeMap<String, bool>,
    pub limited: HashSet<String>,
}

impl Access {
    pub fn history(&self) -> bool {
        matches!(self.role, "owner" | "member")
    }
}

// Page visibility is resolved from current membership or unexpired grants on every request.
pub enum Identity {
    Owner,
    Psina,
    Local(String),
}
impl Identity {
    pub fn resolve(self, db: &Connection) -> Api<Access> {
        let mut a = Access {
            login: String::new(),
            role: "member",
            teams: BTreeMap::new(),
            limited: HashSet::new(),
        };
        match self {
            Self::Owner => {
                a.login = "owner".into();
                a.role = "owner";
            }
            Self::Psina => {
                a.login = "psina".into();
                a.role = "psina";
            }
            Self::Local(token) => {
                let (login,kind):(String,String)=db.optional("SELECT a.login,a.kind FROM sessions s JOIN accounts a ON a.login=s.login
                    WHERE s.fingerprint=? AND s.until>unixepoch() AND a.enabled=1 AND a.generation=s.generation",
                    params![fingerprint(&token)],|r|Ok((r.get(0)?,r.get(1)?)))?.ok_or(UNKNOWN)?;
                a.login = login;
                if kind == "operator" {
                    a.role = "operator";
                    a.limited = db.collect(
                        "SELECT page FROM grants g WHERE login=? AND until>unixepoch()
                        AND revision=(SELECT MAX(revision) FROM pages WHERE id=g.page)",
                        params![&a.login],
                        |r| r.get(0),
                    )?;
                } else {
                    a.teams = db.collect(
                        "SELECT t.name,t.permission='editor' FROM memberships m
                        JOIN teams t ON t.name=m.team WHERE m.login=?",
                        params![&a.login],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )?;
                }
            }
        }
        Ok(a)
    }
}

// Bridge identity is resolved from the local pairing, never from a caller-supplied login.
pub fn member(db: &Connection, login: &str) -> Api<Access> {
    if !db.query_row(
        "SELECT EXISTS(SELECT 1 FROM accounts WHERE login=? AND enabled=1 AND kind='member')",
        params![login],
        |r| r.get::<bool>(0),
    )? {
        return Err(MISSING);
    }
    let teams:BTreeMap<String,bool>=db.collect("SELECT t.name,t.permission='editor' FROM memberships m JOIN teams t ON t.name=m.team WHERE m.login=?",params![login],|r|Ok((r.get(0)?,r.get(1)?)))?;
    Ok(Access {
        login: login.to_owned(),
        role: "member",
        teams,
        limited: HashSet::new(),
    })
}

fn fingerprint(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}

pub fn logout(db: &Connection, token: &str) -> Api<()> {
    db.execute(
        "DELETE FROM sessions WHERE fingerprint=?",
        params![fingerprint(token)],
    )?;
    Ok(())
}

fn username(name: &str) -> Api<String> {
    let s = name.trim().to_ascii_lowercase();
    if !(2..=48).contains(&s.len())
        || matches!(s.as_str(), "owner" | "psina" | "system")
        || !s
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_'))
    {
        return Err(BAD);
    }
    Ok(s)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Login {
    login: String,
    password: String,
}

fn hash(password: &str) -> Api<String> {
    if password.chars().count() < 12 || password.len() > 512 || password.trim().is_empty() {
        return Err(BAD);
    }
    Argon2::default()
        .hash_password(password.as_bytes(), &SaltString::generate(&mut OsRng))
        .map(|v| v.to_string())
        .map_err(|_| Failure(Status::INTERNAL_SERVER_ERROR))
}

pub async fn login(State(app): Ctx, Json(req): Json<Login>) -> Api<Json<Value>> {
    let name = username(&req.login).map_err(|_| UNKNOWN)?;
    if req.password.len() > 512 {
        return Err(UNKNOWN);
    }
    let permit = WORKERS.try_acquire().map_err(|_| BUSY)?;
    let lookup = name.clone();
    let row = app
        .clone()
        .db(move |db| {
            // Bound failed sign-ins, including requests for non-existing accounts.
            db.execute("DELETE FROM login_attempts WHERE at <= unixepoch()-60", &[])?;
            let issued = db.execute(
                "INSERT INTO login_attempts(login) SELECT ?1 WHERE
                 (SELECT count(*) FROM login_attempts WHERE login=?1)<8
                 AND (SELECT count(*) FROM login_attempts)<120",
                params![&lookup],
            )?;
            if issued == 0 {
                return Err(BUSY);
            }
            Ok(db.optional(
                "SELECT digest,generation FROM accounts WHERE login=? AND enabled=1",
                params![lookup],
                |r| Ok((r.get::<String>(0)?, r.get::<i64>(1)?)),
            )?)
        })
        .await?;
    let (digest, generation) = row.unwrap_or_else(|| (app.dummy.clone(), -1));
    let valid = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        PasswordHash::new(&digest).is_ok_and(|h| {
            Argon2::default()
                .verify_password(req.password.as_bytes(), &h)
                .is_ok()
        })
    })
    .await
    .map_err(|_| Failure(Status::INTERNAL_SERVER_ERROR))?;
    if !valid || generation < 0 {
        return Err(UNKNOWN);
    }
    app.db(move |db| {
        let key = format!("local.{}", psina::random());
        db.execute("DELETE FROM sessions WHERE until<=unixepoch()", &[])?;
        db.execute("DELETE FROM login_attempts WHERE login=?", params![&name])?;
        // A block or password reset racing with the hash check invalidates this login.
        let n = db.execute(
            "INSERT INTO sessions(fingerprint,login,generation,until)
             SELECT ?1,login,generation,unixepoch()+28800 FROM accounts
             WHERE login=?2 AND generation=?3 AND enabled=1",
            params![fingerprint(&key), name, generation],
        )?;
        if n != 1 {
            return Err(UNKNOWN);
        }
        Ok(Json(json!({"session":key,"expires_in":28800})))
    })
    .await
}

pub fn dummy() -> Api<String> {
    hash(&psina::random())
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Account {
        login: String,
        password: String,
        kind: String,
    },
    Password {
        login: String,
        password: String,
    },
    Enabled {
        login: String,
        enabled: bool,
    },
    Group {
        name: String,
        permission: String,
    },
    Membership {
        login: String,
        team: String,
        add: bool,
    },
    Grant {
        login: String,
        page: String,
        revision: i64,
        seconds: i64,
    },
    Revoke {
        login: String,
        page: String,
    },
}

impl Command {
    fn apply(self, db: &Connection) -> Api<()> {
        match self {
            Self::Account {
                login,
                password,
                kind,
            } => {
                let login = username(&login)?;
                if !matches!(kind.as_str(), "member" | "operator") {
                    return Err(BAD);
                }
                if db.execute(
                    "INSERT INTO accounts(login,digest,kind) VALUES(?,?,?) ON CONFLICT DO NOTHING",
                    params![login, password, kind],
                )? == 0
                {
                    return Err(CONFLICT);
                }
                audit(db, "owner", "account", &login, &kind)?;
            }
            Self::Password { login, password } => {
                if db.execute(
                    "UPDATE accounts SET digest=?,generation=generation+1 WHERE login=?",
                    params![password, login],
                )? == 0
                {
                    return Err(MISSING);
                }
                logout_all(db, &login)?;
                audit(db, "owner", "password", &login, "")?;
            }
            Self::Enabled { login, enabled } => {
                if db.execute(
                    "UPDATE accounts SET enabled=?,generation=generation+1 WHERE login=?",
                    params![enabled, login],
                )? == 0
                {
                    return Err(MISSING);
                }
                logout_all(db, &login)?;
                audit(
                    db,
                    "owner",
                    if enabled { "enable" } else { "disable" },
                    &login,
                    "",
                )?;
            }
            Self::Group { name, permission } => {
                let name = name.trim();
                if name.is_empty()
                    || name.chars().count() > 64
                    || name.chars().any(char::is_control)
                    || !matches!(permission.as_str(), "reader" | "editor")
                {
                    return Err(BAD);
                }
                if db.execute(
                    "INSERT INTO teams(name,permission) VALUES(?,?) ON CONFLICT DO NOTHING",
                    params![name, permission],
                )? == 0
                {
                    return Err(CONFLICT);
                }
                audit(db, "owner", "group", name, &permission)?;
            }
            Self::Membership { login, team, add } => {
                if add {
                    if db.execute("INSERT INTO memberships(login,team)
                        SELECT a.login,t.name FROM accounts a,teams t WHERE a.login=? AND a.kind='member' AND t.name=? ON CONFLICT DO NOTHING",
                        params![login,team])?==0{return Err(BAD)}
                } else if db.execute(
                    "DELETE FROM memberships WHERE login=? AND team=?",
                    params![login, team],
                )? == 0
                {
                    return Err(MISSING);
                }
                audit(
                    db,
                    "owner",
                    if add { "join" } else { "leave" },
                    &login,
                    &team,
                )?;
            }
            Self::Grant {
                login,
                page,
                revision,
                seconds,
            } => {
                if !(1..=86400).contains(&seconds) {
                    return Err(BAD);
                }
                if !crate::library::Tree::load(db)?.active(&page) {
                    return Err(CONFLICT);
                }
                let until: i64 =
                    db.query_row("SELECT unixepoch()+?", params![seconds], |r| r.get(0))?;
                let count=db.execute("INSERT INTO grants(login,page,revision,until)
                    SELECT login,?2,?3,?4 FROM accounts WHERE login=?1 AND kind='operator' AND enabled=1
                    AND ?3=(SELECT MAX(revision) FROM pages WHERE id=?2)
                    ON CONFLICT(login,page) DO UPDATE SET revision=excluded.revision,until=excluded.until",
                    params![login,page,revision,until])?;
                if count == 0 {
                    return Err(CONFLICT);
                }
                audit(
                    db,
                    "owner",
                    "grant",
                    &login,
                    &format!("{page} v{revision} → {until}"),
                )?;
            }
            Self::Revoke { login, page } => {
                if db.execute(
                    "DELETE FROM grants WHERE login=? AND page=?",
                    params![login, page],
                )? == 0
                {
                    return Err(MISSING);
                }
                audit(db, "owner", "revoke", &login, &page)?;
            }
        }
        Ok(())
    }
}

fn logout_all(db: &Connection, login: &str) -> Api<()> {
    db.execute("DELETE FROM login_attempts WHERE login=?", params![login])?;
    db.execute("DELETE FROM sessions WHERE login=?", params![login])?;
    db.execute("DELETE FROM grants WHERE login=?", params![login])?;
    Ok(())
}

fn owner(app: &App, h: &HeaderMap) -> Api<()> {
    if bearer(h)? != app.owner {
        return Err(DENIED);
    }
    Ok(())
}

pub async fn change(
    State(app): Ctx,
    h: HeaderMap,
    Json(mut command): Json<Command>,
) -> Api<Status> {
    owner(&app, &h)?;
    if let Command::Account { password, .. } | Command::Password { password, .. } = &mut command {
        let permit = WORKERS.try_acquire().map_err(|_| BUSY)?;
        let plain = std::mem::take(password);
        *password = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            hash(&plain)
        })
        .await
        .map_err(|_| Failure(Status::INTERNAL_SERVER_ERROR))??;
    }
    app.db(move |db| {
        let tx = db.transaction()?;
        command.apply(&tx)?;
        tx.commit()?;
        Ok(Status::NO_CONTENT)
    })
    .await
}

fn rows(
    db: &Connection,
    sql: &str,
    f: impl FnMut(&crate::db::Row) -> anyhow::Result<Value>,
) -> anyhow::Result<Vec<Value>> {
    db.collect(sql, &[], f)
}

pub async fn dashboard(State(app): Ctx, h: HeaderMap) -> Api<Json<Value>> {
    owner(&app, &h)?;
    app.db(move |db| {
        let users = rows(
            db,
            "SELECT login,kind,enabled FROM accounts ORDER BY login",
            |r| {
                Ok(json!({
                    "login":r.get::<String>(0)?,
                    "kind":r.get::<String>(1)?,
                    "enabled":r.get::<bool>(2)?
                }))
            },
        )?;
        let groups = rows(db, "SELECT name,permission FROM teams ORDER BY name", |r| {
            Ok(json!({"name":r.get::<String>(0)?, "permission":r.get::<String>(1)?}))
        })?;
        let memberships = rows(
            db,
            "SELECT login,team FROM memberships ORDER BY team,login",
            |r| Ok(json!({"login":r.get::<String>(0)?, "team":r.get::<String>(1)?})),
        )?;
        let grants = rows(
            db,
            "SELECT login,page,revision,until FROM grants g WHERE until>unixepoch()
             AND revision=(SELECT MAX(revision) FROM pages WHERE id=g.page) ORDER BY until",
            |r| {
                Ok(json!({
                    "login":r.get::<String>(0)?,
                    "page":r.get::<String>(1)?,
                    "revision":r.get::<i64>(2)?,
                    "until":r.get::<i64>(3)?
                }))
            },
        )?;
        let audit = rows(
            db,
            "SELECT at,actor,action,target,detail FROM audit ORDER BY id DESC LIMIT 100",
            |r| {
                Ok(json!({
                    "at":r.get::<i64>(0)?,
                    "actor":r.get::<String>(1)?,
                    "action":r.get::<String>(2)?,
                    "target":r.get::<String>(3)?,
                    "detail":r.get::<String>(4)?
                }))
            },
        )?;
        Ok(Json(json!({
            "users":users,
            "groups":groups,
            "memberships":memberships,
            "grants":grants,
            "audit":audit
        })))
    })
    .await
}
