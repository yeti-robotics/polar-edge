//! Keeping the catalog current, copied from Permafrost and trimmed. The logs
//! root is one folder (anywhere in Drive), so its tree is listed breadth-first,
//! a few dozen folders per request, then Drive's change feed is followed and
//! only changes inside the tree are kept.

use std::collections::HashSet;

use crate::drive::{DriveApi, RemoteFile};
use crate::error::Result;
use crate::index::Index;
use crate::logmeta::PARSER_VERSION;

const PAGE_TOKEN: &str = "page_token";
/// Which feed `PAGE_TOKEN` belongs to ("drive:<id>" or "user"). A change token
/// from one feed is meaningless in the other, e.g. after the user is added to
/// or removed from the shared drive.
const PARSER_KEY: &str = "filename_parser";
const SCOPE_KEY: &str = "page_token_scope";
/// Folders per listing request (each adds a `'id' in parents` term to the query).
const FOLDERS_PER_QUERY: usize = 30;

fn scope_label(scope: Option<&str>) -> String {
    scope.map_or("user".to_string(), |d| format!("drive:{d}"))
}

#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct CrawlStats {
    pub upserted: usize,
    pub removed: usize,
    pub full: bool,
}

/// Everything inside `roots` (not the roots themselves), at any depth.
pub async fn list_tree<D: DriveApi>(drive: &D, scope: Option<&str>, roots: &[String]) -> Result<Vec<RemoteFile>> {
    let mut all = Vec::new();
    let mut frontier: Vec<String> = roots.to_vec();
    let mut seen: HashSet<String> = roots.iter().cloned().collect();
    while !frontier.is_empty() {
        let mut next = Vec::new();
        for chunk in frontier.chunks(FOLDERS_PER_QUERY) {
            let mut page_token: Option<String> = None;
            loop {
                let page = drive.list_children(scope, chunk, page_token.as_deref()).await?;
                for f in page.files {
                    // Guards against shortcuts or odd structures looping forever.
                    if f.is_folder() && seen.insert(f.id.clone()) {
                        next.push(f.id.clone());
                    }
                    all.push(f);
                }
                match page.next_page_token {
                    Some(t) => page_token = Some(t),
                    None => break,
                }
            }
        }
        frontier = next;
    }
    Ok(all)
}

/// Full rebuild of the catalog for the logs folder.
pub async fn full_crawl<D: DriveApi>(drive: &D, index: &Index, scope: Option<&str>, root_id: &str) -> Result<CrawlStats> {
    // Take the change token *before* listing so nothing between the two is missed.
    let token = drive.start_page_token(scope).await?;
    let all = list_tree(drive, scope, &[root_id.to_string()]).await?;
    index.clear_remote()?;
    index.apply_remote(&all, &[])?;
    index.set_meta(SCOPE_KEY, &scope_label(scope))?;
    index.set_meta(PAGE_TOKEN, &token)?;
    index.set_meta(PARSER_KEY, PARSER_VERSION)?;
    Ok(CrawlStats { upserted: all.len(), removed: 0, full: true })
}

/// Apply everything that changed inside the logs folder since the last poll.
pub async fn poll_changes<D: DriveApi>(drive: &D, index: &Index, scope: Option<&str>, root_id: &str) -> Result<CrawlStats> {
    let same_feed = index.meta(SCOPE_KEY)?.as_deref() == Some(scope_label(scope).as_str());
    // A catalog tagged by an older filename parser is rebuilt once.
    let current_parser = index.meta(PARSER_KEY)?.as_deref() == Some(PARSER_VERSION);
    let token = index.meta(PAGE_TOKEN)?.filter(|_| same_feed && current_parser);
    let Some(mut token) = token else {
        return full_crawl(drive, index, scope, root_id).await;
    };
    let mut stats = CrawlStats::default();
    loop {
        let page = drive.list_changes(scope, &token).await?;
        let (mut upserts, removals, new_folders) = filter_changes(index, root_id, page.changes)?;

        // A folder that just appeared in the tree (dragged in from elsewhere)
        // brings its contents, and Drive sends no change events for those.
        if !new_folders.is_empty() {
            let known: HashSet<String> = upserts.iter().map(|f| f.id.clone()).collect();
            for f in list_tree(drive, scope, &new_folders).await? {
                if !known.contains(&f.id) {
                    upserts.push(f);
                }
            }
        }

        stats.upserted += upserts.len();
        stats.removed += removals.len();
        index.apply_remote(&upserts, &removals)?;

        if let Some(next) = page.next_page_token {
            token = next;
            index.set_meta(PAGE_TOKEN, &token)?;
            continue;
        }
        if let Some(new_start) = page.new_start_page_token {
            index.set_meta(PAGE_TOKEN, &new_start)?;
        }
        return Ok(stats);
    }
}

/// Keep only changes that belong to the logs tree.
///
/// Returns (items to store, ids to drop, folders newly inside the tree). A
/// change belongs if its parent is the root or a known folder; a page can list
/// a child before its new parent folder, so this repeats until nothing more
/// joins. Known items that were trashed or moved out of the tree are dropped.
fn filter_changes(index: &Index, root_id: &str, changes: Vec<crate::drive::Change>) -> Result<(Vec<RemoteFile>, Vec<String>, Vec<String>)> {
    let edges = index.tree_edges()?;
    let known: HashSet<String> = edges.iter().map(|e| e.0.clone()).collect();
    let mut in_tree: HashSet<String> = edges.iter().filter(|e| e.2).map(|e| e.0.clone()).collect();
    in_tree.insert(root_id.to_string());

    let mut candidates: Vec<RemoteFile> = Vec::new();
    let mut removals: HashSet<String> = HashSet::new();
    for c in changes {
        match c.file {
            Some(f) if !c.removed && !f.trashed => candidates.push(f),
            _ => {
                if known.contains(&c.file_id) {
                    removals.insert(c.file_id);
                }
            }
        }
    }

    let mut accepted: Vec<RemoteFile> = Vec::new();
    loop {
        let before = accepted.len();
        candidates.retain(|f| {
            if f.parent.as_ref().is_some_and(|p| in_tree.contains(p)) {
                if f.is_folder() {
                    in_tree.insert(f.id.clone());
                }
                accepted.push(f.clone());
                false
            } else {
                true
            }
        });
        if accepted.len() == before {
            break;
        }
    }
    // What's left isn't in the tree. If we knew it, it was moved out.
    for f in candidates {
        if known.contains(&f.id) {
            removals.insert(f.id);
        }
    }

    let new_folders = accepted.iter().filter(|f| f.is_folder() && !known.contains(&f.id)).map(|f| f.id.clone()).collect();
    // A moved-out folder takes its children with it; drop those we know of.
    let mut removals: Vec<String> = removals.into_iter().collect();
    let accepted_ids: HashSet<&str> = accepted.iter().map(|f| f.id.as_str()).collect();
    let drop_children = descendants_of(&edges, &removals);
    removals.extend(drop_children.into_iter().filter(|id| !accepted_ids.contains(id.as_str())));
    removals.sort();
    removals.dedup();
    Ok((accepted, removals, new_folders))
}

/// Known items inside any of `folders`, at any depth.
fn descendants_of(edges: &[(String, Option<String>, bool)], folders: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut frontier: HashSet<&str> = folders.iter().map(String::as_str).collect();
    while !frontier.is_empty() {
        let next: Vec<&(String, Option<String>, bool)> =
            edges.iter().filter(|e| e.1.as_deref().is_some_and(|p| frontier.contains(p))).collect();
        out.extend(next.iter().map(|e| e.0.clone()));
        frontier = next.iter().filter(|e| e.2).map(|e| e.0.as_str()).collect();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drive::fake::FakeDrive;
    use crate::drive::MetadataPatch;
    use std::collections::BTreeMap;

    fn log(drive: &FakeDrive, parent: &str, name: &str) -> String {
        drive.seed_file(parent, name, name.as_bytes(), BTreeMap::new(), None)
    }

    #[tokio::test]
    async fn crawls_then_polls_incrementally() {
        let drive = FakeDrive::new("a@team.org");
        drive.set_page_size(2); // exercise pagination
        let root = drive.drive_id.clone();
        let y26 = drive.seed_folder(&root, "2026");
        let a = log(&drive, &y26, "FRC_20260321_141503_NCWAK_Q12.wpilog");
        log(&drive, &y26, "FRC_20260321_150000_NCWAK_Q13.wpilog");
        log(&drive, &y26, "FRC_20260315_183012.wpilog");

        let ix = Index::in_memory().unwrap();
        let s = full_crawl(&drive, &ix, None, &root).await.unwrap();
        assert_eq!(s.upserted, 4, "all pages and levels read");
        assert_eq!(ix.log_count().unwrap(), 3);

        drive.update_metadata(&a, MetadataPatch::default().set("ffTags", "brownout")).await.unwrap();
        let new = log(&drive, &y26, "FRC_20260322_101010_NCWAK_E1.wpilog");
        let s = poll_changes(&drive, &ix, None, &root).await.unwrap();
        assert_eq!(s.upserted, 2);
        assert!(ix.log(&new).unwrap().is_some());
        assert_eq!(ix.log(&a).unwrap().unwrap().tags, ["brownout"], "a teammate's tag edit arrives");

        drive.trash_file(&a).await.unwrap();
        let s = poll_changes(&drive, &ix, None, &root).await.unwrap();
        assert_eq!(s.removed, 1);
        assert!(ix.log(&a).unwrap().is_none(), "trashed logs leave the catalog");
        let s = poll_changes(&drive, &ix, None, &root).await.unwrap();
        assert_eq!((s.upserted, s.removed), (0, 0), "nothing new");
    }

    #[tokio::test]
    async fn only_the_chosen_folder_is_indexed() {
        let drive = FakeDrive::new("a@team.org");
        let top = drive.drive_id.clone();
        let logs = drive.seed_folder(&top, "Robot Logs");
        let y = drive.seed_folder(&logs, "2026");
        log(&drive, &y, "FRC_20260315_183012.wpilog");
        let other = drive.seed_folder(&top, "CAD");
        log(&drive, &other, "FRC_20260101_000000.wpilog");

        let ix = Index::in_memory().unwrap();
        full_crawl(&drive, &ix, None, &logs).await.unwrap();
        assert_eq!(ix.log_count().unwrap(), 1);
        log(&drive, &other, "FRC_20260102_000000.wpilog");
        let inside = log(&drive, &y, "FRC_20260316_000000.wpilog");
        poll_changes(&drive, &ix, None, &logs).await.unwrap();
        assert_eq!(ix.log_count().unwrap(), 2);
        assert!(ix.log(&inside).unwrap().is_some());
    }

    #[tokio::test]
    async fn rebuilds_when_the_feed_scope_changes() {
        let drive = FakeDrive::new("a@team.org");
        let root = drive.drive_id.clone();
        log(&drive, &root, "FRC_20260315_183012.wpilog");
        let ix = Index::in_memory().unwrap();
        full_crawl(&drive, &ix, None, &root).await.unwrap();
        assert!(!poll_changes(&drive, &ix, None, &root).await.unwrap().full);
        assert!(poll_changes(&drive, &ix, Some("shared-drive"), &root).await.unwrap().full, "new scope, full crawl");
        assert!(!poll_changes(&drive, &ix, Some("shared-drive"), &root).await.unwrap().full);
    }

    #[tokio::test]
    async fn drive_errors_surface_and_the_next_poll_recovers() {
        let drive = FakeDrive::new("a@team.org");
        let root = drive.drive_id.clone();
        let ix = Index::in_memory().unwrap();
        full_crawl(&drive, &ix, None, &root).await.unwrap();
        log(&drive, &root, "FRC_20260315_183012.wpilog");
        drive.fail_next_requests(1);
        assert!(poll_changes(&drive, &ix, None, &root).await.is_err());
        assert_eq!(ix.log_count().unwrap(), 0, "a failed poll changes nothing");
        poll_changes(&drive, &ix, None, &root).await.unwrap();
        assert_eq!(ix.log_count().unwrap(), 1, "the change is not lost");
    }
}
