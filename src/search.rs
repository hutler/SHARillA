//! One inverted index for both backends. It holds no authorization decisions.
//! Rank, count, snippets and suggestions are computed only over readable pages.
use crate::document;
use crate::{Api, Ctx, Status, db::Connection, library::Tree, store};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::HeaderMap,
};
use pulldown_cmark::{Event, Tag};
use rusqlite::params;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashSet};

const MAX_TERMS: usize = 12;
const WORD_LEN: usize = 64;

fn normalize(s: &str) -> String {
    s.chars()
        .flat_map(char::to_lowercase)
        .map(|c| if c == 'ё' { 'е' } else { c })
        .collect()
}

fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(|w| normalize(w).chars().take(WORD_LEN).collect())
}

fn document(markdown: &str) -> (String, BTreeSet<String>) {
    let mut links = BTreeSet::new();
    let mut plain = String::new();
    let cards = document::cards(markdown);
    links.extend(cards.iter().map(|(_, id)| id.clone()));
    let mut ranges = cards.iter().peekable();
    for (event, span) in document::markdown(markdown).into_offset_iter() {
        while ranges.peek().is_some_and(|(r, _)| r.end <= span.start) {
            ranges.next();
        }
        if ranges.peek().is_some_and(|(r, _)| r.contains(&span.start)) {
            plain.push(' ');
            continue;
        }
        match event {
            Event::Text(s) | Event::Code(s) => plain.push_str(&s),
            Event::Start(Tag::Link { dest_url, .. }) => {
                if let Some(id) = document::page_link(&dest_url) {
                    links.insert(id.to_owned());
                }
            }
            Event::SoftBreak | Event::HardBreak | Event::Rule | Event::End(_) => plain.push(' '),
            _ => {}
        }
    }
    (
        plain.split_whitespace().collect::<Vec<_>>().join(" "),
        links,
    )
}

pub fn install(db: &Connection) -> anyhow::Result<()> {
    let collation = if db.is_pg() { "\"C\"" } else { "BINARY" };
    db.execute_batch(&format!("CREATE TABLE search_terms(
        term TEXT COLLATE {collation} NOT NULL, page TEXT NOT NULL, PRIMARY KEY(term,page));
        CREATE INDEX search_by_page ON search_terms(page);
        CREATE TABLE page_links(source TEXT NOT NULL,target TEXT NOT NULL,PRIMARY KEY(source,target));
        CREATE INDEX links_by_target ON page_links(target);"))?;
    rebuild(db)
}

pub fn rebuild(db: &Connection) -> anyhow::Result<()> {
    for entry in store::list(db)? {
        if let Some(p) = store::read(db, &entry.id)? {
            index(db, &p)?;
        }
    }
    Ok(())
}

pub fn index(db: &Connection, p: &store::Page) -> anyhow::Result<()> {
    let (plain, links) = document(&p.body);
    let terms = words(&p.title)
        .chain(words(&plain))
        .collect::<BTreeSet<_>>();
    db.execute("DELETE FROM search_terms WHERE page=?", params![p.id])?;
    db.execute("DELETE FROM page_links WHERE source=?", params![p.id])?;
    for (table, cols, values) in [
        ("search_terms", "term,page", terms),
        ("page_links", "target,source", links),
    ] {
        let values = values.into_iter().collect::<Vec<_>>();
        for batch in values.chunks(256) {
            let rows = std::iter::repeat_n("(?,?)", batch.len())
                .collect::<Vec<_>>()
                .join(",");
            let mut args: Vec<&dyn rusqlite::ToSql> = Vec::with_capacity(batch.len() * 2);
            for v in batch {
                args.push(v);
                args.push(&p.id);
            }
            db.execute(&format!("INSERT INTO {table}({cols}) VALUES {rows}"), &args)?;
        }
    }
    Ok(())
}

fn matches(db: &Connection, terms: &[String]) -> anyhow::Result<HashSet<String>> {
    if terms.is_empty() {
        return Ok(HashSet::new());
    }
    let sql = std::iter::repeat_n(
        "SELECT DISTINCT page FROM search_terms WHERE term>=? AND term<?",
        terms.len(),
    )
    .collect::<Vec<_>>()
    .join(" INTERSECT ");
    // Terms contain only normalized letters and digits, so this exclusive
    // upper bound covers all words beginning with the requested prefix.
    let bounds = terms
        .iter()
        .flat_map(|t| [t.clone(), format!("{t}\u{10ffff}")])
        .collect::<Vec<_>>();
    let args = bounds
        .iter()
        .map(|b| b as &dyn rusqlite::ToSql)
        .collect::<Vec<_>>();
    db.collect(&sql, &args, |r| r.get(0))
}

fn snippet(text: &str, terms: &[String]) -> String {
    let at = text
        .match_indices(|c: char| c.is_alphanumeric())
        .map(|(i, _)| i)
        .filter(|&i| !text[..i].ends_with(|c: char| c.is_alphanumeric()))
        .find(|&i| {
            words(&text[i..])
                .next()
                .is_some_and(|w| terms.iter().any(|t| w.starts_with(t)))
        })
        .unwrap_or(0);
    let start = text[..at]
        .char_indices()
        .rev()
        .nth(44)
        .map_or(0, |(i, _)| i);
    let end = text[start..]
        .char_indices()
        .nth(160)
        .map_or(text.len(), |(i, _)| start + i);
    format!(
        "{}{}{}",
        if start > 0 { "…" } else { "" },
        &text[start..end],
        if end < text.len() { "…" } else { "" }
    )
}

#[derive(Deserialize)]
pub struct Search {
    q: String,
    limit: Option<usize>,
    offset: Option<usize>,
}

pub async fn find(State(app): Ctx, h: HeaderMap, Query(query): Query<Search>) -> Api<Json<Value>> {
    app.authorized(&h, move |db, a| lookup(db, &a, query)).await
}

fn lookup(db: &Connection, a: &crate::access::Access, query: Search) -> Api<Json<Value>> {
    let limit = query.limit.unwrap_or(20);
    if !(1..=50).contains(&limit) || query.q.chars().count() > 256 {
        return Err(Status::BAD_REQUEST.into());
    }
    let terms = words(&query.q).collect::<Vec<_>>();
    if terms.len() > MAX_TERMS {
        return Err(Status::BAD_REQUEST.into());
    }
    let tree = Tree::load(db)?;
    let ids = matches(db, &terms)?;
    let mut hits = store::list(db)?
        .into_iter()
        .filter(|e| ids.contains(&e.id) && tree.check(a, &e.id, false, false).is_ok())
        .collect::<Vec<_>>();
    // Stable ordering retains publication order among equally good titles.
    let exact = normalize(query.q.trim());
    hits.sort_by_cached_key(|p| {
        let title = normalize(&p.title);
        let weight = terms
            .iter()
            .filter(|t| words(&title).any(|w| w.starts_with(t.as_str())))
            .count();
        (title != exact, std::cmp::Reverse(weight))
    });
    let total = hits.len();
    let mut suggestions = BTreeSet::new();
    let mut results = Vec::new();
    for hit in hits.into_iter().skip(query.offset.unwrap_or(0)).take(limit) {
        let page = store::read(db, &hit.id)?.ok_or(Status::INTERNAL_SERVER_ERROR)?;
        if a.role == "operator" {
            crate::access::audit(
                db,
                &a.login,
                "snippet",
                &page.id,
                &page.revision.to_string(),
            )?;
        }
        let (body, _) = document(&page.body);
        if let Some(last) = terms.last() {
            for w in words(&page.title)
                .chain(words(&body))
                .filter(|w| w != last && w.starts_with(last))
            {
                if suggestions.len() >= 5 {
                    break;
                }
                suggestions.insert(w);
            }
        }
        results.push(json!({"id":page.id,"revision":page.revision,"title":page.title,"snippet":snippet(&body,&terms)}));
    }
    Ok(Json(
        json!({"total":total,"results":results,"suggestions":suggestions}),
    ))
}

pub async fn backlinks(
    State(app): Ctx,
    h: HeaderMap,
    Path(id): Path<String>,
) -> Api<Json<Vec<store::Entry>>> {
    app.authorized(&h, move |db, a| {
        let tree = Tree::load(db)?;
        tree.check(&a, &id, false, false)?;
        let sources: HashSet<String> = db.collect(
            "SELECT source FROM page_links WHERE target=?",
            params![id],
            |r| r.get(0),
        )?;
        Ok(Json(
            store::list(db)?
                .into_iter()
                .filter(|e| {
                    e.id != id
                        && sources.contains(&e.id)
                        && tree.check(&a, &e.id, false, false).is_ok()
                })
                .collect(),
        ))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn russian_and_english_markdown() {
        let (s, links) = document(
            "## Ёжик\n[Release](#/page/first) [Docs](https://example.org) `[Code](#/page/other)`",
        );
        assert_eq!(links, BTreeSet::from(["first".to_owned()]));
        assert!(words(&s).any(|w| w == "ежик"));
        assert!(words(&s).any(|w| w == "release"));
        assert!(!s.contains("example.org"));
        let quote = snippet(
            &format!("{} Искомое слово", "Ж".repeat(220)),
            &["иско".into()],
        );
        assert!(quote.starts_with('…') && quote.contains("Искомое"));
    }
}
