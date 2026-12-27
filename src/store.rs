use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Debug)]
pub struct Page {
    pub id: String,
    pub revision: i64,
    pub title: String,
    pub body: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edit {
    pub title: String,
    pub body: String,
    pub base_revision: i64,
    pub space_id: Option<String>,
    pub parent_id: Option<String>,
    pub stamp: Option<String>,
}

#[derive(Serialize)]
pub struct Entry {
    pub id: String,
    pub revision: i64,
    pub title: String,
}

pub fn init(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS pages (
        id TEXT NOT NULL, revision INTEGER NOT NULL, title TEXT NOT NULL,
        body TEXT NOT NULL, PRIMARY KEY (id, revision)
    )",
    )
}

pub fn list(db: &Connection) -> rusqlite::Result<Vec<Entry>> {
    db.prepare(
        "SELECT p.id,p.revision,p.title FROM pages p
        JOIN (SELECT id,MAX(revision) AS revision FROM pages GROUP BY id)
        USING(id,revision) ORDER BY p.rowid DESC",
    )?
    .query_map([], |r| {
        Ok(Entry {
            id: r.get(0)?,
            revision: r.get(1)?,
            title: r.get(2)?,
        })
    })?
    .collect()
}

pub fn read(db: &Connection, id: &str) -> rusqlite::Result<Option<Page>> {
    db.query_row(
        "SELECT id,revision,title,body FROM pages WHERE id=?1
        ORDER BY revision DESC LIMIT 1",
        [id],
        |r| {
            Ok(Page {
                id: r.get(0)?,
                revision: r.get(1)?,
                title: r.get(2)?,
                body: r.get(3)?,
            })
        },
    )
    .optional()
}

// Keep the comparison and insert in one write transaction, even across processes.
pub fn save(tx: &rusqlite::Transaction, id: String, edit: Edit) -> rusqlite::Result<Option<Page>> {
    let latest: i64 = tx.query_row(
        "SELECT COALESCE(MAX(revision),0) FROM pages WHERE id=?1",
        [&id],
        |row| row.get(0),
    )?;
    if latest != edit.base_revision {
        return Ok(None);
    }
    let page = Page {
        id,
        revision: latest + 1,
        title: edit.title.trim().into(),
        body: edit.body,
    };
    tx.execute(
        "INSERT INTO pages(id,revision,title,body) VALUES(?1,?2,?3,?4)",
        params![page.id, page.revision, page.title, page.body],
    )?;
    Ok(Some(page))
}

pub fn history(db: &Connection, id: &str) -> rusqlite::Result<Vec<Entry>> {
    db.prepare("SELECT id,revision,title FROM pages WHERE id=? ORDER BY revision DESC")?
        .query_map([id], |r| {
            Ok(Entry {
                id: r.get(0)?,
                revision: r.get(1)?,
                title: r.get(2)?,
            })
        })?
        .collect()
}
pub fn version(db: &Connection, id: &str, rev: i64) -> rusqlite::Result<Option<Page>> {
    db.query_row(
        "SELECT id,revision,title,body FROM pages WHERE id=? AND revision=?",
        params![id, rev],
        |r| {
            Ok(Page {
                id: r.get(0)?,
                revision: r.get(1)?,
                title: r.get(2)?,
                body: r.get(3)?,
            })
        },
    )
    .optional()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stale_edit_keeps_both_revisions() -> rusqlite::Result<()> {
        let mut db = Connection::open_in_memory()?;
        init(&db)?;
        let edit = |base_revision, body: &str| Edit {
            title: "A".into(),
            body: body.into(),
            base_revision,
            space_id: None,
            parent_id: None,
            stamp: None,
        };
        let tx = db.transaction()?;
        assert!(save(&tx, "a".into(), edit(0, "first"))?.is_some());
        assert!(save(&tx, "a".into(), edit(1, "second"))?.is_some());
        assert!(save(&tx, "a".into(), edit(1, "stale"))?.is_none());
        tx.commit()?;
        assert_eq!(list(&db)?.len(), 1);
        assert_eq!(read(&db, "a")?.unwrap().body, "second");
        assert_eq!(
            db.query_row("SELECT body FROM pages WHERE revision=1", [], |row| row
                .get::<_, String>(
                0
            ))?,
            "first"
        );
        Ok(())
    }
}
