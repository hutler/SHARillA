//! Section identities are versioned separately from verbatim Markdown.
//! All offsets refer to original UTF-8 bytes, including CRLF and indentation.
use crate::{
    Api, Ctx, Status,
    access::{self, Access},
    db::Connection,
    library::Tree,
    search,
    store::{self, Page},
};
use axum::{
    Json,
    extract::{Path, State},
    http::HeaderMap,
};
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet, VecDeque};

pub const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS section_map(
    page TEXT NOT NULL, revision BIGINT NOT NULL, ids TEXT NOT NULL,
    PRIMARY KEY(page,revision), FOREIGN KEY(page,revision) REFERENCES pages(id,revision)
);";

#[derive(Serialize, Debug)]
pub struct Section {
    id: String,
    title: String,
    level: u8,
    line: usize,
    start: usize,
    end: usize,
}

#[derive(Serialize)]
pub struct View {
    #[serde(flatten)]
    pub page: Page,
    sections: Vec<Section>,
}

pub fn markdown(text: &str) -> Parser<'_> {
    Parser::new_ext(
        text,
        Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH,
    )
}

fn outline(text: &str, rev: i64) -> Vec<Section> {
    let mut list = Vec::<Section>::new();
    let mut depth = 0;
    let mut heading = false;
    let mut line = 0;
    let mut cursor = 0;
    for (event, span) in markdown(text).into_offset_iter() {
        match event {
            Event::Start(tag) => {
                if let Tag::Heading { level, .. } = tag
                    && depth == 0
                {
                    let start = text[..span.start].rfind(['\n', '\r']).map_or(0, |i| i + 1);
                    let prefix = &text[cursor..start];
                    line += prefix.matches(['\n', '\r']).count() - prefix.matches("\r\n").count();
                    cursor = start;
                    if let Some(last) = list.last_mut() {
                        last.end = start
                    }
                    list.push(Section {
                        id: format!("s{rev}-{}", list.len() + 1),
                        title: String::new(),
                        level: level as u8,
                        line,
                        start,
                        end: text.len(),
                    });
                    heading = true;
                }
                depth += 1
            }
            Event::End(tag) => {
                depth -= 1;
                if matches!(tag, TagEnd::Heading(_)) {
                    heading = false
                }
            }
            Event::Text(s) | Event::Code(s) if heading => {
                list.last_mut().unwrap().title.push_str(&s)
            }
            Event::SoftBreak if heading => list.last_mut().unwrap().title.push(' '),
            _ => {}
        }
    }
    list
}

fn sections(db: &Connection, page: &Page) -> anyhow::Result<Vec<Section>> {
    let mut result = outline(&page.body, page.revision);
    if let Some(raw) = db.optional(
        "SELECT ids FROM section_map WHERE page=? AND revision=?",
        params![page.id, page.revision],
        |r| r.get::<String>(0),
    )? {
        let ids: Vec<String> = serde_json::from_str(&raw)?;
        anyhow::ensure!(
            ids.len() == result.len(),
            "Section map does not match revision"
        );
        for (s, id) in result.iter_mut().zip(ids) {
            s.id = id
        }
    }
    Ok(result)
}

pub fn has_section(db: &Connection, page: &Page, id: &str) -> Api<bool> {
    Ok(sections(db, page)?.iter().any(|s| s.id == id))
}

pub fn view(db: &Connection, page: Page) -> Api<View> {
    Ok(View {
        sections: sections(db, &page)?,
        page,
    })
}

// Full-page updates: keep exact blocks first, then matching headings, then
// unmatched positions on a rename. Scoped edits and restores use explicit IDs.
fn reconcile(old: &View, text: &str, next: &mut [Section]) {
    let mut used = HashSet::new();
    let mut matched = vec![false; next.len()];
    for exact in [true, false] {
        let mut pool = BTreeMap::<&str, VecDeque<usize>>::new();
        for (i, s) in old.sections.iter().enumerate() {
            if !used.contains(&i) {
                let key = if exact {
                    &old.page.body[s.start..s.end]
                } else {
                    &s.title
                };
                pool.entry(key).or_default().push_back(i);
            }
        }
        for (j, s) in next.iter_mut().enumerate() {
            if matched[j] {
                continue;
            }
            let key = if exact {
                &text[s.start..s.end]
            } else {
                &s.title
            };
            if let Some(i) = pool.get_mut(key).and_then(|v| v.pop_front()) {
                s.id.clone_from(&old.sections[i].id);
                used.insert(i);
                matched[j] = true;
            }
        }
    }
    if old.sections.len() == next.len() {
        for (i, s) in next.iter_mut().enumerate() {
            if !matched[i] && !used.contains(&i) {
                s.id.clone_from(&old.sections[i].id)
            }
        }
    }
}

fn record(db: &Connection, page: Page, sections: Vec<Section>, a: &Access) -> Api<Json<View>> {
    if !sections.is_empty() {
        let ids = sections.iter().map(|s| &s.id).collect::<Vec<_>>();
        db.execute(
            "INSERT INTO section_map(page,revision,ids) VALUES(?,?,?)",
            params![
                page.id,
                page.revision,
                serde_json::to_string(&ids).map_err(|_| Status::INTERNAL_SERVER_ERROR)?
            ],
        )?;
    }
    search::index(db, &page)?;
    access::audit(
        db,
        &a.login,
        "publish",
        &page.id,
        &page.revision.to_string(),
    )?;
    Ok(Json(View { page, sections }))
}

pub fn publish(db: &Connection, a: &Access, page: Page) -> Api<Json<View>> {
    let mut next = outline(&page.body, page.revision);
    if !next.is_empty() && page.revision > 1 {
        let old = store::version(db, &page.id, page.revision - 1)?.ok_or(Status::CONFLICT)?;
        reconcile(&view(db, old)?, &page.body, &mut next);
    }
    record(db, page, next, a)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Patch {
    pub base_revision: i64,
    pub body: String,
    pub stamp: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Restore {
    base_revision: i64,
    stamp: Option<String>,
}

fn current(db: &Connection, a: &Access, id: &str, base: i64, stamp: Option<&str>) -> Api<Page> {
    let tree = Tree::load(db)?;
    tree.check(a, id, true, true)?;
    tree.check_stamp(Some(id), "", stamp)?;
    let page = store::read(db, id)?.ok_or(Status::NOT_FOUND)?;
    if base != page.revision {
        return Err(Status::CONFLICT.into());
    }
    Ok(page)
}

fn rewrite(
    db: &crate::db::Transaction<'_>,
    a: &Access,
    source: View,
    base: i64,
) -> Api<Json<View>> {
    let p = source.page;
    let edit = store::Edit {
        base_revision: base,
        title: p.title,
        body: p.body,
        stamp: None,
        space_id: None,
        parent_id: None,
    };
    let saved = store::save(db, p.id, edit)?.ok_or(Status::CONFLICT)?;
    record(db, saved, source.sections, a)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    revision: Option<i64>,
}

pub async fn read_section(
    State(app): Ctx,
    h: HeaderMap,
    Path((id, sid)): Path<(String, String)>,
    axum::extract::Query(q): axum::extract::Query<Selection>,
) -> Api<Json<serde_json::Value>> {
    app.authorized(&h, move |db, a| {
        Tree::load(db)?.check(&a, &id, false, q.revision.is_some())?;
        let page = match q.revision {
            Some(n) => store::version(db, &id, n)?,
            None => store::read(db, &id)?,
        }
        .ok_or(Status::NOT_FOUND)?;
        let part = sections(db, &page)?
            .into_iter()
            .find(|s| s.id == sid)
            .ok_or(Status::NOT_FOUND)?;
        if a.role == "operator" {
            access::audit(db, &a.login, "read", &id, &page.revision.to_string())?;
        }
        Ok(Json(
            serde_json::json!({"page_id":page.id,"revision":page.revision,
            "section":part,"body":&page.body[part.start..part.end]}),
        ))
    })
    .await
}

pub async fn patch(
    State(app): Ctx,
    h: HeaderMap,
    Path((id, sid)): Path<(String, String)>,
    Json(change): Json<Patch>,
) -> Api<Json<View>> {
    app.authorized(&h, move |db, a| patch_section(db, &a, id, sid, change))
        .await
}
pub fn patch_section(
    db: &crate::db::Transaction<'_>,
    a: &Access,
    id: String,
    sid: String,
    change: Patch,
) -> Api<Json<View>> {
    let p = current(db, a, &id, change.base_revision, change.stamp.as_deref())?;
    let mut old = view(db, p)?;
    let idx = old
        .sections
        .iter()
        .position(|s| s.id == sid)
        .ok_or(Status::NOT_FOUND)?;
    let section = &old.sections[idx];
    if change.body.contains('\0') {
        return Err(Status::BAD_REQUEST.into());
    }
    let mut body = change.body;
    if section.end < old.page.body.len() && !body.ends_with('\n') {
        body.push('\n')
    }
    let after = section.start + body.len();
    old.page
        .body
        .replace_range(section.start..section.end, &body);
    if old.page.body.len() > 1024 * 1024 {
        return Err(Status::PAYLOAD_TOO_LARGE.into());
    }
    let mut next = outline(&old.page.body, change.base_revision + 1);
    // Reject new headings and fences that would swallow a following section.
    if next.len() != old.sections.len()
        || next[idx].start != section.start
        || next[idx].end != after
    {
        return Err(Status::BAD_REQUEST.into());
    }
    for (s, prev) in next.iter_mut().zip(old.sections) {
        s.id = prev.id
    }
    old.sections = next;
    rewrite(db, a, old, change.base_revision)
}

pub async fn restore(
    State(app): Ctx,
    h: HeaderMap,
    Path((id, rev)): Path<(String, i64)>,
    Json(change): Json<Restore>,
) -> Api<Json<View>> {
    app.authorized(&h, move |db, a| {
        current(db, &a, &id, change.base_revision, change.stamp.as_deref())?;
        let page = store::version(db, &id, rev)?.ok_or(Status::NOT_FOUND)?;
        let out = rewrite(db, &a, view(db, page)?, change.base_revision)?;
        access::audit(db, &a.login, "restore_revision", &id, &rev.to_string())?;
        Ok(out)
    })
    .await
}

pub fn valid_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

pub fn page_link(url: &str) -> Option<&str> {
    let parts = url
        .strip_prefix("#/page/")
        .or_else(|| url.strip_prefix("/#/page/"))?
        .split('/')
        .collect::<Vec<_>>();
    let rev = |s: &str| s.parse::<i64>().is_ok_and(|r| r > 0);
    let valid = match parts.as_slice() {
        [_] => true,
        [_, "section", key] => valid_id(key),
        [_, "v", n] => rev(n),
        [_, "v", n, "section", key] => rev(n) && valid_id(key),
        _ => false,
    };
    (valid && valid_id(parts[0])).then_some(parts[0])
}

// Only a root-level fenced block containing one local page ID is a card.
// Rendering and export never fetch URLs or execute instructions from Markdown.
pub fn cards(text: &str) -> Vec<(std::ops::Range<usize>, String)> {
    blocks(text, "sharilla-page")
}

pub fn blocks(text: &str, name: &str) -> Vec<(std::ops::Range<usize>, String)> {
    let mut refs = Vec::new();
    let mut depth = 0;
    let mut block = None;
    for (event, span) in markdown(text).into_offset_iter() {
        match event {
            Event::Start(tag) => {
                if depth == 0
                    && let Tag::CodeBlock(CodeBlockKind::Fenced(info)) = tag
                    && info.trim() == name
                {
                    block = Some((span, String::new()));
                }
                depth += 1;
            }
            Event::Text(s) => {
                if let Some((_, body)) = &mut block {
                    body.push_str(&s)
                }
            }
            Event::End(tag) => {
                depth -= 1;
                if matches!(tag, TagEnd::CodeBlock)
                    && let Some((range, body)) = block.take()
                    && valid_id(body.trim())
                {
                    refs.push((range, body.trim().to_owned()))
                }
            }
            _ => {}
        }
    }
    refs
}

pub fn portable(db: &Connection, a: &Access, tree: &Tree, text: &str) -> Api<String> {
    let mut output = String::new();
    let mut at = 0;
    let refs = cards(text);
    if refs.is_empty() {
        return Ok(text.to_owned());
    }
    let targets = refs
        .iter()
        .map(|(_, id)| id.as_str())
        .collect::<HashSet<_>>();
    let allowed = store::list(db)?
        .into_iter()
        .filter(|p| targets.contains(p.id.as_str()) && tree.check(a, &p.id, false, false).is_ok())
        .map(|p| (p.id.clone(), p))
        .collect::<BTreeMap<_, _>>();
    for (span, id) in refs {
        output.push_str(&text[at..span.start]);
        if let Some(page) = allowed.get(&id) {
            let label =
                page.title
                    .replace(['\n', '\r'], " ")
                    .chars()
                    .fold(String::new(), |mut s, c| {
                        if c.is_ascii_punctuation() {
                            s.push('\\')
                        }
                        s.push(c);
                        s
                    });
            output.push_str(&format!("[{label}](#/page/{id}) · v{}", page.revision))
        } else {
            output.push_str("Запись недоступна")
        }
        if text[..span.end].ends_with('\n') {
            output.push('\n')
        }
        at = span.end;
    }
    output.push_str(&text[at..]);
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn headings_have_utf8_boundaries_and_ignore_quotes_and_fences() {
        let text = "🚀\r\n\r\n> ## Цитата\r\n\r\n  ## **Один**\r\n~~~text\r\n## Два\r\n~~~\r\n\r\nФинал\r\n======\r\n";
        let parts = outline(text, 1);
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].line, 4);
        assert_eq!(parts[0].title, "Один");
        assert_eq!(parts[1].level, 1);
        assert_eq!(&text[parts[1].start..parts[1].end], "Финал\r\n======\r\n");
    }
    #[test]
    fn moves_and_insertions_keep_identical_sections_distinct() {
        let body = "## A\nFirst\n## A\nSecond\n";
        let old = View {
            page: Page {
                id: "p".into(),
                title: "test".into(),
                revision: 1,
                body: body.into(),
            },
            sections: outline(body, 1),
        };
        let next = "## Intro\n## A\nSecond\n## A\nFirst\n";
        let mut sections = outline(next, 2);
        reconcile(&old, next, &mut sections);
        assert_eq!(
            sections.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
            ["s2-1", "s1-2", "s1-1"]
        );
    }
    #[test]
    fn links_and_cards_are_local_only() {
        assert_eq!(page_link("#/page/abc/v/2/section/s1-2"), Some("abc"));
        assert_eq!(page_link("https://example.org/#/page/abc"), None);
        assert_eq!(page_link("#/page/abc/v/0"), None);
        assert!(cards("~~~sharilla-page\nhttps://example.org\n~~~").is_empty());
        assert!(cards("> ~~~sharilla-page\n> hidden\n> ~~~").is_empty());
        assert!(cards("~~~custom\nabc\n~~~").is_empty());
    }
}
