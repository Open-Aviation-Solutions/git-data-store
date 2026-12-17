// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A copy started on the device, with no repository (git-data-store#3).

use std::fs;
use std::path::Path;

use tempfile::tempdir;

use crate::testing::{digits, fetched, git, refresh, stopped_at, store, writes, Server, MAY_WRITE};
use crate::{forget_copy, Error, GitStore, Settings, Waiting};

const ALL: &str = "**";

/// The store with no repository in its settings.
fn on_device(root: &Path) -> GitStore {
    GitStore::new(
        root,
        Settings {
            repo_url: None,
            author_name: "Made Up".to_string(),
            author_email: "made-up@example.invalid".to_string(),
        },
    )
}

/// What is beside the copy, by name.
fn beside(root: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(root)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn is_no_repository<T: std::fmt::Debug>(answer: Result<T, Error>) {
    assert!(matches!(answer, Err(Error::NoRepository(_))), "{answer:?}");
}

#[test]
fn a_copy_started_here_takes_saves_and_reads_them_back() {
    let root = tempdir().unwrap();
    let store = on_device(root.path());
    assert!(!store.holds_repository());
    store.start().unwrap();
    // Started, with no commit: nothing to read yet.
    assert!(store.holds_repository() && !store.exists());
    assert!(store.read(ALL).unwrap().is_empty());
    assert!(store.list(ALL).unwrap().is_empty());
    assert_eq!(beside(root.path()), ["copy"]);

    let first = store
        .keep(
            None,
            &writes(&[("a/one.json", "{}")]),
            "First",
            "an act",
            None,
        )
        .unwrap();
    assert_eq!((first.not_sent, &first.save), (None, &first.commit));
    // A token is not used: there is nowhere to send it.
    let second = store
        .keep(
            Some(MAY_WRITE),
            &writes(&[("b.json", "[]")]),
            "Second",
            "",
            None,
        )
        .unwrap();
    assert_eq!(second.not_sent, None);
    let read = store.read(ALL).unwrap();
    let read: Vec<_> = read.iter().map(|file| (&*file.path, &*file.text)).collect();
    assert_eq!(read, [("a/one.json", "{}"), ("b.json", "[]")]);
    assert!(store.version().unwrap().ends_with("Second"));

    // The first save is the first commit, and the branch the one ref.
    let copy = root.path().join("copy");
    let roots = git(&copy, &["rev-list", "--max-parents=0", "HEAD"]);
    assert_eq!(roots, first.commit);
    let refs = git(
        &copy,
        &["for-each-ref", "--format=%(refname) %(objectname)"],
    );
    assert_eq!(refs, format!("refs/heads/main {}", second.commit));
    assert!(!git(&copy, &["config", "--list", "--local"]).contains("remote."));
    assert_eq!(git(&copy, &["fsck", "--strict", "--no-dangling"]), "");

    // Nothing waits, and nothing is kept beside it.
    assert_eq!(store.waiting().unwrap(), Waiting::default());
    assert!(store.start_again().unwrap().is_empty());
    assert!(store.sent_already(&first.save).is_err());
    let again = store.keep(
        None,
        &writes(&[("c.json", "")]),
        "Again",
        "",
        Some(&first.save),
    );
    assert!(again.is_err());
    assert_eq!(beside(root.path()), ["copy"]);

    // Starting again is done already, and changes nothing.
    store.start().unwrap();
    assert_eq!(store.read(ALL).unwrap().len(), 2);
}

#[test]
fn what_a_copy_started_here_saves_is_packed_now_and_then() {
    let root = tempdir().unwrap();
    let store = on_device(root.path());
    store.start().unwrap();
    let copy = root.path().join("copy");
    let packs = || fs::read_dir(copy.join("objects/pack")).unwrap().count();
    let mut saves = 0;
    while packs() == 0 {
        assert!(saves < crate::packing::LOOSE, "never packed");
        let save = writes(&[(&format!("a/b/c/{saves}.json"), &digits(500))]);
        store.keep(None, &save, "Save", "", None).unwrap();
        saves += 1;
    }
    let repo = crate::repository::Repository::open(&copy).unwrap();
    assert_eq!(repo.loose().iter().count(), 0);
    assert_eq!(git(&copy, &["fsck", "--strict", "--no-dangling"]), "");
    assert_eq!(store.read("a/b/c/*.json").unwrap().len(), saves);
}

/// Every call that would ask a server is `NoRepository`, with or without a
/// copy, and leaves what is here as it was.
#[test]
fn a_store_with_no_repository_asks_no_server() {
    let root = tempdir().unwrap();
    let store = on_device(root.path());
    is_no_repository(store.refresh(MAY_WRITE, &mut |_| {}));
    assert!(beside(root.path()).is_empty());

    store.start().unwrap();
    store
        .keep(None, &writes(&[("a.json", "{}")]), "Kept", "", None)
        .unwrap();
    let version = store.version().unwrap();
    is_no_repository(store.refresh(MAY_WRITE, &mut |_| {}));
    let accepted = store.refresh_if::<Error>(
        MAY_WRITE,
        |_| panic!("nothing was fetched to accept"),
        &mut |_| {},
    );
    is_no_repository(accepted);
    is_no_repository(store.apply(MAY_WRITE, &writes(&[("b.json", "{}")]), "Not"));
    is_no_repository(store.send(MAY_WRITE));
    is_no_repository(store.changed_elsewhere(MAY_WRITE));
    assert_eq!(store.version().unwrap(), version);
    assert_eq!(beside(root.path()), ["copy"]);
}

/// Connecting a repository is not a refresh: one never puts a repository's
/// copy in the place of one started here, and a store with no repository
/// takes no repository's copy for one started here.
#[test]
fn a_copy_started_here_and_a_repositorys_are_never_taken_for_each_other() {
    let server = Server::start();
    let head = server.head();
    let root = tempdir().unwrap();
    let here = on_device(root.path());
    here.start().unwrap();
    here.keep(None, &writes(&[("a.json", "{}")]), "Kept", "", None)
        .unwrap();
    let version = here.version().unwrap();

    let there = store(root.path(), &server.url());
    let refused = refresh(&there).unwrap_err();
    assert!(
        refused.why().contains("started on this device"),
        "{refused:?}"
    );
    let refused = there.refresh_if::<Error>(MAY_WRITE, |_| panic!("not asked"), &mut |_| {});
    assert!(refused.is_err());
    assert!(there.start().is_err());
    assert!(!there.holds_repository());
    assert!(there.read(ALL).is_err());
    assert!(there
        .keep(Some(MAY_WRITE), &writes(&[("b.json", "")]), "Not", "", None)
        .is_err());
    assert!(there.waiting().is_err());
    assert_eq!(here.version().unwrap(), version);
    assert_eq!(server.head(), head);
    assert_eq!(beside(root.path()), ["copy"]);

    // The other way round.
    let (there, root) = fetched(&server.url());
    let version = there.version().unwrap();
    let here = on_device(root.path());
    assert!(here.start().is_err());
    assert!(!here.holds_repository());
    assert!(here
        .read(ALL)
        .unwrap_err()
        .why()
        .contains("not one started here"));
    assert!(here
        .keep(None, &writes(&[("b.json", "")]), "Not", "", None)
        .is_err());
    assert!(here.waiting().is_err());
    is_no_repository(here.refresh(MAY_WRITE, &mut |_| {}));
    assert_eq!(there.version().unwrap(), version);
    assert_eq!(server.head(), head);

    // Nor started where a repository's saves are kept, with no copy.
    let root = tempdir().unwrap();
    fs::write(root.path().join("waiting.json"), "{}").unwrap();
    assert!(on_device(root.path()).start().is_err());
    assert_eq!(beside(root.path()), ["waiting.json"]);
}

#[test]
fn a_kill_during_start_leaves_no_copy() {
    let root = tempdir().unwrap();
    stopped_at("start: made apart", || on_device(root.path()).start());
    assert_eq!(beside(root.path()), ["candidate"]);
    // What the app does when it starts again.
    let store = on_device(root.path());
    assert!(!store.holds_repository());
    assert!(beside(root.path()).is_empty());
    store.start().unwrap();
    assert!(store.holds_repository());
}

#[test]
fn forgetting_removes_a_copy_started_here() {
    let root = tempdir().unwrap();
    let store = on_device(root.path());
    store.start().unwrap();
    store
        .keep(None, &writes(&[("a.json", "{}")]), "Kept", "", None)
        .unwrap();
    forget_copy(root.path()).unwrap();
    assert!(!store.holds_repository());
    assert!(beside(root.path()).is_empty());
    store.start().unwrap();
    assert!(store.read(ALL).unwrap().is_empty());
}
