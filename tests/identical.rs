//! Compares the output with that of subfont 7.2.1, byte for byte.
//!
//! `fixture/expected` is `fixture/input` after running, for each page in order,
//! `subfont <page> --in-place --root .`. Don't regenerate it with subfontrs.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs, process};

fn files(root: &Path, dir: &Path, found: &mut BTreeMap<PathBuf, Vec<u8>>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files(root, &path, found);
        } else {
            let content = fs::read(&path).unwrap();
            found.insert(path.strip_prefix(root).unwrap().to_path_buf(), content);
        }
    }
}

fn tree(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    files(root, root, &mut found);
    found
}

#[test]
fn matches_subfont() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixture");
    let root = env::temp_dir().join(format!("subfontrs-test-{}", process::id()));
    for (path, content) in tree(&fixture.join("input")) {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    let status = Command::new(env!("CARGO_BIN_EXE_subfontrs"))
        .arg(&root)
        .args([root.join("first.html"), root.join("second.html")])
        .status()
        .unwrap();
    let actual = tree(&root);
    fs::remove_dir_all(&root).unwrap();
    assert!(status.success());

    let expected = tree(&fixture.join("expected"));
    assert_eq!(
        actual.keys().collect::<Vec<_>>(),
        expected.keys().collect::<Vec<_>>()
    );
    for (path, content) in expected {
        assert!(actual[&path] == content, "{} differs", path.display());
    }
}
