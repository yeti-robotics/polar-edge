use super::*;
use std::sync::Arc;
pub fn library(dir: &Path, device: &str) -> Arc<Library> {
    let root = dir.join("workspace");
    std::fs::create_dir_all(&root).unwrap();
    let id = initialize(&root).unwrap();
    Arc::new(Library::open(&root, &id, &dir.join(device), device, device).unwrap())
}

use crate::{index::LogRow, logmeta::Source, robotmap::RobotMap};
use std::fs;

fn seed(lib: &Library) -> String {
    let name = "akit_26-04-11_21-50-36_nccmp_q80.wpilog";
    let path = lib.root.join(name);
    fs::write(&path, crate::robot::fake::demo_wpilog(4, 1)).unwrap();
    let id = sha256_file(&path).unwrap();
    lib.publish_manifest(Manifest {
        schema: 1,
        id: id.clone(),
        name: name.into(),
        path: name.into(),
        size: path.metadata().unwrap().len(),
        created_time: "2026-04-11T21:50:36Z".into(),
        meta: LogMeta::from_filename(name, None, Source::Robot),
        revisions: Default::default(),
    })
    .unwrap();
    id
}
fn draft(lib: &Library, id: &str) -> MetaEdit {
    let base = lib.index.log(id).unwrap().unwrap();
    MetaEdit {
        kind: base.kind.clone(),
        controller: base.controller.clone(),
        event: base.event.clone(),
        match_label: base.match_label.clone(),
        notes: base.notes.clone(),
        tags: base.tags.clone(),
        base,
    }
}
fn save(lib: &Library, edit: MetaEdit) -> LogRow {
    let row = lib.edit_meta(&edit.base.id.clone(), edit).unwrap();
    lib.flush().unwrap();
    row
}
fn records(lib: &Library) -> PathBuf {
    lib.root.join(".flash-freeze/records")
}
fn deliver(src: &Library, dst: &Library) {
    for e in fs::read_dir(records(src)).unwrap() {
        let e = e.unwrap();
        fs::copy(e.path(), records(dst).join(e.file_name())).unwrap();
    }
    dst.refresh().unwrap();
}
fn pair() -> (tempfile::TempDir, Arc<Library>, Arc<Library>, String) {
    let tmp = tempfile::tempdir().unwrap();
    let a = library(&tmp.path().join("a"), "A");
    let b = library(&tmp.path().join("b"), "B");
    let id = seed(&a);
    deliver(&a, &b);
    (tmp, a, b, id)
}
#[test]
fn concurrent_independent_changes_and_observed_removals() {
    let (_tmp, a, b, id) = pair();
    let mut x = draft(&a, &id);
    let mut y = draft(&b, &id);
    x.notes = "brownout".into();
    x.tags = vec!["Auto".into(), "intake".into()];
    y.tags = vec!["auto".into(), "vision".into()];
    y.event = Some("NEW".into());
    save(&a, x);
    save(&b, y);
    let mut remove = draft(&a, &id);
    remove.tags.remove(0);
    save(&a, remove);
    deliver(&a, &b);
    deliver(&b, &a);
    let row = draft(&a, &id).base;
    assert_eq!(row, draft(&b, &id).base);
    assert_eq!(row.tags, ["auto", "intake", "vision"]);
    assert_eq!(row.notes, "brownout");
    assert_eq!(row.event.as_deref(), Some("NEW"));
    assert!(a.conflicts().unwrap().is_empty());
    let mut remove = draft(&b, &id);
    remove.tags.clear();
    save(&b, remove);
    deliver(&b, &a);
    assert!(draft(&a, &id).tags.is_empty());
}
#[test]
fn conflicting_text_and_robot_names_require_all_heads() {
    let (_tmp, a, b, id) = pair();
    for (lib, name) in [(&a, "Hopper"), (&b, "Ice")] {
        let mut d = draft(lib, &id);
        d.notes = name.into();
        d.tags = vec!["auto".into()];
        save(lib, d);
        lib.save_robot_map(&Default::default(), &RobotMap::parse(&format!("ABC = {name}"))).unwrap();
        lib.flush().unwrap();
    }
    deliver(&a, &b);
    deliver(&b, &a);
    assert_eq!(draft(&a, &id).base, draft(&b, &id).base);
    assert_eq!(draft(&a, &id).tags, ["auto"]);
    assert_eq!(a.conflicts().unwrap().len(), 2);
    for c in a.conflicts().unwrap() {
        let rev = if c.entity == "robots" { a.robot_map().unwrap().revisions } else { draft(&a, &id).base.revisions };
        let parents = &rev[&c.field];
        assert_eq!(parents.len(), 2);
        assert!(a.resolve(&c.entity, &c.field, vec![parents[0].clone()], &parents[0]).is_err());
        a.resolve(&c.entity, &c.field, parents.clone(), &parents[0]).unwrap();
    }
    a.flush().unwrap();
    deliver(&a, &b);
    assert!(b.conflicts().unwrap().is_empty());
    assert_eq!(a.robot_map().unwrap().robots, b.robot_map().unwrap().robots);
    assert_eq!(draft(&a, &id).base, draft(&b, &id).base);
}
#[test]
fn reverse_delivery_missing_parents_duplicates_and_truncation() {
    let (_tmp, a, b, id) = pair();
    let mut d = draft(&a, &id);
    d.notes = "first".into();
    let first = save(&a, d).revisions["notes"][0].clone();
    let mut d = draft(&a, &id);
    d.notes = "last".into();
    let last = save(&a, d).revisions["notes"][0].clone();
    let child = format!("{last}.json");
    let parent = format!("{first}.json");
    fs::copy(records(&a).join(&child), records(&b).join(&child)).unwrap();
    fs::copy(records(&a).join(&child), records(&b).join(format!("{last} (copy).json"))).unwrap();
    fs::write(records(&b).join(&parent), b"{").unwrap();
    assert!(b.refresh().is_err());
    assert!(draft(&b, &id).notes.is_empty());
    fs::copy(records(&a).join(&parent), records(&b).join(&parent)).unwrap();
    assert_eq!(b.refresh().unwrap().upserted, 1);
    assert_eq!(draft(&b, &id).notes, "last");
    assert_eq!(b.refresh().unwrap().upserted, 0);
}
#[tokio::test]
async fn manifest_first_log_first_cache_corruption_and_missed_watch() {
    let (tmp, a, b, id) = pair();
    assert!(b.ensure_local(&id).await.is_err());
    let name = draft(&a, &id).base.name;
    let c = library(&tmp.path().join("c"), "C");
    fs::copy(a.root.join(&name), c.root.join(&name)).unwrap();
    c.refresh().unwrap();
    assert_eq!(c.index.log_count().unwrap(), 0);
    deliver(&a, &c);
    assert_eq!(c.index.log_count().unwrap(), 1);
    let path = c.ensure_local(&id).await.unwrap();
    assert_eq!(path.file_name().unwrap(), name.as_str());
    fs::write(&path, "bad cache").unwrap();
    assert_eq!(sha256_file(&c.ensure_local(&id).await.unwrap()).unwrap(), id);
    fs::write(b.root.join(&name), "bad log").unwrap();
    assert!(matches!(b.ensure_local(&id).await, Err(Error::Checksum(_))));
    fs::copy(a.root.join(name.clone()), b.root.join(name)).unwrap();
    assert!(b.ensure_local(&id).await.is_ok());
}
#[test]
fn offline_edits_survive_catalog_loss_and_reconnect() {
    let (tmp, a, b, id) = pair();
    let parked = tmp.path().join("parked");
    fs::rename(&a.root, &parked).unwrap();
    let mut edit = draft(&a, &id);
    edit.notes = "offline".into();
    a.edit_meta(&id, edit).unwrap();
    assert!(a.refresh().is_err());
    assert_eq!(a.pending().unwrap(), 1);
    let data = tmp.path().join("a/A");
    let root = a.root.clone();
    let key = a.root_id.clone();
    drop(a);
    fs::remove_file(data.join(&key).join("catalog.sqlite")).unwrap();
    let restored = Library::open(&root, &key, &data, "A", "A").unwrap();
    assert_eq!(draft(&restored, &id).notes, "offline");
    assert_eq!(restored.pending().unwrap(), 1);
    fs::rename(parked, root).unwrap();
    restored.refresh().unwrap();
    deliver(&restored, &b);
    assert_eq!(draft(&b, &id).notes, "offline");
    assert_eq!(restored.pending().unwrap(), 0);
}
#[test]
fn wrong_mount_and_path_traversal_are_rejected() {
    let (_tmp, a, _, id) = pair();
    let mut m = a.manifests(&id).unwrap().remove(0);
    for path in ["../x.wpilog", "/x.wpilog", "C:\\x.wpilog", "a/../../x.wpilog"] {
        m.path = path.into();
        assert!(a.publish_manifest(m.clone()).is_err());
    }
    fs::write(a.root.join(".flash-freeze/workspace-v1"), "a".repeat(64)).unwrap();
    assert!(a.refresh().is_err());
    assert!(a.log_dir("2026", &id).is_err());
}
#[cfg(unix)]
#[test]
fn read_only_folder_keeps_outbox() {
    use std::os::unix::fs::PermissionsExt;
    let (_tmp, a, b, id) = pair();
    let dir = records(&a);
    let mode = dir.metadata().unwrap().permissions();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
    let mut d = draft(&a, &id);
    d.notes = "waiting".into();
    a.edit_meta(&id, d).unwrap();
    let blocked = a.flush().is_err();
    fs::set_permissions(&dir, mode).unwrap();
    assert!(blocked);
    assert_eq!(a.pending().unwrap(), 1);
    a.refresh().unwrap();
    deliver(&a, &b);
    assert_eq!(draft(&b, &id).notes, "waiting");
}

#[cfg(unix)]
#[tokio::test]
async fn advantagescope_launcher_passes_verified_path_as_one_argument() {
    use std::os::unix::fs::PermissionsExt;
    let (tmp, a, _, id) = pair();
    let app = tmp.path().join("Scope test");
    fs::write(&app, "#!/bin/sh\n[ \"$#\" = 1 ] && printf %s \"$1\" > \"$0.result\"\n").unwrap();
    fs::set_permissions(&app, fs::Permissions::from_mode(0o700)).unwrap();
    let path = a.ensure_local(&id).await.unwrap();
    crate::app::advantagescope::launch(&app, &path).unwrap();
    for _ in 0..100 {
        if fs::read_to_string(app.with_extension("result")).is_ok_and(|s| s == path.to_string_lossy()) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("The launcher did not pass the verified path");
}

#[test]
fn incoming_revision_during_edit_is_not_an_implicit_parent() {
    let (tmp, a, b, id) = pair();
    let mut pending = draft(&b, &id);
    pending.notes = "local draft".into();
    let mut incoming = draft(&a, &id);
    incoming.notes = "other laptop".into();
    incoming.event = Some("OTHER".into());
    save(&a, incoming);
    deliver(&a, &b);
    save(&b, pending);
    assert_eq!(b.conflicts().unwrap().len(), 1);
    assert_eq!(draft(&b, &id).event.as_deref(), Some("OTHER"));
    let rebuilt = library(&tmp.path().join("b"), "fresh");
    rebuilt.refresh().unwrap();
    assert_eq!(rebuilt.conflicts().unwrap().len(), 1);
    assert_eq!(draft(&rebuilt, &id).base, draft(&b, &id).base);
}
