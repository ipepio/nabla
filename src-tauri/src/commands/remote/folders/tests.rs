use super::*;

struct Tree(PathBuf);
impl Tree {
    fn new() -> Self {
        let mut bytes = [0; 12];
        getrandom::fill(&mut bytes).unwrap();
        let path = std::env::temp_dir().join(format!("nabla-folder-{bytes:x?}"));
        fs::create_dir(&path).unwrap();
        Self(path.canonicalize().unwrap())
    }
    fn roots(&self) -> [WorkspaceRoot; 1] {
        let path = self.0.join("Shared");
        fs::create_dir_all(path.join("Equipo/Informe")).unwrap();
        let mut root = WorkspaceRoot::select(path).unwrap();
        root.id = "allowed".into();
        [root]
    }
}
impl Drop for Tree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn picker_lists_directories_only_and_opens_an_existing_folder_once() {
    let tree = Tree::new();
    let roots = tree.roots();
    let root = &roots[0].path;
    fs::create_dir(root.join(".hidden")).unwrap();
    fs::write(root.join("private.txt"), "not a directory").unwrap();
    let top = folders(&roots, None, &[], 0).unwrap();
    assert_eq!(top["folders"], json!([{"id":"allowed","name":"Shared"}]));
    assert!(!top.to_string().contains(tree.0.to_str().unwrap()));
    assert_eq!(
        folders(&roots, Some("allowed"), &[], 0).unwrap()["folders"],
        json!([{"name":"Equipo"}])
    );
    let parts = ["Equipo".into(), "Informe".into()];
    let path = resolve(&roots, "allowed", &parts).unwrap();
    let db = Store::open(&tree.0.join("test.db")).unwrap();
    let ws = register(&db, &path).unwrap();
    assert_eq!(ws.name, "Informe");
    db.rename_workspace(ws.id, "Custom").unwrap();
    let existing = register(&db, &path).unwrap();
    assert_eq!((ws.id, "Custom"), (existing.id, existing.name.as_str()));
    assert_eq!(db.list_workspaces().unwrap().len(), 1);
    assert!(resolve(&roots, "wrong", &parts).is_err());
    assert!(resolve(&[], "allowed", &parts).is_err());
    assert!(folders(&roots, None, &parts, 0).is_err());
    for s in [
        "..",
        ".",
        "/tmp",
        "C:\\work",
        "a/b",
        "a\\b",
        ".hidden",
        "private.txt",
        "missing",
        "",
        "x\0y",
    ] {
        assert!(resolve(&roots, "allowed", &[s.into()]).is_err(), "{s}");
    }
    assert!(!root.join("missing").exists());
}

#[test]
fn moving_then_replacing_an_approved_root_needs_a_new_grant() {
    let tree = Tree::new();
    let roots = tree.roots();
    fs::rename(&roots[0].path, tree.0.join("old")).unwrap();
    fs::create_dir(&roots[0].path).unwrap();
    assert!(resolve(&roots, "allowed", &[]).is_err());
}

#[test]
fn registration_rechecks_the_folder_after_navigation() {
    let tree = Tree::new();
    let roots = tree.roots();
    let selected = resolve(&roots, "allowed", &["Equipo".into()]).unwrap();
    fs::rename(&selected.path, tree.0.join("old")).unwrap();
    fs::create_dir(&selected.path).unwrap();
    let db = Store::open(&tree.0.join("test.db")).unwrap();
    assert!(register(&db, &selected).is_err());
    assert!(db.list_workspaces().unwrap().is_empty());
}

#[cfg(unix)]
#[test]
fn picker_refuses_links_including_replaced_roots() {
    use std::os::unix::fs::symlink;
    let tree = Tree::new();
    let roots = tree.roots();
    let root = &roots[0].path;
    symlink(&tree.0, root.join("outside")).unwrap();
    symlink(root.join("Equipo"), root.join("inside")).unwrap();
    for name in ["outside", "inside"] {
        assert!(folders(&roots, Some("allowed"), &[name.into()], 0).is_err());
        assert!(resolve(&roots, "allowed", &[name.into()]).is_err());
    }
    assert_eq!(
        folders(&roots, Some("allowed"), &[], 0).unwrap()["folders"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    fs::rename(root, tree.0.join("old")).unwrap();
    symlink(&tree.0, root).unwrap();
    assert!(resolve(&roots, "allowed", &[]).is_err());
}

#[test]
fn picker_pages_names_and_caps_depth_and_work() {
    let tree = Tree::new();
    let roots = tree.roots();
    for index in 0..PAGE {
        fs::create_dir(roots[0].path.join(format!("{index:03}"))).unwrap();
    }
    let page = folders(&roots, Some("allowed"), &[], 0).unwrap();
    assert_eq!(page["nextOffset"], PAGE);
    assert_eq!(page["folders"].as_array().unwrap().len(), PAGE);
    assert_eq!(
        folders(&roots, Some("allowed"), &[], PAGE).unwrap()["folders"],
        json!([{"name":"Equipo"}])
    );
    assert!(folders(&roots, Some("allowed"), &[], MAX_ENTRIES).is_err());
    assert!(resolve(&roots, "allowed", &vec!["dir".into(); MAX_DEPTH + 1]).is_err());
}
