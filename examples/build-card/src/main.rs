//! Standalone sample. The local fixture owns its ACL and its durable inbox.
use sharilla_sdk::{Operation, Reply, Request, receive, serve};
use std::path::Path;
fn lookup(root: &Path, request: &Request) -> Option<Reply> {
    let id = match &request.operation {
        Operation::Card { object_id } => object_id.as_str(),
        Operation::Updated { .. } => "events",
    };
    let bytes = std::fs::read(root.join(format!("grant-{id}.json"))).ok()?;
    let record: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    if !record["readers"]
        .as_array()?
        .iter()
        .any(|name| name == &request.subject)
    {
        return None;
    }
    match request.operation {
        Operation::Updated { .. } => receive(&root.join("inbox"), request).ok(),
        Operation::Card { .. } => Some(Reply::Card {
            title: record["title"].as_str()?.into(),
            detail: record["status"].as_str()?.into(),
        }),
    }
}
#[tokio::main(flavor = "current_thread")]
async fn main() -> std::io::Result<()> {
    let root = std::env::current_dir()?;
    let token = std::env::var("BUILD_CARD_KEY").map_err(|_| std::io::ErrorKind::InvalidInput)?;
    serve("build".into(), token, 0, move |req| lookup(&root, req)).await
}
