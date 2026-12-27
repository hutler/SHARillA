use crate::{bridge, db::Connection, document, drafts, images, psina, search};
use anyhow::{Context, Result, ensure};
use rusqlite::params;

pub fn sqlite(path: &str) -> Result<Connection> {
    let db = rusqlite::Connection::open(path)?;
    let version: i64 = db.pragma_query_value(None, "user_version", |row| row.get(0))?;
    ensure!(version <= 9, "Unsupported database version");
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS pages (
        id TEXT NOT NULL, revision INTEGER NOT NULL, title TEXT NOT NULL,
        body TEXT NOT NULL, PRIMARY KEY (id,revision))",
    )?;
    db.execute_batch(include_str!("access.sql"))?;
    if version < 3 {
        db.execute_batch(include_str!("library.sql"))?;
    }
    let mut db = Connection::SQLite(db);
    if version < 9 {
        let tx = db.transaction()?;
        tx.execute_batch(document::SCHEMA)?;
        if version < 4 {
            search::install(&tx)?
        } else if version == 4 {
            search::rebuild(&tx)?
        }
        tx.execute_batch(drafts::SCHEMA)?;
        tx.execute_batch(images::SCHEMA)?;
        tx.execute_batch(bridge::SCHEMA)?;
        tx.execute_batch(bridge::l2::SCHEMA)?;
        tx.execute_batch("PRAGMA user_version=9")?;
        tx.commit()?;
    }
    Ok(db)
}

fn empty(db: &Connection) -> Result<bool> {
    db.query_row(
        "SELECT NOT EXISTS(SELECT 1 FROM pg_class WHERE relnamespace='public'::regnamespace)",
        &[],
        |r| r.get(0),
    )
}

pub fn postgres() -> Result<Connection> {
    let mut db = Connection::postgres()?;
    let tx = db.transaction()?;
    if empty(&tx)? {
        tx.execute_batch(include_str!("postgres.sql"))?;
        tx.execute("INSERT INTO spaces(id,title,policy,stamp) VALUES('main','Общее','{\"groups\":null,\"psina\":true}',?)",params![psina::random()])?;
        search::install(&tx)?;
    }
    upgrade(&tx)?;
    ensure!(
        tx.query_row("SELECT version FROM sharilla_schema", &[], |r| r
            .get::<i64>(0))?
            == 9,
        "Unsupported database version"
    );
    tx.execute_batch(
        "CREATE TEMP TABLE sessions(fingerprint BYTEA PRIMARY KEY, login TEXT NOT NULL,
        generation BIGINT NOT NULL, until BIGINT NOT NULL);
        CREATE TEMP TABLE login_attempts(login TEXT NOT NULL,
        at BIGINT NOT NULL DEFAULT (floor(extract(epoch from statement_timestamp()))::bigint))",
    )?;
    tx.commit()?;
    Ok(db)
}

fn upgrade(db: &Connection) -> Result<()> {
    if db.query_row("SELECT version FROM sharilla_schema", &[], |r| {
        r.get::<i64>(0)
    })? == 4
    {
        db.execute_batch(document::SCHEMA)?;
        search::rebuild(db)?;
        db.execute_batch("UPDATE sharilla_schema SET version=5")?;
    }
    if db.query_row("SELECT version FROM sharilla_schema", &[], |r| {
        r.get::<i64>(0)
    })? == 5
    {
        db.execute_batch(drafts::SCHEMA)?;
        db.execute_batch("UPDATE sharilla_schema SET version=6")?;
    }
    if db.query_row("SELECT version FROM sharilla_schema", &[], |r| {
        r.get::<i64>(0)
    })? == 6
    {
        db.execute_batch(images::SCHEMA)?;
        db.execute_batch("UPDATE sharilla_schema SET version=7")?;
    }
    if db.query_row("SELECT version FROM sharilla_schema", &[], |r| {
        r.get::<i64>(0)
    })? == 7
    {
        db.execute_batch(bridge::SCHEMA)?;
        db.execute_batch("UPDATE sharilla_schema SET version=8")?;
    }
    if db.query_row("SELECT version FROM sharilla_schema", &[], |r| {
        r.get::<i64>(0)
    })? == 8
    {
        db.execute_batch(bridge::l2::SCHEMA)?;
        db.execute_batch("UPDATE sharilla_schema SET version=9")?;
    }
    Ok(())
}

// Only durable state moves. Explicit columns preserve history order and avoid
// depending on physical column order. Never open a missing source with CREATE.
const TABLES: [(&str, &str); 17] = [
    ("pages", "rowid,id,revision,title,body"),
    ("section_map", "page,revision,ids"),
    ("accounts", "login,digest,kind,enabled,generation"),
    ("teams", "name,permission"),
    ("memberships", "login,team"),
    ("grants", "login,page,revision,until"),
    ("audit", "id,at,actor,action,target,detail"),
    ("spaces", "id,title,manager,policy,stamp,archived"),
    ("drafts", "id,author,version,updated,payload"),
    ("editor_images", "id,draft,page,mime"),
    (
        "file_versions",
        "id,series,ordinal,filename,size_bytes,digest,object_id,provider",
    ),
    ("pt_pairs", "scope,login,binding,generation,expires,remote"),
    ("pt_links", "scope,id,task,page,pinned,removed"),
    ("pt_handoffs", "scope,id,retry,payload,until,decision"),
    (
        "pt_l2",
        "id,scope,token,link,job,expires,revoked,prepared,payload",
    ),
    ("pt_stop", "id"),
    ("locations", "id,space,parent,policy,archived"),
];

pub fn migrate(path: &str) -> Result<()> {
    let source =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    let mut source = Connection::SQLite(source);
    let source = source.transaction()?;
    let v: i64 = source.query_row("PRAGMA user_version", &[], |r| r.get(0))?;
    ensure!(
        (3..=9).contains(&v),
        "Open the SQLite file with SHARillA M08 before migrating"
    );
    ensure!(
        source.query("PRAGMA foreign_key_check", &[])?.is_empty(),
        "Broken source relationships"
    );
    ensure!(source.query_row("SELECT NOT EXISTS(SELECT 1 FROM pages p LEFT JOIN locations l ON p.id=l.id WHERE l.id IS NULL)",&[],|r|r.get::<bool>(0))?,"Missing page locations");
    let mut destination = Connection::postgres()?;
    let tx = destination.transaction()?;
    ensure!(empty(&tx)?, "PostgreSQL requires an empty public schema");
    tx.execute_batch(include_str!("postgres.sql"))?;
    tx.execute_batch(document::SCHEMA)?;
    tx.execute_batch(drafts::SCHEMA)?;
    tx.execute_batch(images::SCHEMA)?;
    tx.execute_batch(bridge::SCHEMA)?;
    tx.execute_batch(bridge::l2::SCHEMA)?;
    for (table, cols) in TABLES {
        if matches!(table, "pt_l2" | "pt_stop") && v < 9 {
            continue;
        }
        if table.starts_with("pt_") && v < 8 {
            continue;
        }
        if table == "file_versions" && v < 7 {
            continue;
        }
        if matches!(table, "drafts" | "editor_images") && v < 6 {
            continue;
        }
        if table == "section_map" && v < 5 {
            continue;
        }
        let markers = cols.split(',').map(|_| "?").collect::<Vec<_>>().join(",");
        let insert = format!("INSERT INTO {table}({cols}) VALUES({markers}) RETURNING {cols}");
        let mut n = 0;
        loop {
            let rows = source.query(
                &format!("SELECT {cols} FROM {table} ORDER BY rowid LIMIT 64 OFFSET {n}"),
                &[],
            )?;
            if rows.is_empty() {
                break;
            }
            for row in rows {
                let args = row
                    .0
                    .iter()
                    .map(|v| v as &dyn rusqlite::ToSql)
                    .collect::<Vec<_>>();
                let result = tx
                    .query(&insert, &args)
                    .with_context(|| format!("Migration failed for {table}"))?;
                ensure!(
                    result.len() == 1 && result[0].0 == row.0,
                    "Verification failed for {table}"
                );
                n += 1;
            }
        }
        let count: i64 =
            tx.query_row(&format!("SELECT COUNT(*) FROM {table}"), &[], |r| r.get(0))?;
        ensure!(count == n, "Incorrect row count for {table}");
    }
    tx.execute_batch("SET CONSTRAINTS ALL IMMEDIATE;
      SELECT setval(pg_get_serial_sequence('pages','rowid'),COALESCE(MAX(rowid),0)+1,false) FROM pages;
      SELECT setval(pg_get_serial_sequence('audit','id'),COALESCE(MAX(id),0)+1,false) FROM audit;")?;
    search::install(&tx)?;
    tx.execute_batch("UPDATE sharilla_schema SET version=9")?;
    tx.commit()?;
    // The source is intentionally rolled back on drop, even on success.
    Ok(())
}
