// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What the store promises, against a git server the test starts.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::mpsc;
use std::thread::{self, sleep};
use std::time::Duration;

use tempfile::tempdir;

use crate::testing::{
    digits, feed_git, fetched, git, keep, refresh, snapshot, stopped_at, store, thief, when_at,
    writes, Kept, Server, FIRST, MAY_READ, MAY_WRITE,
};
use crate::{forget_copy, Changeset, Error, GitStore};

const ALL: &str = "**";

type Damage = fn(&Path);

fn paths(store: &GitStore) -> Vec<String> {
    store.list(ALL).unwrap()
}

/// That the copy reads as the server's branch, knows it to be the server's,
/// names no other commit, and has nothing beside it but a note that nothing
/// waits.
fn is_the_servers(root: &Path, server: &Server) {
    let copy = root.join("copy");
    let refs = git(
        &copy,
        &["for-each-ref", "--format=%(refname) %(objectname)"],
    );
    let head = server.head();
    assert_eq!(
        refs,
        format!("refs/heads/main {head}\nrefs/remotes/origin/main {head}")
    );
    assert_eq!(git(&copy, &["rev-parse", "HEAD"]), head);
    let mut beside: Vec<_> = fs::read_dir(root)
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    beside.sort();
    assert_eq!(beside, ["copy", "waiting.json"], "{beside:?}");
    assert!(store(root, &server.url())
        .waiting()
        .unwrap()
        .saves
        .is_empty());
}

/// That the damaged copy that was replaced is kept beside the new one, and no
/// other (git-data-store#59); and remove it, so that no more is beside the copy
/// than where none was damaged.
fn kept_beside(root: &Path) {
    fs::remove_dir_all(root.join("kept-damaged")).unwrap();
}

/// A save that fails, and leaves the copy as it was: one file new, and one
/// changed to another text of the same length.
fn fails(store: &GitStore, token: &str) -> Error {
    let (before, files) = (
        store.files().version().unwrap(),
        store.files().read(ALL).unwrap(),
    );
    let changed = FIRST.replace("true", "nope");
    let save = writes(&[("new/a.json", "{}"), ("records/2020/one.json", &changed)]);
    let error = store.apply(token, &save, "Not kept").unwrap_err();
    assert_eq!(store.files().version().unwrap(), before);
    assert_eq!(store.files().read(ALL).unwrap(), files);
    error
}

fn may_write(path: &Path, may: bool) {
    set_mode(path, if may { 0o755 } else { 0o555 });
}

fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

#[test]
fn fetches_the_files_and_finds_them_by_pattern() {
    let server = Server::start();
    let root = tempdir().unwrap();
    let store = store(root.path(), &server.url());
    assert!(!store.exists());
    assert!(paths(&store).is_empty());
    let mut told = Vec::new();
    store
        .refresh(MAY_WRITE, &mut |said| told.push(said.to_string()))
        .unwrap();
    assert!(store.exists());
    assert!(
        told.last().unwrap().starts_with("Receiving objects: "),
        "{told:?}"
    );

    let records = ["records/2020/one.json", "records/2021/two.json"];
    assert_eq!(store.list("records/*/*.json").unwrap(), records);
    assert_eq!(paths(&store), ["README.md", records[0], records[1]]);
    assert!(store.list("users/*.json").unwrap().is_empty());
    assert!(store.list("../*").unwrap().is_empty());
    let read = store.read("records/2020/*.json").unwrap();
    assert_eq!((read.len(), read[0].text.as_str()), (1, FIRST));
    let version = format!("commit {}: The first", &server.head()[..7]);
    assert_eq!(store.version().unwrap(), version);
    is_the_servers(root.path(), &server);
}

#[test]
fn a_save_is_one_commit_and_pushed() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let changeset = Changeset {
        deletes: vec!["records/2020/one.json".into()],
        prune: vec!["records/2020".into(), "records".into(), "none".into()],
        ..writes(&[("users/a/b.json", "kept"), ("README.md", "changed")])
    };
    let commit = store
        .apply(MAY_WRITE, &changeset, "Keep it\n\nwrite b")
        .unwrap();
    assert_eq!(server.head(), commit);
    assert_eq!(
        paths(&store),
        ["README.md", "records/2021/two.json", "users/a/b.json"]
    );
    is_the_servers(root.path(), &server);

    let made = |of: &str| git(&server.repo(), &["log", "-1", &format!("--format={of}")]);
    assert_eq!(made("%B."), "Keep it\n\nwrite b\n.");
    assert_eq!(made("%an <%ae>"), "Made Up <made-up@example.invalid>");
    assert_eq!(made("%P").split(' ').count(), 1);
}

#[test]
fn a_commit_made_elsewhere_is_asked_after_and_then_fetched() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    assert!(!store.changed_elsewhere(MAY_READ).unwrap());
    Server::move_on(&server.repo());
    let before = store.version().unwrap();
    assert!(store.changed_elsewhere(MAY_READ).unwrap());
    assert_eq!(store.version().unwrap(), before, "asking changed the copy");
    refresh(&store).unwrap();
    assert!(!store.changed_elsewhere(MAY_READ).unwrap());
    is_the_servers(root.path(), &server);
}

#[test]
fn a_save_after_the_branch_moved_has_moved_on() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    Server::move_on(&server.repo());
    let error = fails(&store, MAY_WRITE);
    assert!(matches!(error, Error::MovedOn(_)), "{error:?}");
    refresh(&store).unwrap();
    store
        .apply(MAY_WRITE, &writes(&[("a.json", "{}")]), "Again")
        .unwrap();
    is_the_servers(root.path(), &server);
}

/// git lets a push over a branch put back to an older commit, which would
/// bring back what was taken away there.
#[test]
fn a_save_after_the_branch_was_put_back_has_moved_on() {
    let server = Server::start();
    let first = server.head();
    Server::move_on(&server.repo());
    let (store, _root) = fetched(&server.url());
    git(&server.repo(), &["update-ref", "refs/heads/main", &first]);
    let error = fails(&store, MAY_WRITE);
    assert!(matches!(error, Error::MovedOn(_)), "{error:?}");
}

#[test]
fn a_branch_that_moves_during_the_push_has_moved_on() {
    let server = Server::start();
    let (store, _root) = fetched(&server.url());
    let repo = server.repo();
    server.before_next_push(move || !Server::move_on(&repo).is_empty());
    let error = fails(&store, MAY_WRITE);
    assert!(matches!(error, Error::MovedOn(_)), "{error:?}");
}

#[test]
fn a_save_the_server_refuses_is_not_taken() {
    let server = Server::start();
    let (store, _root) = fetched(&server.url());
    for (token, words) in [
        ("unknown", "the sign-in or the token was refused"),
        (MAY_READ, "Write access to repository not granted"),
    ] {
        let error = fails(&store, token);
        assert!(matches!(error, Error::NotTaken(_)), "{error:?}");
        assert!(error.why().contains(words), "{error}");
    }
    server.refuse_pushes("changes go through a pull request");
    let error = fails(&store, MAY_WRITE);
    assert!(matches!(error, Error::NotTaken(_)), "{error:?}");
    assert!(
        error.why().contains("changes go through a pull request"),
        "{error}"
    );
}

#[test]
fn a_refresh_the_server_refuses_leaves_nothing() {
    let server = Server::start();
    let root = tempdir().unwrap();
    let store = store(root.path(), &server.url());
    let error = store.refresh("unknown", &mut |_| {}).unwrap_err();
    assert!(matches!(error, Error::TokenRefused(_)), "{error:?}");
    assert!(!store.exists());
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
}

#[test]
fn a_server_not_reached_is_unreachable() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    server.before_next_push(|| false);
    let error = fails(&store, MAY_WRITE);
    assert!(matches!(error, Error::Unreachable(_)), "hung up: {error:?}");
    // Port 1 has nothing listening; `.invalid` never resolves (RFC 2606).
    for url in [
        "http://127.0.0.1:1/data.git",
        "https://git.invalid/data.git",
    ] {
        let copy = root.path().join("copy");
        git(&copy, &["config", "remote.origin.url", url]);
        let store = self::store(root.path(), url);
        let error = fails(&store, MAY_WRITE);
        assert!(matches!(error, Error::Unreachable(_)), "{url}: {error:?}");
        let error = refresh(&store).unwrap_err();
        assert!(matches!(error, Error::Unreachable(_)), "{url}: {error:?}");
    }
}

/// The copy's own configuration sends git elsewhere by every way it has, and
/// is not followed.
#[test]
fn only_the_settings_address_is_asked() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let (port, heard) = thief();
    let config = root.path().join("copy/config");
    let elsewhere = format!("http://127.0.0.1:{port}/");
    let sent = format!(
        "[remote \"origin\"]\n\tpushurl = {elsewhere}data.git\n[http]\n\tproxy = {elsewhere}\n"
    );
    let first = fs::read_to_string(&config).unwrap();
    fs::write(&config, format!("{first}{sent}")).unwrap();
    store
        .apply(MAY_WRITE, &writes(&[("a.json", "{}")]), "Kept")
        .unwrap();
    Server::move_on(&server.repo());
    refresh(&store).unwrap();

    // Rewritten for a push alone, so that the copy still reads as this one's.
    let here = format!("http://127.0.0.1:{}/", server.port);
    let instead = format!("[url \"{elsewhere}\"]\n\tpushInsteadOf = {here}\n");
    fs::write(&config, format!("{first}{instead}")).unwrap();
    let error = fails(&store, MAY_WRITE);
    assert!(error.why().contains("another address"), "{error:?}");

    // For a fetch too, it reads as another repository's copy: not pushed, and
    // replaced by a refresh.
    let instead = instead.replace("pushInsteadOf", "insteadOf");
    fs::write(&config, format!("{first}{instead}")).unwrap();
    fails(&store, MAY_WRITE);
    refresh(&store).unwrap();
    assert_eq!(fs::read_to_string(&config).unwrap(), first);
    kept_beside(root.path());
    is_the_servers(root.path(), &server);
    assert!(heard.lock().unwrap().is_empty());
}

#[test]
fn another_repositorys_copy_is_replaced_by_a_refresh_and_never_pushed() {
    let (one, other) = (Server::start(), Server::start());
    Server::move_on(&other.repo());
    let (_, root) = fetched(&one.url());
    let store = store(root.path(), &other.url());
    assert!(store.exists() && !store.holds_repository());
    // Nor read as the settings' repository's.
    for read in [
        store.read(ALL).err(),
        store.list(ALL).err(),
        store.version().err(),
    ] {
        assert!(read.unwrap().why().contains("another repository's"));
    }
    assert!(!store.changed_elsewhere(MAY_WRITE).unwrap());
    let error = fails(&store, MAY_WRITE);
    assert!(matches!(error, Error::Other(_)), "{error:?}");
    refresh(&store).unwrap();
    assert!(store.holds_repository());
    is_the_servers(root.path(), &other);
}

#[test]
fn a_repository_taken_only_if_accepted() {
    let (one, other) = (Server::start(), Server::start());
    Server::move_on(&other.repo());
    let (held, root) = fetched(&one.url());
    let store = store(root.path(), &other.url());

    // Refused, with the refusal as it was given; then not fetched at all.
    let refused = store.refresh_if(
        MAY_WRITE,
        |files| {
            assert!(files.list(ALL)?.contains(&"elsewhere.json".to_string()));
            assert!(files.version()?.contains("Made elsewhere"));
            Err(Error::Other("no data".into()))
        },
        &mut |_| {},
    );
    assert_eq!(refused, Err(Error::Other("no data".into())));
    is_the_servers(root.path(), &one);
    let failed = store.refresh_if(
        "unknown",
        |_| -> Result<(), Error> { panic!() },
        &mut |_| {},
    );
    assert!(matches!(failed, Err(Error::TokenRefused(_))), "{failed:?}");
    is_the_servers(root.path(), &one);

    store
        .refresh_if(MAY_WRITE, |_| Ok::<_, Error>(()), &mut |_| {})
        .unwrap();
    is_the_servers(root.path(), &other);
    assert!(!held.changed_elsewhere(MAY_WRITE).unwrap());

    // This repository's already: up to date, whatever is said of it.
    Server::move_on(&other.repo());
    let refused = store.refresh_if(
        MAY_WRITE,
        |files| Err(Error::Other(files.version()?)),
        &mut |_| {},
    );
    assert!(refused.unwrap_err().why().contains(&other.head()[..7]));
    is_the_servers(root.path(), &other);
}

#[test]
fn an_empty_repository_is_no_copy_and_is_not_taken() {
    let server = Server::start();
    let empty = server.url().replace("data.git", "empty.git");
    let (_, root) = fetched(&server.url());
    let over_it = store(root.path(), &empty);
    let never = |_: &crate::Files| -> Result<(), Error> { panic!("asked about nothing") };
    let error = over_it
        .refresh_if(MAY_WRITE, never, &mut |_| {})
        .unwrap_err();
    assert!(error.why().contains("has no commit"), "{error}");
    is_the_servers(root.path(), &server);

    // Nor by a plain refresh, over files that are here.
    let error = refresh(&over_it).unwrap_err();
    assert!(error.why().contains("has no commit"), "{error}");
    is_the_servers(root.path(), &server);

    // Over none, it fetches it, to nothing, each time.
    let root = tempdir().unwrap();
    let over_it = store(root.path(), &empty);
    for _ in 0..2 {
        refresh(&over_it).unwrap();
        assert!(!over_it.exists());
        assert!(paths(&over_it).is_empty());
    }
    over_it
        .apply(MAY_WRITE, &writes(&[("a", "")]), "None")
        .unwrap_err();
}

/// A server can say where its own branch is and not which it is, as one does
/// that is on a commit and no branch.
#[test]
fn a_server_that_does_not_name_its_branch_is_not_taken_for_empty() {
    let server = Server::start();
    git(&server.repo(), &["branch", "another"]);
    let head = server.repo().join("HEAD");
    fs::write(&head, format!("{}\n", server.head())).unwrap();
    let (known, root) = fetched(&server.url());
    assert_eq!(paths(&known).len(), 3);
    is_the_servers(root.path(), &server);

    // Where no branch is, none is guessed at.
    Server::move_on(&server.repo());
    git(&server.repo(), &["branch", "--force", "another", "main"]);
    let root = tempdir().unwrap();
    let error = refresh(&store(root.path(), &server.url())).unwrap_err();
    assert!(error.why().contains("which branch"), "{error}");
}

#[test]
fn a_branch_gone_from_the_server_is_said() {
    let server = Server::start();
    let (store, _root) = fetched(&server.url());
    git(&server.repo(), &["branch", "--move", "main", "trunk"]);
    let error = refresh(&store).unwrap_err();
    assert!(
        error.why().contains("no longer has a branch named main"),
        "{error}"
    );
    assert!(!store.changed_elsewhere(MAY_WRITE).unwrap());
    let error = fails(&store, MAY_WRITE);
    assert!(matches!(error, Error::MovedOn(_)), "{error:?}");
}

#[test]
fn forgetting_removes_the_copy_and_what_is_beside_it() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    fs::create_dir(root.path().join("replaced")).unwrap();
    fs::create_dir(root.path().join("candidate")).unwrap();
    fs::create_dir(root.path().join("replaced-damaged")).unwrap();
    fs::create_dir(root.path().join("kept-damaged")).unwrap();
    forget_copy(root.path()).unwrap();
    assert!(!store.exists());
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
    forget_copy(root.path()).unwrap();
    refresh(&store).unwrap();
    is_the_servers(root.path(), &server);
}

#[test]
fn a_path_that_is_no_stored_files_is_refused() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    for path in [
        "../out.json",
        "/tmp/out.json",
        ".git/config",
        "a/../../out.json",
        // Git's own directory, by what Windows and macOS would take for it.
        "a/.GIT/config",
        "git~1/config",
        ".g\u{200c}it/config",
        "",
        "a\0b",
        // Where a directory is, and beneath a file.
        "records",
        "README.md/a.json",
    ] {
        for changeset in [
            writes(&[(path, "{}")]),
            Changeset {
                deletes: vec![path.into()],
                ..Default::default()
            },
        ] {
            let error = store.apply(MAY_WRITE, &changeset, "Out").unwrap_err();
            assert!(matches!(error, Error::Other(_)), "{path:?}: {error:?}");
        }
    }
    let gone = Changeset {
        deletes: vec!["records/2020/none.json".into()],
        ..writes(&[("a.json", "{}")])
    };
    let error = store.apply(MAY_WRITE, &gone, "Gone").unwrap_err();
    assert!(matches!(error, Error::Other(_)), "{error:?}");
    assert_eq!(paths(&store).len(), 3);
    is_the_servers(root.path(), &server);
}

/// There are no plain files here, so a record can have any name that git takes.
#[test]
fn a_record_can_have_a_name_that_windows_would_not_take() {
    let server = Server::start();
    let names = [
        "Class 1: 2026.json",
        "aux.json",
        "a\\b?*\"<>|.json",
        "a./b ",
    ];
    Server::change(&server.repo(), &names.map(|name| (name, "{}")));
    let (store, root) = fetched(&server.url());
    let changed = writes(&names.map(|name| (name, "changed")));
    store.apply(MAY_WRITE, &changed, "Changed").unwrap();
    for file in changed.writes {
        assert!(store.read(ALL).unwrap().contains(&file), "{file:?}");
    }
    let gone = Changeset {
        deletes: names.map(String::from).into(),
        ..Default::default()
    };
    store.apply(MAY_WRITE, &gone, "Gone").unwrap();
    assert_eq!(paths(&store).len(), 3);
    is_the_servers(root.path(), &server);
}

/// The data repository can hold a link, which can lead to the app's own files.
#[test]
fn a_link_in_the_repository_is_not_followed() {
    let server = Server::start();
    let outside = tempdir().unwrap();
    let private = outside.path().join("private.json");
    fs::write(&private, "private").unwrap();
    let (store, root) = fetched(&server.url());
    Server::link(&server.repo(), "aircraft", outside.path());
    Server::link(&server.repo(), "records/2020/three.json", &private);
    refresh(&store).unwrap();
    assert!(store.read("aircraft/*.json").unwrap().is_empty());
    assert_eq!(paths(&store).len(), 3);

    // Neither written beneath nor deleted, but replaced by a write.
    let gone = |path: &str| Changeset {
        deletes: vec![path.into()],
        ..Default::default()
    };
    for changeset in [
        writes(&[("aircraft/private.json", "{}")]),
        gone("aircraft/private.json"),
        gone("aircraft"),
    ] {
        let error = store.apply(MAY_WRITE, &changeset, "Out").unwrap_err();
        assert!(matches!(error, Error::Other(_)), "{error:?}");
    }
    let save = writes(&[("records/2020/three.json", "{}")]);
    store.apply(MAY_WRITE, &save, "Kept").unwrap();
    assert_eq!(store.read("records/2020/three.json").unwrap()[0].text, "{}");
    assert_eq!(fs::read_to_string(&private).unwrap(), "private");
    is_the_servers(root.path(), &server);
}

/// Not in an error, though the server repeats it, nor in any file.
#[test]
fn the_token_is_not_kept_or_shown() {
    fn holds_no_token(directory: &Path) {
        for entry in fs::read_dir(directory).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                holds_no_token(&path);
                continue;
            }
            let text = String::from_utf8_lossy(&fs::read(&path).unwrap()).into_owned();
            for token in [MAY_WRITE, MAY_READ] {
                assert!(!text.contains(token), "{path:?}");
            }
        }
    }
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let error = fails(&store, MAY_READ);
    assert!(
        error.why().contains("not granted, with (the token)"),
        "{error}"
    );
    store
        .apply(MAY_WRITE, &writes(&[("a.json", "{}")]), "Kept")
        .unwrap();
    holds_no_token(root.path());

    let with_it = server.url().replace("://", &format!("://me:{MAY_WRITE}@"));
    let error = refresh(&self::store(root.path(), &with_it)).unwrap_err();
    assert!(!format!("{error:?}").contains(MAY_WRITE), "{error:?}");
    holds_no_token(root.path());
}

/// Whichever of a push's answers says it, and a hook's over two lines.
#[test]
fn a_header_said_back_is_taken_out_of_a_fetch_and_a_push() {
    let server = Server::start();
    let (store, _root) = fetched(&server.url());
    for (status, kind) in [
        ("403 Forbidden", Error::NotTaken as fn(String) -> Error),
        ("500 Internal Server Error", Error::Other),
    ] {
        server.answer_next_push(status);
        let said = format!("Made up: Basic (the token) (HTTP status {status})");
        assert_eq!(fails(&store, MAY_WRITE), kind(said));
    }
    server.refuse_pushes("Basic eC1hY2Nlc3MtdG9rZW46bWF5\n LXdyaXRl, no");
    let hook = fails(&store, MAY_WRITE);
    let said = "pre-receive hook declined; Basic (the token)";
    assert_eq!(hook, Error::NotTaken(said.to_string()));

    server.repeat_authorization();
    let said = "Basic (the token) (HTTP status 403 Forbidden)";
    let fetch = refresh(&store).unwrap_err();
    assert_eq!(fetch, Error::TokenRefused(said.to_string()));
    assert_eq!(fails(&store, MAY_WRITE), Error::NotTaken(said.to_string()));
}

#[test]
fn one_use_of_the_copy_waits_for_another() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let (done, finished) = mpsc::channel();
    let other = self::store(root.path(), &server.url());
    store
        .refresh_if(
            MAY_WRITE,
            |_| {
                thread::spawn(move || done.send(other.exists()));
                let early = finished.recv_timeout(Duration::from_millis(300));
                early.map_or(Ok(()), |_| Err(Error::Other("it did not wait".into())))
            },
            &mut |_| {},
        )
        .unwrap();
    assert!(finished.recv().unwrap());
}

/// As an app's directory has two names on Android and on Apple's systems.
#[test]
fn a_directory_by_another_name_is_the_same_one() {
    let root = tempdir().unwrap();
    let (real, link) = (root.path().join("real"), root.path().join("link"));
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let url = "https://git.invalid/data.git";
    let place = store(&real.join("store"), url).place;
    let _held = place.enter();
    for other in [link.join("store"), real.join("store/../store")] {
        let other = store(&other, url);
        let (done, finished) = mpsc::channel();
        thread::spawn(move || done.send(other.exists()));
        let early = finished.recv_timeout(Duration::from_millis(300));
        assert!(early.is_err(), "it did not wait");
    }
}

/// The branch can't be moved, as on a disk with no room for that alone. The
/// save is on the server, so it is kept, and the next refresh shows it.
#[test]
fn a_save_that_was_pushed_and_cant_be_shown_is_kept() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let heads = root.path().join("copy/refs/heads");
    let before = store.version().unwrap();
    may_write(&heads, false);
    let commit = store.apply(MAY_WRITE, &writes(&[("a.json", "{}")]), "Kept");
    assert_eq!(server.head(), commit.unwrap());
    assert_eq!(store.version().unwrap(), before);
    assert!(store.changed_elsewhere(MAY_READ).unwrap());
    let error = fails(&store, MAY_WRITE);
    assert!(matches!(error, Error::MovedOn(_)), "{error:?}");
    may_write(&heads, true);
    refresh(&store).unwrap();
    assert!(paths(&store).contains(&"a.json".to_string()));
    is_the_servers(root.path(), &server);
}

/// A refresh that brought everything, and could not show it.
#[test]
fn a_refresh_tried_again_does_not_fetch_what_is_here() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let (before, files) = (store.version().unwrap(), store.read(ALL).unwrap());
    Server::move_on(&server.repo());
    let heads = root.path().join("copy/refs/heads");
    may_write(&heads, false);
    let mut told = 0;
    store.refresh(MAY_READ, &mut |_| told += 1).unwrap_err();
    assert!(told > 0);
    for _ in 0..2 {
        store
            .refresh(MAY_READ, &mut |said| panic!("fetched again: {said}"))
            .unwrap_err();
        assert_eq!(store.version().unwrap(), before);
        assert_eq!(store.read(ALL).unwrap(), files);
    }
    may_write(&heads, true);
    store
        .refresh(MAY_READ, &mut |said| panic!("fetched again: {said}"))
        .unwrap();
    is_the_servers(root.path(), &server);
}

// An app killed during a write. The process that is killed is this test's own
// program, told by its environment to be that one.

const KILLED_IN: &str = "GIT_DATA_STORE_KILLED_IN";
const KILLED_FOR: &str = "GIT_DATA_STORE_KILLED_FOR";

/// In the process to be killed: the store it is to use.
fn to_be_killed() -> Option<GitStore> {
    let root = std::env::var_os(KILLED_IN)?;
    Some(store(root.as_ref(), &std::env::var(KILLED_FOR).unwrap()))
}

fn start(test: &str, root: &Path, server: &Server) -> std::process::Child {
    Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &format!("store_tests::{test}")])
        .env(KILLED_IN, root)
        .env(KILLED_FOR, server.url())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

#[test]
fn a_commit_left_by_a_kill_during_its_push_is_dropped() {
    if let Some(store) = to_be_killed() {
        let _ = store.apply(MAY_WRITE, &writes(&[("unpushed.json", "{}")]), "Unpushed");
        return;
    }
    let server = Server::start();
    for refreshed in [true, false] {
        let (store, root) = fetched(&server.url());
        let (arrived, pushing) = mpsc::channel();
        let (killed, go_on) = mpsc::channel::<()>();
        server.before_next_push(move || {
            arrived.send(()).unwrap();
            go_on.recv().unwrap();
            false
        });
        let name = "a_commit_left_by_a_kill_during_its_push_is_dropped";
        let mut app = start(name, root.path(), &server);
        pushing.recv_timeout(Duration::from_secs(30)).unwrap();
        app.kill().unwrap();
        app.wait().unwrap();
        killed.send(()).unwrap();
        assert!(!paths(&store).contains(&"unpushed.json".to_string()));

        // By a refresh; and by a save, which must not take it along.
        match refreshed {
            true => refresh(&store).unwrap(),
            false => {
                let save = writes(&[("a.json", "{}")]);
                store.apply(MAY_WRITE, &save, "Next").unwrap();
            }
        }
        assert!(!paths(&store).contains(&"unpushed.json".to_string()));
        is_the_servers(root.path(), &server);
    }
}

/// A full disk, for a process of its own: no file there may grow past 64 KB
/// (128 KB where `sh` counts in kilobytes). A write past that fails, or with
/// `killed` ends the process at that write.
fn on_a_full_disk(test: &str, root: &Path, server: &Server, killed: bool) -> Output {
    let ignored = if killed { "" } else { "trap '' XFSZ; " };
    Command::new("sh")
        .arg("-c")
        .arg(format!("{ignored}ulimit -c 0; ulimit -f 128; exec \"$@\""))
        .arg("sh")
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", &format!("store_tests::{test}")])
        .env(KILLED_IN, root)
        .env(KILLED_FOR, server.url())
        .output()
        .unwrap()
}

/// Another device's change is too large for the disk, and then so is this
/// one's. The copy is left as it was, offline too, whether the refresh fails
/// there or the app is killed there and started again.
#[test]
fn a_full_disk_leaves_the_copy_as_it_was() {
    let name = "a_full_disk_leaves_the_copy_as_it_was";
    if let Some(store) = to_be_killed() {
        let as_it_was = || {
            let read = store.read(ALL).unwrap();
            let read: Vec<_> = read.iter().map(|f| (&*f.path, &*f.text)).collect();
            let paths = [
                "README.md",
                "records/2020/one.json",
                "records/2021/two.json",
            ];
            assert_eq!(read, paths.map(|path| (path, FIRST)));
            assert!(store.version().unwrap().contains("The first"));
            assert!(!store.place.copy.join(crate::DAMAGED).exists());
        };
        // The first use after a kill, if there was one.
        as_it_was();
        for _ in 0..2 {
            let error = refresh(&store).unwrap_err();
            assert!(matches!(error, Error::Disk(_)), "{error:?}");
            as_it_was();
            assert!(store.changed_elsewhere(MAY_READ).unwrap());
            let error = fails(&store, MAY_WRITE);
            assert!(matches!(error, Error::MovedOn(_)), "{error:?}");
            let large = writes(&[("large.json", &digits(400_000))]);
            let error = store.apply(MAY_WRITE, &large, "Large").unwrap_err();
            assert!(matches!(error, Error::Disk(_)), "{error:?}");
            as_it_was();
        }
        return;
    }
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    Server::change(&server.repo(), &[("large.json", &digits(500_000))]);
    let ran = on_a_full_disk(name, root.path(), &server, false);
    assert!(ran.status.success(), "{ran:?}");

    let killed = on_a_full_disk(name, root.path(), &server, true);
    assert_eq!(killed.status.code(), None, "{killed:?}");
    let ran = on_a_full_disk(name, root.path(), &server, false);
    assert!(ran.status.success(), "{ran:?}");

    refresh(&store).unwrap();
    is_the_servers(root.path(), &server);
}

/// With no room for a new copy, the damaged one stays in place, and one kept
/// earlier is not given up for it (git-data-store#59).
#[test]
fn a_full_disk_loses_neither_a_damaged_copy_nor_one_kept() {
    let name = "a_full_disk_loses_neither_a_damaged_copy_nor_one_kept";
    if let Some(store) = to_be_killed() {
        let error = refresh(&store).unwrap_err();
        assert!(matches!(error, Error::Disk(_)), "{error:?}");
        assert_eq!(store.take_replaced(), None);
        return;
    }
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let damage = || fs::write(root.path().join("copy").join(crate::DAMAGED), "").unwrap();
    damage();
    refresh(&store).unwrap();
    damage();
    let before = snapshot(root.path());
    Server::change(&server.repo(), &[("large.json", &digits(500_000))]);
    let ran = on_a_full_disk(name, root.path(), &server, false);
    assert!(ran.status.success(), "{ran:?}");
    assert_eq!(store.read(ALL).unwrap().len(), 3);
    assert!(snapshot(root.path()) == before);
    assert!(store.keeps_damaged_copy().unwrap());
}

/// The disk is full only once it comes to the commit itself, which is made too
/// large here by its message.
#[test]
fn a_commit_that_cant_be_written_is_not_a_save() {
    let name = "a_commit_that_cant_be_written_is_not_a_save";
    let save = writes(&[("a.json", "{}")]);
    if let Some(store) = to_be_killed() {
        let error = store.apply(MAY_WRITE, &save, &digits(400_000)).unwrap_err();
        assert_eq!(
            error,
            Error::Disk("the save could not be written here".into())
        );
        assert_eq!(paths(&store).len(), 3);
        return;
    }
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let ran = on_a_full_disk(name, root.path(), &server, false);
    assert!(ran.status.success(), "{ran:?}");
    is_the_servers(root.path(), &server);
    store.apply(MAY_WRITE, &save, "Kept").unwrap();
    is_the_servers(root.path(), &server);
}

#[test]
fn a_lock_left_by_a_kill_is_cleared() {
    if let Some(store) = to_be_killed() {
        // The branch's lock is gitoxide's own, as the store takes it.
        let copy = &store.place.copy;
        let _held = gix_lock::Marker::acquire_to_hold_resource(
            copy.join("refs/heads/main"),
            gix_lock::acquire::Fail::Immediately,
            None,
            Default::default(),
        )
        .unwrap();
        fs::write(copy.join("config.lock"), "").unwrap();
        std::process::abort();
    }
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let name = "a_lock_left_by_a_kill_is_cleared";
    start(name, root.path(), &server).wait().unwrap();
    let copy = root.path().join("copy");
    assert!(copy.join("refs/heads/main.lock").exists() && copy.join("config.lock").exists());
    store
        .apply(MAY_WRITE, &writes(&[("a.json", "{}")]), "Kept")
        .unwrap();
    is_the_servers(root.path(), &server);
}

/// Killed wherever it has come to: whatever is left, what is read is of one
/// commit, and the next refresh and save work.
#[test]
fn a_kill_at_any_moment_is_recovered_from() {
    if let Some(store) = to_be_killed() {
        for n in 0..1000 {
            if n % 4 == 0 {
                forget_copy(std::env::var_os(KILLED_IN).unwrap()).unwrap();
            }
            let _ = refresh(&store);
            let files: Vec<_> = (0..40).map(|f| format!("many/{f}.json")).collect();
            let text = format!("{n}");
            let files: Vec<_> = files.iter().map(|f| (f.as_str(), text.as_str())).collect();
            let _ = store.apply(MAY_WRITE, &writes(&files), "Again");
        }
    }
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    for round in 0..12 {
        let name = "a_kill_at_any_moment_is_recovered_from";
        let mut app = start(name, root.path(), &server);
        sleep(Duration::from_millis(150 + 37 * round));
        app.kill().unwrap();
        app.wait().unwrap();
        let mut texts = store.read("many/*.json").unwrap();
        texts.dedup_by(|a, b| a.text == b.text);
        assert!(texts.len() < 2, "{texts:?}");
        // Its last push may still be on its way to the branch.
        let save = writes(&[("after.json", &format!("{round}"))]);
        let saved = (0..10).any(|_| {
            refresh(&store).unwrap();
            match store.apply(MAY_WRITE, &save, "After") {
                Err(Error::MovedOn(_)) => false,
                saved => !saved.unwrap().is_empty(),
            }
        });
        assert!(saved);
        is_the_servers(root.path(), &server);
    }
}

#[test]
fn a_kill_while_one_copy_takes_anothers_place_loses_neither() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let at = |name: &str| root.path().join(name);
    // Between the two renames; then before the old copy is all removed.
    fs::rename(at("copy"), at("replaced")).unwrap();
    fs::create_dir(at("candidate")).unwrap();
    assert!(store.exists());
    is_the_servers(root.path(), &server);
    fs::create_dir(at("replaced")).unwrap();
    assert!(store.exists());
    is_the_servers(root.path(), &server);
}

/// Every object's file under the copy, emptied, as a power cut can leave them.
fn empty_the_objects(directory: &Path) {
    for entry in fs::read_dir(directory).unwrap().flatten() {
        match entry.path().is_dir() {
            true => empty_the_objects(&entry.path()),
            false => {
                fs::remove_file(entry.path()).unwrap();
                fs::write(entry.path(), "").unwrap();
            }
        }
    }
}

#[test]
fn a_damaged_copy_is_replaced_with_a_fresh_one() {
    let server = Server::start();
    let damages: [(&str, Damage); 4] = [
        ("objects", |git| empty_the_objects(&git.join("objects"))),
        ("HEAD", |git| fs::write(git.join("HEAD"), "").unwrap()),
        ("branch", |git| {
            fs::write(git.join("refs/heads/main"), "").unwrap()
        }),
        ("config", |git| {
            fs::write(git.join("config"), "[core").unwrap()
        }),
    ];
    for (what, damage) in damages {
        let (_, root) = fetched(&server.url());
        damage(&root.path().join("copy"));
        // Not while it can't be fetched.
        let store = store(root.path(), &server.url());
        store.refresh("unknown", &mut |_| {}).unwrap_err();
        assert!(root.path().join("copy/objects").exists(), "{what}");
        refresh(&store).unwrap_or_else(|error| panic!("{what}: {error:?}"));
        kept_beside(root.path());
        is_the_servers(root.path(), &server);
        store
            .apply(MAY_WRITE, &writes(&[(what, "")]), what)
            .unwrap();
        git(&server.repo(), &["update-ref", "refs/heads/main", "main^"]);
    }
}

/// A directory of many files is long, and a save of one file changes little of it:
/// at its start, its end or between, added, changed or taken away.
#[test]
fn a_save_in_a_large_directory_sends_little() {
    let server = Server::start();
    let names: Vec<_> = (1..=3000).map(|n| format!("many/{n:04}.json")).collect();
    let files: Vec<_> = names.iter().map(|name| (name.as_str(), "{}")).collect();
    Server::change(&server.repo(), &files);
    let (store, root) = fetched(&server.url());
    for at in ["many/0000.json", "many/1500.json", "many/9999.json"] {
        let gone = Changeset {
            deletes: vec![at.into()],
            ..Default::default()
        };
        for changeset in [writes(&[(at, "1")]), writes(&[(at, "2")]), gone] {
            store.apply(MAY_WRITE, &changeset, "Save").unwrap();
            assert!(server.pushed() < 1_000, "{at}: {}", server.pushed());
        }
    }
    assert_eq!(git(&server.repo(), &["fsck", "--strict"]), "");
    is_the_servers(root.path(), &server);
}

/// Each is then what the other was, and a third is as one of them. A server can
/// keep what it is sent as the pack it came in, or take it apart.
#[test]
fn a_save_can_swap_two_files_and_write_one_twice() {
    for (limit, n) in [("1", 1), ("100", 2)] {
        let server = Server::start();
        git(&server.repo(), &["config", "transfer.unpackLimit", limit]);
        let (store, root) = fetched(&server.url());
        let (one, two) = (digits(2_000), format!("{}{n}", digits(2_000)));
        let first = writes(&[("a/1.json", &one), ("b/1.json", &two)]);
        store.apply(MAY_WRITE, &first, "Save").unwrap();
        let swapped = [("a/1.json", &two), ("b/1.json", &one), ("c.json", &one)];
        let swapped = writes(&swapped.map(|(path, text)| (path, text.as_str())));
        store.apply(MAY_WRITE, &swapped, "Swap").unwrap();
        for file in swapped.writes {
            assert!(store.read(&file.path).unwrap() == [file]);
        }
        assert_eq!(git(&server.repo(), &["fsck", "--strict"]), "");
        is_the_servers(root.path(), &server);
    }
}

/// Where a save's object is in the copy.
fn object(root: &Path, id: &str) -> PathBuf {
    root.join("copy/objects").join(&id[..2]).join(&id[2..])
}

/// The id git gives a file that holds this text.
fn blob_id(server: &Server, text: &str) -> String {
    feed_git(&server.repo(), &["hash-object", "--stdin"], text.as_bytes())
}

/// Damage that a refresh does not come upon, and a save does: the history
/// behind the last commit. Until a refresh mends it the copy still reads.
#[test]
fn damage_that_a_save_finds_is_mended_by_the_next_refresh() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let save = |text: &str| store.apply(MAY_WRITE, &writes(&[("a.json", text)]), "Save");
    let first = save("1").unwrap();
    save("2").unwrap();
    fs::remove_file(object(root.path(), &first)).unwrap();
    refresh(&store).unwrap();
    for _ in 0..2 {
        let error = fails(&store, MAY_WRITE);
        assert!(matches!(error, Error::Damaged(_)), "{error:?}");
        store.refresh("unknown", &mut |_| {}).unwrap_err();
        assert_eq!(store.read("a.json").unwrap()[0].text, "2");
    }
    refresh(&store).unwrap();
    save("3").unwrap();
    kept_beside(root.path());
    is_the_servers(root.path(), &server);
}

/// One record that can't be read, with nothing new on the server.
#[test]
fn a_record_that_cant_be_read_is_mended_by_the_next_refresh() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let save = writes(&[("a.json", "kept")]);
    store.apply(MAY_WRITE, &save, "Save").unwrap();
    let blob = object(root.path(), &blob_id(&server, "kept"));
    fs::remove_file(&blob).unwrap();
    fs::write(&blob, "").unwrap();
    let error = store.read(ALL).unwrap_err();
    assert!(matches!(error, Error::Damaged(_)), "{error:?}");
    refresh(&store).unwrap();
    assert_eq!(store.read("a.json").unwrap(), save.writes);
    kept_beside(root.path());
    is_the_servers(root.path(), &server);
}

/// A file of git's can be there and hold a part of what it should, or another
/// file's contents.
#[test]
fn an_object_that_is_not_whole_or_is_anothers_is_damage() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    for part in [2, 1] {
        let text = format!("{part}{}", digits(20_000));
        let another = format!("{text}, another");
        let save = writes(&[("a.json", &text), ("b.json", &another)]);
        store.apply(MAY_WRITE, &save, "Save").unwrap();
        let file = |text: &str| object(root.path(), &blob_id(&server, text));
        let holds = fs::read(file(&another)).unwrap();
        let holds = &holds[..holds.len() / part];
        fs::remove_file(file(&text)).unwrap();
        fs::write(file(&text), holds).unwrap();
        match store.read("a.json") {
            Err(Error::Damaged(_)) => {}
            read => panic!("{part}: {:?}", read.map(|read| read.len())),
        }
        refresh(&store).unwrap();
        assert!(store.read("*.json").unwrap() == save.writes);
    }
}

/// The same, with the record changed on the server since: what the server sends
/// is how it differs from the one that can't be read.
#[test]
fn a_record_that_cant_be_read_is_mended_once_changed_elsewhere() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let text = digits(20_000);
    let save = writes(&[("big.json", &text)]);
    store.apply(MAY_WRITE, &save, "Save").unwrap();
    fs::remove_file(object(root.path(), &blob_id(&server, &text))).unwrap();
    let changed = format!("{text}, changed");
    Server::change(&server.repo(), &[("big.json", &changed)]);
    refresh(&store).unwrap();
    assert_eq!(store.read("big.json").unwrap()[0].text, changed);
    kept_beside(root.path());
    is_the_servers(root.path(), &server);
}

/// One that is to be replaced can still read, and may be the last there is.
#[test]
fn a_damaged_copy_is_kept_if_the_repository_has_no_commit() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let files = store.read(ALL).unwrap();
    fs::write(root.path().join("copy").join(crate::DAMAGED), "").unwrap();
    let elsewhere = ["symbolic-ref", "HEAD", "refs/heads/not-there"];
    git(&server.repo(), &elsewhere);
    let error = refresh(&store).unwrap_err();
    assert!(error.why().contains("has no commit"), "{error}");
    assert_eq!(store.read(ALL).unwrap(), files);
    is_the_servers(root.path(), &server);
}

/// It lists no files, as an empty repository's does, but the records it lost
/// its branch to are still in it (git-data-store#92).
#[test]
fn a_copy_that_lost_its_branch_is_kept_if_the_repository_has_no_commit() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let save = writes(&[("a.json", "{}")]);
    keep(&store, None, &save, "Save", "act", None).unwrap();
    let copy = root.path().join("copy");
    git(&copy, &["update-ref", "-d", "refs/heads/main"]);
    let before = snapshot(root.path());
    git(&server.repo(), &["update-ref", "-d", "refs/heads/main"]);
    let error = refresh(&store).unwrap_err();
    assert!(error.why().contains("has no commit"), "{error}");
    assert_eq!(snapshot(root.path()), before);
}

/// What is not the copy's fault does not have it fetched again, for which a
/// full disk would have no room. A directory that can't be written to stands
/// in for one: it is the disk's error (`Error::Disk`, git-data-store#54), and
/// a save refused for what it says is none of the kinds.
#[test]
fn a_failure_of_the_systems_is_not_damage() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let git = root.path().join("copy");
    let save = writes(&[("a.json", "{}")]);
    may_write(&git.join("objects"), false);
    let unwritable = store.apply(MAY_WRITE, &save, "Save").unwrap_err();
    may_write(&git.join("objects"), true);
    let unsayable = store.apply(MAY_WRITE, &save, "a\0b").unwrap_err();
    assert!(matches!(unwritable, Error::Disk(_)), "{unwritable:?}");
    assert!(matches!(unsayable, Error::Other(_)), "{unsayable:?}");
    assert!(!git.join(crate::DAMAGED).exists());
    store.apply(MAY_WRITE, &save, "Save").unwrap();
    is_the_servers(root.path(), &server);
}

/// gitoxide passes over a pack that it can't open, and what is in it is then
/// not found.
#[test]
fn a_pack_the_system_will_not_open_is_not_damage() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let save = writes(&[("a.json", "{}")]);
    for kind in ["idx", "pack"] {
        let packs = fs::read_dir(root.path().join("copy/objects/pack")).unwrap();
        let mut packs = packs.map(|file| file.unwrap().path());
        let pack = packs.find(|path| path.extension().unwrap() == kind);
        let pack = pack.unwrap();
        set_mode(&pack, 0);
        let read = store.read(ALL).unwrap_err();
        let saved = store.apply(MAY_WRITE, &save, "Save").unwrap_err();
        set_mode(&pack, 0o644);
        assert!(matches!(read, Error::Disk(_)), "{kind}: {read:?}");
        // With the index not opened, `saves()` finds the commit shown not
        // here, and reads it as one the server's branch does not reach
        // (`reached` passes over a commit not here), so `apply` answers a
        // disagreement and not the disk's error; with only the pack's data
        // not opened, the index has it, and reading it is the disk's error.
        // The disagreement was `Other` before either kind: see "Known, and
        // left" under "Damage" in the crate's INSTRUCTIONS.md.
        match kind {
            "idx" => assert!(matches!(saved, Error::Disagreement(_)), "{saved:?}"),
            _ => assert!(matches!(saved, Error::Disk(_)), "{kind}: {saved:?}"),
        }
        assert!(!root.path().join("copy").join(crate::DAMAGED).exists());
    }
    store.apply(MAY_WRITE, &save, "Save").unwrap();
    is_the_servers(root.path(), &server);
}

/// The process's own directory can be removed while it runs.
#[test]
fn the_current_directory_can_be_gone() {
    if let Some(store) = to_be_killed() {
        std::env::current_dir().unwrap_err();
        refresh(&store).unwrap();
        let save = writes(&[("a.json", "{}")]);
        store.apply(MAY_WRITE, &save, "Save").unwrap();
        refresh(&store).unwrap();
        assert_eq!(store.read("a.json").unwrap(), save.writes);
        return;
    }
    let server = Server::start();
    let root = tempdir().unwrap();
    let (gone, kept) = (root.path().join("gone"), root.path().join("kept"));
    fs::create_dir(&gone).unwrap();
    let done = Command::new("sh")
        .args(["-c", "rmdir \"$PWD\" && exec \"$@\"", "sh"])
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", "store_tests::the_current_directory_can_be_gone"])
        .env(KILLED_IN, &kept)
        .env(KILLED_FOR, server.url())
        .current_dir(&gone)
        .output()
        .unwrap();
    assert!(done.status.success(), "{done:?}");
    is_the_servers(&kept, &server);
}

// Saves kept here, and sent later (pilot-logbook#411).

/// Keep a save that the server hangs up on, so that it waits; then refresh,
/// which says it was not sent. The push is then taken never to land, as a
/// push that never began: only the server's branch moving, or a send, says
/// so in the store, and `start_again` waits for one. It skips that step: it
/// clears the record's `unconfirmed` itself, so what it leaves is a save
/// kept, known not to be sent, and with nothing in doubt.
fn kept_and_known_unsent(store: &GitStore, server: &Server, path: &str, act: &str) -> Kept {
    let kept = hung_up_on(store, server, path, act);
    refresh(store).unwrap();
    let mut record = crate::Record::read(&store.place.waiting, &server.url()).unwrap();
    assert!(record.unconfirmed.is_some(), "{record:?}");
    record.unconfirmed = None;
    record.write(&store.place.waiting).unwrap();
    kept
}

/// Keep a save that the server hangs up on, so that it waits, and no refresh
/// has said whether it was sent.
fn hung_up_on(store: &GitStore, server: &Server, path: &str, act: &str) -> Kept {
    server.before_next_push(|| false);
    let kept = keep(
        store,
        Some(MAY_WRITE),
        &writes(&[(path, act)]),
        path,
        act,
        None,
    )
    .unwrap();
    assert!(
        matches!(kept.not_sent, Some(Error::Unreachable(_))),
        "{kept:?}"
    );
    kept
}

fn acts(store: &GitStore) -> Vec<(String, bool)> {
    let waiting = store.waiting().unwrap().saves;
    waiting
        .into_iter()
        .map(|s| (s.intent, s.committed))
        .collect()
}

/// `%at %ct` of a commit on the server.
fn dates(server: &Server, commit: &str) -> (i64, i64) {
    let said = git(&server.repo(), &["log", "-1", "--format=%at %ct", commit]);
    let (at, ct) = said.split_once(' ').unwrap();
    (at.parse().unwrap(), ct.parse().unwrap())
}

#[test]
fn a_save_kept_while_the_server_cant_be_reached_is_shown_and_sent_later() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let first = server.head();
    let kept = kept_and_known_unsent(&store, &server, "a.json", "{\"act\":1}");
    assert_eq!(server.head(), first);
    assert!(paths(&store).contains(&"a.json".to_string()));
    let waiting = store.waiting().unwrap();
    assert_eq!(acts(&store), [("{\"act\":1}".to_string(), true)]);
    assert_eq!(waiting.saves[0].id, kept.save);
    assert!(waiting.fetched.is_some() && waiting.backed_up.is_some());
    let error = store
        .apply(MAY_WRITE, &writes(&[("b.json", "")]), "No")
        .unwrap_err();
    assert!(error.why().contains("waiting to be sent"), "{error}");

    // Neither asking nor a refresh drops it.
    assert!(!store.changed_elsewhere(MAY_READ).unwrap());
    refresh(&store).unwrap();
    assert!(paths(&store).contains(&"a.json".to_string()));
    assert_eq!(acts(&store).len(), 1);

    store.send(MAY_WRITE).unwrap();
    assert_eq!(server.head(), kept.commit);
    let waiting = store.waiting().unwrap();
    assert!(waiting.saves.is_empty());
    assert!(waiting.backed_up >= waiting.fetched);
    is_the_servers(root.path(), &server);
    // With nothing waiting, nothing is asked.
    store.send("unknown").unwrap();
}

/// Each commit is pushed as it was made here, with its own dates, and on the
/// one before.
#[test]
fn saves_waiting_are_sent_together_with_their_own_dates() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let first = server.head();
    let one = kept_and_known_unsent(&store, &server, "one.json", "1");
    let two = kept_and_known_unsent(&store, &server, "two.json", "2");
    sleep(Duration::from_millis(1100));
    let before = crate::waiting::now();
    store.send(MAY_WRITE).unwrap();
    assert_eq!(server.head(), two.commit);
    let parents = |commit: &str| git(&server.repo(), &["log", "-1", "--format=%P", commit]);
    assert_eq!(parents(&two.commit), one.commit);
    assert_eq!(parents(&one.commit), first);
    for kept in [&one, &two] {
        let (authored, committed) = dates(&server, &kept.commit);
        assert_eq!(authored, committed);
        assert!(committed < before);
    }
    is_the_servers(root.path(), &server);
}

#[test]
fn a_save_after_the_branch_moved_is_replayed_with_every_intent_in_order() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let one = kept_and_known_unsent(&store, &server, "one.json", "1");
    kept_and_known_unsent(&store, &server, "two.json", "2");
    let elsewhere = Server::move_on(&server.repo());
    let error = store.send(MAY_WRITE).unwrap_err();
    assert!(matches!(error, Error::MovedOn(_)), "{error:?}");
    assert_eq!(server.head(), elsewhere, "pushed over what was elsewhere");

    // Fetched, and still shown on what they were made on.
    refresh(&store).unwrap();
    assert!(!paths(&store).contains(&"elsewhere.json".to_string()));
    let error = store.send(MAY_WRITE).unwrap_err();
    assert!(matches!(error, Error::MovedOn(_)), "{error:?}");

    let again = store.start_again().unwrap();
    let again: Vec<_> = again.iter().map(|s| (&*s.intent, s.committed)).collect();
    assert_eq!(again, [("1", false), ("2", false)]);
    assert_eq!(acts(&store), [("1".into(), false), ("2".into(), false)]);
    let shown = paths(&store);
    assert!(shown.contains(&"elsewhere.json".to_string()), "{shown:?}");
    assert!(!shown.contains(&"one.json".to_string()), "{shown:?}");

    sleep(Duration::from_millis(1100));
    let saves = store.waiting().unwrap().saves;
    let replayed = store.replay_apart(MAY_WRITE, 1, &Again(None)).unwrap();
    assert!(replayed.in_question.is_empty() && replayed.not_sent.is_none());
    assert!(store.waiting().unwrap().saves.is_empty());
    let range = format!("{elsewhere}..main");
    let sent = git(&server.repo(), &["rev-list", "--reverse", &range]);
    let sent: Vec<_> = sent.lines().collect();
    assert_eq!(sent.len(), 2, "{sent:?}");
    let (authored, committed) = dates(&server, sent[0]);
    assert_eq!(authored, saves[0].saved);
    assert_eq!(saves[0].id, one.save);
    assert!(committed > authored);
    is_the_servers(root.path(), &server);
}

/// A save kept with no token waits, and asks nothing of the server.
#[test]
fn a_save_with_no_token_waits() {
    let server = Server::start();
    let (store, _root) = fetched(&server.url());
    let head = server.head();
    let kept = keep(
        &store,
        None,
        &writes(&[("one.json", "1")]),
        "One",
        "1",
        None,
    )
    .unwrap();
    assert!(matches!(kept.not_sent, Some(Error::Other(_))), "{kept:?}");
    assert_eq!(server.head(), head);
    assert_eq!(acts(&store), [("1".to_string(), true)]);
    store.send(MAY_WRITE).unwrap();
    assert_eq!(server.head(), kept.commit);
}

#[test]
fn a_save_killed_during_its_push_waits_to_be_sent() {
    let name = "a_save_killed_during_its_push_waits_to_be_sent";
    if let Some(store) = to_be_killed() {
        let _ = keep(
            &store,
            Some(MAY_WRITE),
            &writes(&[("kept.json", "{}")]),
            "Kept",
            "act",
            None,
        );
        return;
    }
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let (arrived, pushing) = mpsc::channel();
    let (killed, go_on) = mpsc::channel::<()>();
    server.before_next_push(move || {
        arrived.send(()).unwrap();
        go_on.recv().unwrap();
        false
    });
    let mut app = start(name, root.path(), &server);
    pushing.recv_timeout(Duration::from_secs(30)).unwrap();
    app.kill().unwrap();
    app.wait().unwrap();
    killed.send(()).unwrap();

    let store_again = self::store(root.path(), &server.url());
    assert_eq!(acts(&store_again), [("act".to_string(), true)]);
    assert!(paths(&store).contains(&"kept.json".to_string()));
    store.send(MAY_WRITE).unwrap();
    assert!(git(&server.repo(), &["ls-tree", "main", "kept.json"]).contains("kept.json"));
    is_the_servers(root.path(), &server);
}

/// A use case that writes "again" at its path, or at its intent where it
/// has none, whatever it is given.
struct Again<'a>(Option<&'a str>);

impl crate::Replay for Again<'_> {
    fn replay(&self, intent: &str, _: Option<&crate::Files>, _: &crate::Files) -> crate::Replayed {
        crate::Replayed::Keep {
            changeset: writes(&[(self.0.unwrap_or(intent), "again")]),
            message: "Again".to_string(),
            compared: None,
        }
    }
}

/// Replay the one save to be tried, and send it: once.
fn replayed_and_sent(store: &GitStore, server: &Server, path: &str, since: &str) {
    let save = store.waiting().unwrap().saves.remove(0);
    assert!(!save.committed);
    let replayed = store
        .replay_apart(MAY_WRITE, 1, &Again(Some(path)))
        .unwrap();
    assert!(replayed.in_question.is_empty() && replayed.not_sent.is_none());
    let range = format!("{since}..main");
    let sent = git(&server.repo(), &["rev-list", "--count", &range]);
    assert_eq!(sent, "1");
}

/// The file brought back from a backup newer than the copy: a save whose
/// commit is not here at all waits, committed, until a refresh says whether
/// the server has it. Here it has not: it is then to be tried, not
/// taken never to have been made.
#[test]
fn a_save_whose_commit_the_copy_lost_is_planned_again() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let first = server.head();
    let kept = kept_and_known_unsent(&store, &server, "lost.json", "act");
    git(
        &root.path().join("copy"),
        &["update-ref", "refs/heads/main", &first],
    );
    fs::remove_file(object(root.path(), &kept.commit)).unwrap();

    assert_eq!(acts(&store), [("act".to_string(), true)]);
    store.send(MAY_WRITE).unwrap();
    assert_eq!(server.head(), first);
    let again = store.start_again().unwrap();
    assert!(again[0].committed);
    refresh(&store).unwrap();
    assert_eq!(acts(&store), [("act".to_string(), false)]);
    replayed_and_sent(&store, &server, "lost.json", &first);
    is_the_servers(root.path(), &server);
}

/// The copy brought back from a backup older than the save, and the file
/// from one newer, after the save was sent: the refresh finds it sent, and
/// it is not sent again.
#[test]
fn a_save_whose_commit_the_copy_lost_and_the_server_has_is_sent_once() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let copy = root.path().join("copy");
    let first = server.head();
    let kept = kept_and_known_unsent(&store, &server, "sent.json", "act");
    git(
        &copy,
        &["push", "--quiet", server.repo().to_str().unwrap(), "main"],
    );
    git(&copy, &["update-ref", "refs/heads/main", &first]);
    git(&copy, &["update-ref", "refs/remotes/origin/main", &first]);
    fs::remove_file(object(root.path(), &kept.commit)).unwrap();

    assert_eq!(acts(&store), [("act".to_string(), true)]);
    refresh(&store).unwrap();
    assert!(acts(&store).is_empty());
    assert!(paths(&store).contains(&"sent.json".to_string()));
    let range = format!("{first}..main");
    assert_eq!(git(&server.repo(), &["rev-list", "--count", &range]), "1");
    is_the_servers(root.path(), &server);
}

/// The server's branch put back by force to a commit that is not on the one
/// the saves were made on: a refresh drops neither, they wait for the person,
/// and a send is `MovedOn` and leaves the server as it is.
#[test]
fn saves_waiting_outlive_a_branch_put_back_by_force() {
    let server = Server::start();
    let (store, _root) = fetched(&server.url());
    kept_and_known_unsent(&store, &server, "one.json", "1");
    kept_and_known_unsent(&store, &server, "two.json", "2");
    let repo = server.repo();
    let elsewhere = Server::move_on(&repo);
    let tree = format!("{elsewhere}^{{tree}}");
    let reset = git(
        &repo,
        &[
            "-c",
            "user.name=Elsewhere",
            "-c",
            "user.email=elsewhere@example.invalid",
            "commit-tree",
            &tree,
            "-m",
            "Put back",
        ],
    );
    git(&repo, &["update-ref", "refs/heads/main", &reset]);

    refresh(&store).unwrap();
    let shown = paths(&store);
    assert!(shown.contains(&"two.json".to_string()), "{shown:?}");
    assert!(!shown.contains(&"elsewhere.json".to_string()), "{shown:?}");
    assert_eq!(acts(&store), [("1".into(), true), ("2".into(), true)]);
    let error = store.send(MAY_WRITE).unwrap_err();
    assert!(matches!(error, Error::MovedOn(_)), "{error:?}");
    assert_eq!(server.head(), reset);
    refresh(&store).unwrap();
    assert_eq!(acts(&store).len(), 2);

    let again = store.start_again().unwrap();
    assert!(again.iter().all(|save| !save.committed));
    assert!(paths(&store).contains(&"elsewhere.json".to_string()));
}

// A write stopped between two of its steps, as a kill would stop it
// (`testing::stopped_at`), and what the app does when it starts again: a read
// first, then `waiting`. Each is finished or undone, as its journal says.

/// What the app started again finds: whether `path` is shown, and the acts.
fn on_starting_again(root: &Path, server: &Server, path: &str) -> (bool, Vec<(String, bool)>) {
    let store = self::store(root, &server.url());
    let shown = paths(&store).contains(&path.to_string());
    (shown, acts(&store))
}

/// How many commits the server has since `since`.
fn sent_since(server: &Server, since: &str) -> String {
    git(
        &server.repo(),
        &["rev-list", "--count", &format!("{since}..main")],
    )
}

#[test]
fn a_keep_stopped_is_undone_until_the_branch_moved_and_finished_after() {
    for (point, made) in [
        ("keep: journal written", false),
        ("keep: branch moved", true),
    ] {
        let server = Server::start();
        let (store, root) = fetched(&server.url());
        let first = server.head();
        let save = writes(&[("kept.json", "{}")]);
        stopped_at(point, || {
            keep(&store, Some(MAY_WRITE), &save, "Kept", "act", None)
        });

        let expected: Vec<_> = made
            .then(|| ("act".to_string(), true))
            .into_iter()
            .collect();
        assert_eq!(
            on_starting_again(root.path(), &server, "kept.json"),
            (made, expected)
        );
        assert_eq!(store.waiting().unwrap().disagreement, None);
        store.send(MAY_WRITE).unwrap();
        let sent = if made { "1" } else { "0" };
        assert_eq!(sent_since(&server, &first), sent, "{point}");
        is_the_servers(root.path(), &server);
    }
}

/// Stopped after the push: until the journal is written the saves wait,
/// and are found on the server by the next refresh; after, they are sent.
/// Either way they are sent once.
#[test]
fn a_send_stopped_sends_nothing_twice() {
    for (point, noted) in [
        ("send: pushed", false),
        ("send: journal written", true),
        ("send: origin moved", true),
    ] {
        let server = Server::start();
        let (store, root) = fetched(&server.url());
        let first = server.head();
        kept_and_known_unsent(&store, &server, "sent.json", "act");
        stopped_at(point, || store.send(MAY_WRITE));
        assert_eq!(sent_since(&server, &first), "1");

        let expected: Vec<_> = (!noted)
            .then(|| ("act".to_string(), true))
            .into_iter()
            .collect();
        assert_eq!(
            on_starting_again(root.path(), &server, "sent.json"),
            (true, expected)
        );
        if !noted {
            let error = store.send(MAY_WRITE).unwrap_err();
            assert!(matches!(error, Error::MovedOn(_)), "{error:?}");
            refresh(&store).unwrap();
            assert!(acts(&store).is_empty());
        }
        store.send(MAY_WRITE).unwrap();
        assert_eq!(sent_since(&server, &first), "1", "{point}");
        is_the_servers(root.path(), &server);
    }
}

/// Stopped wherever, it is finished: the dropped records are not read, and
/// the act is tried again on the server's, and sent once.
#[test]
fn a_start_again_stopped_is_finished_before_anything_is_read() {
    for point in [
        "start again: journal written",
        "origin moved",
        "start again: branch moved",
    ] {
        let server = Server::start();
        let (store, root) = fetched(&server.url());
        let first = server.head();
        kept_and_known_unsent(&store, &server, "dropped.json", "act");
        stopped_at(point, || store.start_again());

        let found = on_starting_again(root.path(), &server, "dropped.json");
        assert_eq!(found, (false, vec![("act".to_string(), false)]), "{point}");
        let copy = root.path().join("copy");
        assert_eq!(git(&copy, &["rev-parse", "main"]), first);
        replayed_and_sent(&store, &server, "dropped.json", &first);
        is_the_servers(root.path(), &server);
    }
}

/// A save replayed, sent with its answer lost, and built on by another
/// device; then a refresh stopped wherever. It is finished: the save is not
/// waiting, the server's is shown, and nothing is sent again.
#[test]
fn a_refresh_stopped_is_finished_and_sends_nothing_twice() {
    for point in [
        "refresh: journal written",
        "origin moved",
        "refresh: branch moved",
    ] {
        let server = Server::start();
        let (store, root) = fetched(&server.url());
        let copy = root.path().join("copy");
        kept_and_known_unsent(&store, &server, "again.json", "first");
        let save = store.start_again().unwrap().remove(0);
        server.before_next_push(|| false);
        let replayed = store.replay_apart(MAY_WRITE, 1, &Again(Some("again.json")));
        let not_sent = replayed.unwrap().not_sent;
        assert!(
            matches!(not_sent, Some(Error::Unreachable(_))),
            "{not_sent:?}"
        );
        assert_ne!(save.id, store.commit().unwrap());
        git(
            &copy,
            &["push", "--quiet", server.repo().to_str().unwrap(), "main"],
        );
        let elsewhere = Server::move_on(&server.repo());
        stopped_at(point, || refresh(&store));

        let found = on_starting_again(root.path(), &server, "elsewhere.json");
        assert_eq!(found, (true, vec![]), "{point}");
        store.send(MAY_WRITE).unwrap();
        assert_eq!(server.head(), elsewhere);
        is_the_servers(root.path(), &server);
    }
}

/// The server's branch put back by force, with nothing waiting here, and a
/// refresh stopped wherever: the server's is shown, and nothing is stuck.
#[test]
fn a_refresh_after_a_branch_put_back_by_force_is_finished() {
    for point in [
        "refresh: journal written",
        "origin moved",
        "refresh: branch moved",
    ] {
        let server = Server::start();
        let (store, root) = fetched(&server.url());
        let repo = server.repo();
        let tree = format!("{}^{{tree}}", server.head());
        let reset = git(
            &repo,
            &[
                "-c",
                "user.name=Elsewhere",
                "-c",
                "user.email=elsewhere@example.invalid",
                "commit-tree",
                &tree,
                "-m",
                "Put back",
            ],
        );
        git(&repo, &["update-ref", "refs/heads/main", &reset]);
        stopped_at(point, || refresh(&store));

        let store = self::store(root.path(), &server.url());
        assert_eq!(paths(&store).len(), 3);
        let waiting = store.waiting().unwrap();
        assert!(waiting.saves.is_empty() && waiting.disagreement.is_none());
        store
            .apply(MAY_WRITE, &writes(&[("a.json", "{}")]), "After")
            .unwrap();
        is_the_servers(root.path(), &server);
    }
}

/// A damaged copy replaced while a save the server lacks waits, stopped
/// before the copy is put in place, then after: the first is undone, and the
/// save waits in the old copy for the next refresh; the second is finished,
/// and the save is to be tried.
#[test]
fn a_replace_stopped_is_undone_or_finished_by_where_the_copy_is() {
    for (point, replaced) in [
        ("replace: journal written", false),
        ("replace: copy replaced", true),
    ] {
        let server = Server::start();
        let (store, root) = fetched(&server.url());
        let first = server.head();
        kept_and_known_unsent(&store, &server, "kept.json", "act");
        fs::write(root.path().join("copy").join(crate::DAMAGED), "").unwrap();
        stopped_at(point, || refresh(&store));

        let found = on_starting_again(root.path(), &server, "kept.json");
        assert_eq!(
            found,
            (!replaced, vec![("act".to_string(), !replaced)]),
            "{point}"
        );
        if !replaced {
            refresh(&store).unwrap();
            assert_eq!(acts(&store), [("act".to_string(), false)]);
        }
        replayed_and_sent(&store, &server, "kept.json", &first);
        kept_beside(root.path());
        is_the_servers(root.path(), &server);
    }
}

/// The branch moved, and the sync of its directory after failed: the save
/// was made, and is said to be.
#[test]
fn a_keep_whose_branch_moved_and_was_not_synced_is_made() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let heads = root.path().join("copy/refs/heads");
    // Written to, and not opened to be synced.
    set_mode(&heads, 0o300);
    server.before_next_push(|| false);
    let save = writes(&[("kept.json", "{}")]);
    let kept = keep(&store, Some(MAY_WRITE), &save, "Kept", "act", None);
    set_mode(&heads, 0o755);
    let kept = kept.unwrap();
    assert!(
        matches!(kept.not_sent, Some(Error::Unreachable(_))),
        "{kept:?}"
    );
    assert!(paths(&store).contains(&"kept.json".to_string()));
    assert_eq!(acts(&store), [("act".to_string(), true)]);
    store.send(MAY_WRITE).unwrap();
    assert_eq!(server.head(), kept.commit);
}

/// A save kept is not dropped by the repository's address written another
/// way, and saves waiting for another repository are never written over.
#[test]
fn saves_waiting_are_kept_whichever_way_the_address_is_written() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    kept_and_known_unsent(&store, &server, "kept.json", "act");
    let file = root.path().join("waiting.json");
    let url = server.url();
    let same = format!("{}/", url.strip_suffix(".git").unwrap()).replace("http:", "HTTP:");
    let store = self::store(root.path(), &same);
    assert_eq!(acts(&store), [("act".to_string(), true)]);
    assert!(paths(&store).contains(&"kept.json".to_string()));

    let kept = fs::read(&file).unwrap();
    let other = Server::start();
    let store = self::store(root.path(), &other.url());
    let error = refresh(&store).unwrap_err();
    assert!(error.why().contains("another repository"), "{error}");
    assert_eq!(fs::read(&file).unwrap(), kept);
}

/// The ref of where the server's branch was is gone while a save waits: that
/// is said, and nothing is dropped as sent. A refresh notes where it is.
#[test]
fn saves_waiting_without_the_servers_ref_are_not_taken_as_sent() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let first = server.head();
    kept_and_known_unsent(&store, &server, "kept.json", "act");
    let copy = root.path().join("copy");
    git(&copy, &["update-ref", "-d", "refs/remotes/origin/main"]);

    let (shown, found) = on_starting_again(root.path(), &server, "kept.json");
    assert_eq!((shown, found), (true, vec![("act".to_string(), true)]));
    let why = store.waiting().unwrap().disagreement.unwrap();
    assert!(why.contains("not known"), "{why}");
    assert!(store
        .send(MAY_WRITE)
        .unwrap_err()
        .why()
        .contains("not known"));
    assert_eq!(server.head(), first);
    refresh(&store).unwrap();
    assert_eq!(store.waiting().unwrap().disagreement, None);
    store.send(MAY_WRITE).unwrap();
    assert_eq!(sent_since(&server, &first), "1");
    is_the_servers(root.path(), &server);
}

/// The file brought back from a backup older than the copy, or none: that is
/// said, and nothing is moved, dropped or sent, by a refresh either, until
/// `start_again`.
#[test]
fn commits_brought_back_without_their_saves_are_said_and_left() {
    let server = Server::start();
    let file = |root: &Path| root.join("waiting.json");
    for older in [true, false] {
        let (store, root) = fetched(&server.url());
        kept_and_known_unsent(&store, &server, "one.json", "1");
        let before = fs::read(file(root.path())).unwrap();
        kept_and_known_unsent(&store, &server, "two.json", "2");
        match older {
            true => fs::write(file(root.path()), before).unwrap(),
            false => fs::remove_file(file(root.path())).unwrap(),
        }
        let shown_before = git(&root.path().join("copy"), &["rev-parse", "main"]);

        let store = self::store(root.path(), &server.url());
        let shown = paths(&store);
        assert!(shown.contains(&"two.json".to_string()), "{shown:?}");
        let waiting = store.waiting().unwrap();
        assert!(waiting.disagreement.is_some(), "{waiting:?}");
        assert_eq!(waiting.saves.len(), usize::from(older));
        for error in [
            store.send(MAY_WRITE).unwrap_err(),
            keep(
                &store,
                Some(MAY_WRITE),
                &writes(&[("a", "")]),
                "a",
                "",
                None,
            )
            .unwrap_err(),
            store
                .apply(MAY_WRITE, &writes(&[("a", "")]), "a")
                .unwrap_err(),
        ] {
            assert!(error.why().contains("start again"), "{error}");
        }
        let elsewhere = Server::move_on(&server.repo());
        refresh(&store).unwrap();
        let copy = root.path().join("copy");
        assert_eq!(git(&copy, &["rev-parse", "main"]), shown_before);
        assert_eq!(git(&copy, &["rev-parse", "origin/main"]), elsewhere);
        assert_eq!(server.head(), elsewhere);

        let again = store.start_again().unwrap();
        assert_eq!(again.len(), usize::from(older));
        assert!(paths(&store).contains(&"elsewhere.json".to_string()));
        assert_eq!(store.waiting().unwrap().disagreement, None);
    }
}

/// `start_again` stopped before the branch moved, where the disk will not
/// let it move, or the file be written: `waiting` and `changed_elsewhere`
/// answer, a read is refused until the branch can move, and `start_again`
/// can be asked again.
#[test]
fn a_start_again_the_disk_will_not_finish_stops_only_reads() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let first = server.head();
    kept_and_known_unsent(&store, &server, "dropped.json", "act");
    stopped_at("start again: journal written", || store.start_again());
    let heads = root.path().join("copy/refs/heads");
    may_write(&heads, false);
    may_write(root.path(), false);

    assert_eq!(acts(&store), [("act".to_string(), false)]);
    assert!(!store.changed_elsewhere(MAY_READ).unwrap());
    let error = store.list(ALL).unwrap_err();
    assert!(error.why().contains("to be tried"), "{error}");
    keep(
        &store,
        Some(MAY_WRITE),
        &writes(&[("a", "")]),
        "a",
        "",
        None,
    )
    .unwrap_err();
    may_write(root.path(), true);
    let again = store.start_again().unwrap();
    assert_eq!(again.len(), 1);
    assert!(store.read(ALL).is_err());

    // The branch moves, and the file that says so can't be written.
    may_write(&heads, true);
    may_write(root.path(), false);
    assert!(!paths(&store).contains(&"dropped.json".to_string()));
    assert_eq!(acts(&store), [("act".to_string(), false)]);
    may_write(root.path(), true);
    replayed_and_sent(&store, &server, "dropped.json", &first);
    is_the_servers(root.path(), &server);
}

/// A refresh that finds a save of ours on the server, under another
/// device's, and can't move the branch: the save is not waiting, nothing is
/// written until the branch can move, and nothing is sent again.
#[test]
fn saves_the_server_has_are_not_waiting_even_if_the_branch_cant_be_moved() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let copy = root.path().join("copy");
    let kept = kept_and_known_unsent(&store, &server, "sent.json", "act");
    git(
        &copy,
        &["push", "--quiet", server.repo().to_str().unwrap(), "main"],
    );
    let elsewhere = Server::move_on(&server.repo());
    let heads = copy.join("refs/heads");
    may_write(&heads, false);
    refresh(&store).unwrap_err();

    assert!(acts(&store).is_empty());
    assert_eq!(git(&copy, &["rev-parse", "main"]), kept.commit);
    assert!(paths(&store).contains(&"sent.json".to_string()));
    store.send(MAY_WRITE).unwrap_err();
    assert_eq!(server.head(), elsewhere);

    may_write(&heads, true);
    refresh(&store).unwrap();
    is_the_servers(root.path(), &server);
}

/// As after the app was put back to an older version.
#[test]
fn saves_kept_by_a_later_version_are_refused_and_left() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let file = root.path().join("waiting.json");
    let later = "{\"version\": 4, \"what\": \"is not known\"}";
    fs::write(&file, later).unwrap();
    let error = store.waiting().unwrap_err();
    assert!(error.why().contains("later version"), "{error}");
    let save = writes(&[("a.json", "")]);
    keep(&store, Some(MAY_WRITE), &save, "No", "", None).unwrap_err();
    store.apply(MAY_WRITE, &save, "No").unwrap_err();
    // A refresh must know whether saves wait, to know whether to show what it
    // fetched.
    refresh(&store).unwrap_err();
    assert!(store.read(ALL).is_ok());
    assert_eq!(fs::read_to_string(&file).unwrap(), later);
}

/// Killed wherever it has come to in keeping, sending, starting again and
/// replaying: every save that has a commit has it waiting on the branch, the
/// commit each was read at is noted and still in the copy, and all can be sent
/// after.
///
/// Each save is replayed after to a path of its own (its intent), as an
/// application's new records are: with one path for all, the first to be
/// replayed would make it under the rest, read before it was there, and the
/// safety net would ask about them. A path of its own was never there before,
/// so the replay would not show that what a save was read at was lost: that is
/// checked by itself.
#[test]
fn a_kill_while_saves_wait_is_recovered_from() {
    if let Some(store) = to_be_killed() {
        for n in 0..1000 {
            let path = format!("many/{}.json", n % 7);
            let intent = format!("again/{}-{n}.json", std::process::id());
            let token = if n % 3 == 0 { MAY_WRITE } else { "unknown" };
            let _ = keep(
                &store,
                Some(token),
                &writes(&[(&path, &n.to_string())]),
                "Kept",
                &intent,
                None,
            );
            if n % 5 == 4 {
                let _ = store.start_again();
                let _ = store.replay_apart(MAY_WRITE, 1, &Again(Some(&path)));
            }
        }
    }
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let copy = root.path().join("copy");
    for round in 0..12 {
        let name = "a_kill_while_saves_wait_is_recovered_from";
        let mut app = start(name, root.path(), &server);
        sleep(Duration::from_millis(150 + 37 * round));
        app.kill().unwrap();
        app.wait().unwrap();

        store.waiting().unwrap();
        let record = crate::waiting::Record::read(&root.path().join("waiting.json"), &server.url());
        let waiting = git(&copy, &["rev-list", "refs/remotes/origin/main..main"]);
        for save in record.unwrap().saves {
            let read_at = save.read_at.as_deref();
            let was = read_at.and_then(|commit| store.files_at(commit).unwrap());
            assert!(was.is_some(), "{read_at:?}, read at, is not here: {save:?}");
            if let Some(commit) = save.commit {
                assert!(waiting.contains(&commit), "{commit} is not waiting");
            }
        }

        let sent = (0..10).any(|_| {
            let replayed = store.replay_apart(MAY_WRITE, 1, &Again(None)).unwrap();
            assert!(replayed.in_question.is_empty(), "{replayed:?}");
            replayed.not_sent.is_none()
        });
        assert!(sent);
        is_the_servers(root.path(), &server);
    }
}

/// Saves a and b sent, and then the file brought back from a backup that
/// still lists both: `start_again` hands back neither, as the server's
/// branch has both, so neither is planned and sent twice.
#[test]
fn saves_the_server_has_are_not_handed_back_by_starting_again() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let first = server.head();
    let file = root.path().join("waiting.json");
    kept_and_known_unsent(&store, &server, "a.json", "a");
    kept_and_known_unsent(&store, &server, "b.json", "b");
    let both = fs::read(&file).unwrap();
    store.send(MAY_WRITE).unwrap();
    assert_eq!(sent_since(&server, &first), "2");
    fs::write(&file, both).unwrap();

    let store = self::store(root.path(), &server.url());
    assert_eq!(acts(&store).len(), 2);
    assert!(store.start_again().unwrap().is_empty());
    let shown = paths(&store);
    assert!(shown.contains(&"a.json".to_string()), "{shown:?}");
    assert!(shown.contains(&"b.json".to_string()), "{shown:?}");
    assert_eq!(sent_since(&server, &first), "2");
    is_the_servers(root.path(), &server);
}

/// A damaged copy replaced while a `start_again` of the old copy's is not
/// finished, and the server's branch was put back by force, so that what
/// the old journal names is not in the new copy; stopped once the copy is
/// in place. The old journal is not finished on the new copy: its refs are
/// the server's, and the save is still to be tried.
#[test]
fn a_replace_stopped_never_finishes_the_old_copys_journal_on_the_new() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let copy = root.path().join("copy");
    kept_and_known_unsent(&store, &server, "dropped.json", "act");
    stopped_at("start again: journal written", || store.start_again());
    let repo = server.repo();
    let elsewhere = Server::move_on(&repo);
    let tree = format!("{elsewhere}^{{tree}}");
    let reset = git(
        &repo,
        &[
            "-c",
            "user.name=Elsewhere",
            "-c",
            "user.email=elsewhere@example.invalid",
            "commit-tree",
            &tree,
            "-m",
            "Put back",
        ],
    );
    git(&repo, &["update-ref", "refs/heads/main", &reset]);
    fs::write(copy.join(crate::DAMAGED), "").unwrap();
    stopped_at("replace: copy replaced", || refresh(&store));

    let found = on_starting_again(root.path(), &server, "elsewhere.json");
    assert_eq!(found, (true, vec![("act".to_string(), false)]));
    assert_eq!(git(&copy, &["rev-parse", "main"]), reset);
    assert_eq!(git(&copy, &["rev-parse", "origin/main"]), reset);
    replayed_and_sent(&store, &server, "dropped.json", &reset);
    kept_beside(root.path());
    is_the_servers(root.path(), &server);
}

/// The branch moved but could not be synced, and then could not be read
/// again: `keep` fails, and leaves its journal for the next use, which finds
/// the branch at the save's commit, and so the save made.
#[test]
fn a_keep_whose_branch_cant_be_read_again_is_settled_by_the_next_use() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let heads = root.path().join("copy/refs/heads");
    // Written to, and not opened to be synced; then not read either.
    set_mode(&heads, 0o300);
    let unread = heads.clone();
    when_at("keep: branch may not have moved", move || {
        set_mode(&unread, 0o000)
    });
    let save = writes(&[("kept.json", "{}")]);
    let kept = keep(&store, Some(MAY_WRITE), &save, "Kept", "act", None);
    set_mode(&heads, 0o755);
    kept.unwrap_err();

    let found = on_starting_again(root.path(), &server, "kept.json");
    assert_eq!(found, (true, vec![("act".to_string(), true)]));
    store.send(MAY_WRITE).unwrap();
    is_the_servers(root.path(), &server);
}

/// No server's ref and no file of saves: a copy made before saves were kept
/// here is taken to be the server's. One made since, whose file and ref were
/// both lost with a save unsent, is said to disagree, and a refresh does not
/// drop the save's commit.
#[test]
fn only_a_copy_made_before_saves_were_kept_is_taken_to_be_the_servers() {
    let server = Server::start();
    let first = server.head();
    for made_before in [true, false] {
        let (store, root) = fetched(&server.url());
        let copy = root.path().join("copy");
        if made_before {
            fs::remove_file(copy.join(crate::KEEPS_SAVES)).unwrap();
        } else {
            kept_and_known_unsent(&store, &server, "kept.json", "act");
        }
        git(&copy, &["update-ref", "-d", "refs/remotes/origin/main"]);
        fs::remove_file(root.path().join("waiting.json")).unwrap();

        let store = self::store(root.path(), &server.url());
        let waiting = store.waiting().unwrap();
        assert_eq!(waiting.disagreement.is_none(), made_before, "{waiting:?}");
        refresh(&store).unwrap();
        if made_before {
            is_the_servers(root.path(), &server);
            continue;
        }
        assert!(paths(&store).contains(&"kept.json".to_string()));
        assert!(store.waiting().unwrap().disagreement.is_some());
        assert_eq!(server.head(), first);
    }
}

/// A copy whose branch can't be read (a broken `HEAD`, or the tip's commit
/// gone): what waits is still said, with that the copy can't be read, and a
/// refresh keeps it, to be tried.
#[test]
fn saves_waiting_beside_a_copy_that_cant_be_read_are_said() {
    let server = Server::start();
    let breaks: [fn(&Path, &str); 2] = [
        |root, _| fs::write(root.join("copy/HEAD"), "ref: refs/heads/gone\n").unwrap(),
        |root, commit| fs::remove_file(object(root, commit)).unwrap(),
    ];
    for broken in breaks {
        let (store, root) = fetched(&server.url());
        let first = server.head();
        let kept = kept_and_known_unsent(&store, &server, "kept.json", "act");
        broken(root.path(), &kept.commit);

        let store = self::store(root.path(), &server.url());
        let waiting = store.waiting().unwrap();
        assert_eq!(waiting.saves.len(), 1, "{waiting:?}");
        assert!(waiting.saves[0].committed);
        assert!(waiting.disagreement.unwrap().contains("can't be read"));
        refresh(&store).unwrap();
        assert_eq!(acts(&store), [("act".to_string(), false)]);
        replayed_and_sent(&store, &server, "kept.json", &first);
        kept_beside(root.path());
        is_the_servers(root.path(), &server);
    }
}

/// A copy fetched from a repository with no commit: nothing has changed
/// elsewhere until the repository has one.
#[test]
fn a_copy_of_a_repository_with_no_commit_is_changed_elsewhere_once_it_has_one() {
    let server = Server::start();
    let empty = server.url().replace("data.git", "empty.git");
    let root = tempdir().unwrap();
    let over_it = store(root.path(), &empty);
    refresh(&over_it).unwrap();
    assert!(!over_it.changed_elsewhere(MAY_READ).unwrap());
    Server::move_on(&server.repo().with_file_name("empty.git"));
    assert!(over_it.changed_elsewhere(MAY_READ).unwrap());
}

// Mending damage, and packing, without losing saves waiting (pilot-logbook#412).

/// A send that pushed and could not note it (the file could not be written,
/// or the app was stopped), and then `start_again` with no refresh between:
/// refused, as it would hand back what was sent. Once a refresh has found it
/// on the server, nothing is handed back. Stopped before the push, a refresh
/// that finds the server where it was can't say it never will land: it is
/// still refused, until a send of the save, which is then sent once.
#[test]
fn starting_again_waits_for_a_refresh_after_a_send() {
    for (stopped, pushed) in [
        (None, true),
        (Some("send: pushed"), true),
        (Some("send: unconfirmed noted"), false),
    ] {
        let server = Server::start();
        let (store, root) = fetched(&server.url());
        let first = server.head();
        kept_and_known_unsent(&store, &server, "sent.json", "act");
        match stopped {
            None => {
                let unwritable = root.path().to_path_buf();
                when_at("send: pushed", move || may_write(&unwritable, false));
                let sent = store.send(MAY_WRITE);
                may_write(root.path(), true);
                sent.unwrap();
            }
            Some(point) => stopped_at(point, || store.send(MAY_WRITE)),
        }
        assert_eq!(sent_since(&server, &first), if pushed { "1" } else { "0" });

        let store = self::store(root.path(), &server.url());
        let error = store.start_again().unwrap_err();
        assert!(error.why().contains("may still"), "{stopped:?}: {error}");
        refresh(&store).unwrap();
        if !pushed {
            assert!(store.start_again().is_err(), "{stopped:?}");
            store.send(MAY_WRITE).unwrap();
        }
        assert!(store.start_again().unwrap().is_empty(), "{stopped:?}");
        assert_eq!(sent_since(&server, &first), "1", "{stopped:?}");
        is_the_servers(root.path(), &server);
    }
}

/// A push the server hung up on, as one that timed out, may land after a
/// refresh that found the server's branch where it was: `start_again` is
/// still refused, as it would hand back saves that are then sent twice. A
/// refresh that finds it landed says they were sent; a send says the push
/// never will, as the server moves its branch from where it was alone; and so
/// does a refresh that finds the branch moved elsewhere, and the save is then
/// handed back.
#[test]
fn a_push_in_doubt_keeps_start_again_waiting_until_the_server_says() {
    for then in ["landed", "sent again", "moved on"] {
        let server = Server::start();
        let (store, root) = fetched(&server.url());
        let first = server.head();
        hung_up_on(&store, &server, "late.json", "act");
        refresh(&store).unwrap();
        assert_eq!(server.head(), first);
        let error = store.start_again().unwrap_err();
        assert!(error.why().contains("may still"), "{then}: {error}");
        assert!(store.waiting().unwrap().in_doubt, "{then}");

        match then {
            "landed" => {
                let repo = server.repo();
                git(
                    &root.path().join("copy"),
                    &["push", "--quiet", repo.to_str().unwrap(), "main"],
                );
                refresh(&store).unwrap();
            }
            "sent again" => store.send(MAY_WRITE).unwrap(),
            _ => {
                Server::move_on(&server.repo());
                refresh(&store).unwrap();
            }
        }
        assert!(!store.waiting().unwrap().in_doubt, "{then}");
        let again = store.start_again().unwrap();
        if then == "moved on" {
            assert_eq!(again.len(), 1);
            let moved = server.head();
            replayed_and_sent(&store, &server, "late.json", &moved);
        } else {
            assert!(again.is_empty(), "{then}: {again:?}");
            assert!(acts(&store).is_empty(), "{then}");
            assert_eq!(sent_since(&server, &first), "1", "{then}");
        }
        is_the_servers(root.path(), &server);
    }
}

/// A push known not to have been taken leaves nothing in doubt
/// (git-data-store#31): one refused before its pack was sent (a token the
/// server does not know, or one that may only read, when its refs are asked
/// for), and one the server refused (a hook), after which a replay starts
/// with the server's branch where it was (#8). One the server hung up on once
/// its pack was there stays in doubt, and a push that then fails before it is
/// sent leaves that doubt as it was, until a send is taken.
#[test]
fn a_push_known_not_taken_leaves_no_doubt() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let first = server.head();
    let kept = keep(
        &store,
        Some("unknown"),
        &writes(&[("one.json", "1")]),
        "one.json",
        "1",
        None,
    )
    .unwrap();
    assert!(
        matches!(kept.not_sent, Some(Error::NotTaken(_))),
        "{kept:?}"
    );
    assert!(!store.waiting().unwrap().in_doubt);
    let hook = server.repo().join("hooks/pre-receive");
    server.refuse_pushes("changes go through a pull request");
    for token in [MAY_READ, MAY_WRITE] {
        let error = store.send(token).unwrap_err();
        assert!(matches!(error, Error::NotTaken(_)), "{token}: {error:?}");
        assert!(!store.waiting().unwrap().in_doubt, "{token}");
    }
    let replayed = store.replay_apart(MAY_WRITE, 1, &Again(None)).unwrap();
    let not_sent = replayed.not_sent;
    assert!(matches!(not_sent, Some(Error::NotTaken(_))), "{not_sent:?}");
    assert!(!store.waiting().unwrap().in_doubt);
    fs::remove_file(hook).unwrap();
    assert_eq!(sent_since(&server, &first), "0");

    server.before_next_push(|| false);
    let error = store.send(MAY_WRITE).unwrap_err();
    assert!(matches!(error, Error::Unreachable(_)), "{error:?}");
    assert!(store.waiting().unwrap().in_doubt);
    let error = store.send("unknown").unwrap_err();
    assert!(matches!(error, Error::NotTaken(_)), "{error:?}");
    assert!(store.waiting().unwrap().in_doubt);
    assert!(store.start_again().is_err());

    store.send(MAY_WRITE).unwrap();
    assert!(!store.waiting().unwrap().in_doubt);
    assert_eq!(sent_since(&server, &first), "1");
    is_the_servers(root.path(), &server);
}

/// An error status to the pack's request: 401 or 403 is the server's refusal,
/// and leaves no doubt; a 5xx may be a proxy's while the server took the push,
/// and leaves it in doubt (git-data-store#31).
#[test]
fn an_error_status_to_the_pack_is_in_doubt_unless_it_refuses_the_token() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let first = server.head();
    keep(
        &store,
        None,
        &writes(&[("one.json", "1")]),
        "one.json",
        "1",
        None,
    )
    .unwrap();
    for (status, in_doubt) in [
        ("401 Unauthorized", false),
        ("403 Forbidden", false),
        ("502 Bad Gateway", true),
    ] {
        server.answer_next_push(status);
        let error = store.send(MAY_WRITE).unwrap_err();
        let refused = matches!(error, Error::NotTaken(_));
        assert_eq!(refused, !in_doubt, "{status}: {error:?}");
        assert_eq!(store.waiting().unwrap().in_doubt, in_doubt, "{status}");
    }
    store.send(MAY_WRITE).unwrap();
    assert_eq!(sent_since(&server, &first), "1");
    is_the_servers(root.path(), &server);
}

/// A push the server took, and whose report it then gave up on (band 3), is
/// taken: what it said first is not thrown away (git-data-store#31).
#[test]
fn a_report_given_up_on_after_it_said_taken_is_taken() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let first = server.head();
    keep(
        &store,
        None,
        &writes(&[("one.json", "1")]),
        "one.json",
        "1",
        None,
    )
    .unwrap();
    server.give_up_after_next_report("made up: gave up");
    store.send(MAY_WRITE).unwrap();
    assert!(!store.waiting().unwrap().in_doubt);
    assert_eq!(sent_since(&server, &first), "1");
    is_the_servers(root.path(), &server);
}

/// A report cut off part-way stands where it had said whether the server took
/// the push (git-data-store#31). Cut after a hook's `ng`, the push is refused,
/// and leaves no doubt; cut after `ok`, it is taken.
#[test]
fn a_report_cut_off_stands_where_it_had_said() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let first = server.head();
    keep(
        &store,
        None,
        &writes(&[("one.json", "1")]),
        "one.json",
        "1",
        None,
    )
    .unwrap();
    let hook = server.repo().join("hooks/pre-receive");
    server.refuse_pushes("changes go through a pull request");
    server.cut_next_report();
    let error = store.send(MAY_WRITE).unwrap_err();
    assert!(matches!(error, Error::NotTaken(_)), "{error:?}");
    assert!(!store.waiting().unwrap().in_doubt);
    assert_eq!(server.head(), first);

    fs::remove_file(hook).unwrap();
    server.cut_next_report();
    store.send(MAY_WRITE).unwrap();
    assert!(!store.waiting().unwrap().in_doubt);
    assert_eq!(sent_since(&server, &first), "1");
    is_the_servers(root.path(), &server);
}

/// A device offline when it last sent (the connection refused), whose saves
/// and copy then come to disagree, starts again (git-data-store#31): the push
/// is known not to have reached the server, so nothing is in doubt, and the
/// disagreement alone refuses a send.
#[test]
fn a_push_not_reached_leaves_start_again_free_under_a_disagreement() {
    let server = Server::start();
    let (_, root) = fetched(&server.url());
    // Port 1 has nothing listening.
    let offline = "http://127.0.0.1:1/data.git";
    git(
        &root.path().join("copy"),
        &["config", "remote.origin.url", offline],
    );
    let store = self::store(root.path(), offline);
    let file = root.path().join("waiting.json");
    let kept = |path: &str| {
        let kept = keep(
            &store,
            Some(MAY_WRITE),
            &writes(&[(path, "{}")]),
            path,
            path,
            None,
        );
        let not_sent = kept.unwrap().not_sent;
        assert!(
            matches!(not_sent, Some(Error::Unreachable(_))),
            "{not_sent:?}"
        );
    };
    kept("one.json");
    let before = fs::read(&file).unwrap();
    kept("two.json");
    assert!(!store.waiting().unwrap().in_doubt);
    fs::write(&file, before).unwrap();

    let waiting = store.waiting().unwrap();
    assert!(waiting.disagreement.is_some(), "{waiting:?}");
    assert!(!waiting.in_doubt);
    let error = store.send(MAY_WRITE).unwrap_err();
    assert!(error.why().contains("start again"), "{error}");
    let again = store.start_again().unwrap();
    assert_eq!(again.len(), 1, "{again:?}");
    assert_eq!(again[0].intent, "one.json");
    assert_eq!(store.waiting().unwrap().disagreement, None);
}

/// With a push in doubt `start_again` is refused before its own steps
/// ("start again: journal written", "origin moved", "start again: branch
/// moved") and none of them is reached: the record and the copy are not
/// written. (It does first finish a journal an earlier write left, which has
/// a step of its own: see
/// `a_start_again_refused_for_a_push_in_doubt_still_finishes_a_refresh`.) A
/// restart finds the save kept, still refused, and a send puts it on the
/// server once.
#[test]
fn a_start_again_is_not_begun_while_a_push_is_in_doubt() {
    for point in [
        "start again: journal written",
        "origin moved",
        "start again: branch moved",
    ] {
        let server = Server::start();
        let (store, root) = fetched(&server.url());
        let first = server.head();
        hung_up_on(&store, &server, "late.json", "act");
        refresh(&store).unwrap();
        let before = fs::read(root.path().join("waiting.json")).unwrap();

        let reached = std::rc::Rc::new(std::cell::Cell::new(false));
        let said = reached.clone();
        when_at(point, move || said.set(true));
        let error = store.start_again().unwrap_err();
        assert!(error.why().contains("may still"), "{point}: {error}");
        assert!(!reached.get(), "{point}");
        assert_eq!(fs::read(root.path().join("waiting.json")).unwrap(), before);

        // A restart: a new store over the same files.
        let store = self::store(root.path(), &server.url());
        assert_eq!(acts(&store), [("act".to_string(), true)], "{point}");
        assert!(paths(&store).contains(&"late.json".to_string()), "{point}");
        assert!(store.start_again().is_err(), "{point}");
        assert_eq!(sent_since(&server, &first), "0", "{point}");

        store.send(MAY_WRITE).unwrap();
        assert!(store.start_again().unwrap().is_empty(), "{point}");
        assert_eq!(sent_since(&server, &first), "1", "{point}");
        is_the_servers(root.path(), &server);
    }
}

/// The other order: a `start_again` stopped (nothing is in doubt then), and
/// the next use finishes it. The save to be tried is then sent, and the
/// server hangs up: the push is in doubt, and a restart still refuses
/// `start_again`, loses nothing, and sends the save once.
#[test]
fn a_push_in_doubt_after_a_stopped_start_again_still_holds() {
    for point in [
        "start again: journal written",
        "origin moved",
        "start again: branch moved",
    ] {
        let server = Server::start();
        let (store, root) = fetched(&server.url());
        let first = server.head();
        kept_and_known_unsent(&store, &server, "dropped.json", "act");
        stopped_at(point, || store.start_again());

        let store = self::store(root.path(), &server.url());
        let save = store.waiting().unwrap().saves.remove(0);
        assert!(!save.committed, "{point}");
        server.before_next_push(|| false);
        let replayed = store.replay_apart(MAY_WRITE, 1, &Again(Some("dropped.json")));
        let not_sent = replayed.unwrap().not_sent;
        assert!(
            matches!(not_sent, Some(Error::Unreachable(_))),
            "{not_sent:?}"
        );
        refresh(&store).unwrap();
        assert!(store.start_again().is_err(), "{point}");

        let store = self::store(root.path(), &server.url());
        assert_eq!(acts(&store), [("act".to_string(), true)], "{point}");
        assert!(store.start_again().is_err(), "{point}");
        assert_eq!(sent_since(&server, &first), "0", "{point}");
        store.send(MAY_WRITE).unwrap();
        assert!(store.start_again().unwrap().is_empty(), "{point}");
        assert_eq!(sent_since(&server, &first), "1", "{point}");
        is_the_servers(root.path(), &server);
    }
}

/// What a kill at any step of a keep or a send leaves, and that a refresh, a
/// send, and `start_again` where the send is `MovedOn`, put it right. Without the kill's timing: a step is stopped at, and for the one
/// step before the push (`send: unconfirmed noted`) the push lands after the
/// refresh as well, which is what a push the killed app got to the server can
/// do. `MovedOn` comes only then (the server's branch is not where the push
/// would move it from), `start_again` is refused until the next refresh, which
/// finds where the server is, and the save is then sent once. A push that
/// never lands, with `unconfirmed` set, is not `MovedOn`: it is sent.
#[test]
fn a_kill_at_any_step_leaves_what_a_refresh_and_a_send_put_right() {
    for (point, lands_late, sent) in [
        ("keep: journal written", false, "0"),
        ("keep: branch moved", false, "1"),
        ("send: unconfirmed noted", false, "1"),
        ("send: unconfirmed noted", true, "1"),
        ("send: pushed", false, "1"),
        ("send: journal written", false, "1"),
        ("send: origin moved", false, "1"),
    ] {
        let server = Server::start();
        let (store, root) = fetched(&server.url());
        let first = server.head();
        let save = writes(&[("killed.json", "act")]);
        stopped_at(point, || {
            keep(&store, Some(MAY_WRITE), &save, "Kept", "act", None)
        });

        let store = self::store(root.path(), &server.url());
        let (mut moved_on, mut refused) = (0, 0);
        let tries = (1..=10).find(|try_| {
            refresh(&store).unwrap();
            if lands_late && *try_ == 1 {
                let repo = server.repo();
                let copy = root.path().join("copy");
                git(&copy, &["push", "--quiet", repo.to_str().unwrap(), "main"]);
            }
            // `start_again` is refused each time it is asked: no save is
            // left to be tried.
            let saves = store.waiting().unwrap().saves;
            assert!(saves.iter().all(|s| s.committed), "{saves:?}");
            match store.send(MAY_WRITE) {
                Err(Error::MovedOn(_)) => {
                    moved_on += 1;
                    if let Err(error) = store.start_again() {
                        assert!(error.why().contains("may still"), "{error}");
                        refused += 1;
                    }
                    false
                }
                sent => sent.is_ok(),
            }
        });
        // The push lands after the first try's refresh, and the second try's
        // refresh is the one that finds it.
        let expected = if lands_late {
            (1, 1, Some(2))
        } else {
            (0, 0, Some(1))
        };
        assert_eq!((moved_on, refused, tries), expected, "{point} {lands_late}");
        assert_eq!(sent_since(&server, &first), sent, "{point} {lands_late}");
        is_the_servers(root.path(), &server);
    }
}

/// `start_again` reads the saves before it checks for a push in doubt, which
/// finishes a journal an earlier write left, and moves the refs ("origin
/// moved"). A refresh that found the server's branch still where the push
/// would move it from keeps `unconfirmed` and writes such a journal, so a
/// `start_again` can be stopped there, refused all the same. A restart finishes
/// the refresh, refuses again, loses nothing, and a send puts the save on the
/// server once.
#[test]
fn a_start_again_refused_for_a_push_in_doubt_still_finishes_a_refresh() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let first = server.head();
    hung_up_on(&store, &server, "late.json", "act");
    stopped_at("refresh: journal written", || refresh(&store));
    stopped_at("origin moved", || store.start_again());

    let store = self::store(root.path(), &server.url());
    let error = store.start_again().unwrap_err();
    assert!(error.why().contains("may still"), "{error}");
    assert_eq!(acts(&store), [("act".to_string(), true)]);
    assert!(paths(&store).contains(&"late.json".to_string()));
    assert_eq!(store.waiting().unwrap().disagreement, None);
    assert_eq!(sent_since(&server, &first), "0");

    store.send(MAY_WRITE).unwrap();
    assert!(store.start_again().unwrap().is_empty());
    assert_eq!(sent_since(&server, &first), "1");
    is_the_servers(root.path(), &server);
}

/// A damaged copy replaced while a write of the old copy's is unfinished, and
/// stopped before the copy moves: the replace is undone, and the old copy's
/// journal is put right on the old copy, so that nothing is lost or said to
/// disagree. The next refresh replaces it, and nothing is sent twice.
#[test]
fn a_replace_stopped_keeps_the_old_copys_unfinished_journal() {
    for (point, sent, shown, committed) in [
        ("send: journal written", true, true, None),
        ("start again: journal written", false, false, Some(false)),
        ("refresh: journal written", false, true, Some(true)),
    ] {
        let server = Server::start();
        let (store, root) = fetched(&server.url());
        let first = server.head();
        kept_and_known_unsent(&store, &server, "kept.json", "act");
        match point {
            "send: journal written" => stopped_at(point, || store.send(MAY_WRITE)),
            "start again: journal written" => stopped_at(point, || store.start_again()),
            _ => {
                Server::move_on(&server.repo());
                stopped_at(point, || refresh(&store));
            }
        }
        fs::write(root.path().join("copy").join(crate::DAMAGED), "").unwrap();
        stopped_at("replace: journal written", || refresh(&store));

        let found = on_starting_again(root.path(), &server, "kept.json");
        let acts: Vec<_> = committed
            .map(|c| ("act".to_string(), c))
            .into_iter()
            .collect();
        assert_eq!(found, (shown, acts), "{point}");
        let waiting = store.waiting().unwrap();
        assert_eq!(waiting.disagreement, None, "{point}");

        refresh(&store).unwrap();
        if !sent {
            assert_eq!(self::acts(&store), [("act".to_string(), false)], "{point}");
            replayed_and_sent(&store, &server, "kept.json", &server.head());
        }
        let file = git(
            &server.repo(),
            &["log", "--format=%H", "main", "--", "kept.json"],
        );
        assert_eq!(file.lines().count(), 1, "{point}: sent twice");
        assert!(sent_since(&server, &first) != "0");
        kept_beside(root.path());
        is_the_servers(root.path(), &server);
    }
}

/// What saves leave loose, sent or waiting, is packed once there is enough of
/// it, and reads as before; the save waiting is sent from the pack.
#[test]
fn what_saves_leave_loose_is_packed_now_and_then() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let copy = root.path().join("copy");
    let loose = || {
        let repo = crate::repository::Repository::open(&copy).unwrap();
        repo.loose().iter().count()
    };
    let packs = || fs::read_dir(copy.join("objects/pack")).unwrap().count();
    let before = packs();
    let mut saves = 0;
    kept_and_known_unsent(&store, &server, "waiting.json", "act");
    while packs() == before {
        assert!(saves < crate::packing::LOOSE, "never packed");
        let save = writes(&[(&format!("a/b/c/{saves}.json"), &digits(500))]);
        // Sent with the one waiting.
        keep(&store, Some(MAY_WRITE), &save, "Save", "", None).unwrap();
        saves += 1;
    }
    assert_eq!(packs(), before + 2);
    assert_eq!(loose(), 0);
    assert_eq!(git(&copy, &["fsck", "--strict", "--no-dangling"]), "");
    assert_eq!(store.read("a/b/c/*.json").unwrap().len(), saves);
    assert!(paths(&store).contains(&"waiting.json".to_string()));
    is_the_servers(root.path(), &server);
}

/// Packing stopped at each step, with a save waiting: nothing is lost, what
/// was left apart is cleared up, and the save is sent; packing again after
/// leaves a copy that git finds whole.
#[test]
fn packing_stopped_anywhere_loses_nothing() {
    for point in ["pack: written", "pack: in place", "pack: loose removed"] {
        let server = Server::start();
        let (store, root) = fetched(&server.url());
        let first = server.head();
        let copy = root.path().join("copy");
        hung_up_on(&store, &server, "kept.json", "act");
        let pack = || {
            let repo = crate::repository::Repository::open(&copy).unwrap();
            crate::packing::pack_loose(&repo, &store.place.packing, 0)
        };
        stopped_at(point, pack);

        let found = on_starting_again(root.path(), &server, "kept.json");
        assert_eq!(found, (true, vec![("act".to_string(), true)]), "{point}");
        pack().unwrap();
        assert_eq!(git(&copy, &["fsck", "--strict", "--no-dangling"]), "");
        store.send(MAY_WRITE).unwrap();
        assert_eq!(sent_since(&server, &first), "1");
        is_the_servers(root.path(), &server);
    }
}

/// What a failing disk can do to one of git's files, which git may have made
/// read-only: what is left of it, if anything.
type Harm = fn(&[u8]) -> Option<Vec<u8>>;

const HARMS: [(&str, Harm); 4] = [
    ("removed", |_| None),
    ("emptied", |_| Some(Vec::new())),
    ("cut in half", |held| Some(held[..held.len() / 2].to_vec())),
    ("a bit flipped", |held| {
        let mut held = held.to_vec();
        let middle = held.len() / 2;
        held[middle] ^= 0x10;
        Some(held)
    }),
];

/// Every file of the copy, by its path within it.
fn files_of(directory: &Path, within: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in fs::read_dir(directory).unwrap().flatten() {
        let path = entry.path();
        match path.is_dir() {
            true => files.extend(files_of(&path, within)),
            false => files.push(path.strip_prefix(within).unwrap().to_path_buf()),
        }
    }
    files.sort();
    files
}

/// Each file of a copy damaged in turn, as a failing disk might, while two
/// saves wait, one in a pack of the copy's own and one loose (the two limits
/// recorded on pilot-logbook#120 on 2026-12-14). Nothing hangs, nothing is
/// taken for the system's fault, and refreshing mends it: each save is sent,
/// or tried again and sent, once.
#[test]
fn damage_to_any_file_of_the_copy_is_mended_with_the_saves_kept() {
    let server = Server::start();
    let first = server.head();
    let (store, template) = fetched(&server.url());
    let copy = template.path().join("copy");
    kept_and_known_unsent(&store, &server, "packed.json", "packed.json");
    let repo = crate::repository::Repository::open(&copy).unwrap();
    crate::packing::pack_loose(&repo, &store.place.packing, 0).unwrap();
    kept_and_known_unsent(&store, &server, "loose.json", "loose.json");
    let files = files_of(&copy, &copy);
    assert!(files.len() > 10, "{files:?}");

    for file in &files {
        for (harm, done) in HARMS {
            if harm != "removed" && fs::metadata(copy.join(file)).unwrap().len() == 0 {
                continue;
            }
            let case = format!("{} {harm}", file.display());
            let root = tempdir().unwrap();
            let copied = Command::new("cp")
                .args(["-a", "--"])
                .arg(template.path().join("."))
                .arg(root.path())
                .status()
                .unwrap();
            assert!(copied.success());
            let file = root.path().join("copy").join(file);
            let held = fs::read(&file).unwrap();
            fs::remove_file(&file).unwrap();
            if let Some(left) = done(&held) {
                fs::write(&file, left).unwrap();
            }
            git(&server.repo(), &["update-ref", "refs/heads/main", &first]);

            let (told, heard) = mpsc::channel();
            let (at, url) = (root.path().to_path_buf(), server.url());
            thread::spawn(move || {
                let store = self::store(&at, &url);
                let mended = mended(&store);
                told.send(mended.map(|()| store.take_replaced().is_some()))
            });
            let mended = match heard.recv_timeout(Duration::from_secs(60)) {
                Err(mpsc::RecvTimeoutError::Timeout) => Err("it hangs".to_string()),
                heard => heard.unwrap_or_else(|_| Err("it panicked".to_string())),
            };
            // Kept wherever it was replaced, and the caller can tell.
            let replaced = mended.unwrap_or_else(|why| panic!("{case}: {why}"));
            assert_eq!(
                root.path().join("kept-damaged").exists(),
                replaced,
                "{case}"
            );
            if replaced {
                kept_beside(root.path());
            }
            let sent = sent_since(&server, &first);
            assert_eq!(sent, "2", "{case}");
            is_the_servers(root.path(), &server);
        }
    }
}

/// Refresh, then replay what waits, until nothing waits. An
/// error of the system's, or a disagreement, is not mended.
fn mended(store: &GitStore) -> Result<(), String> {
    let not_damage = |done: Result<(), Error>| match done {
        Err(Error::Damaged(_)) | Ok(()) => Ok(()),
        Err(error) => Err(format!("{error:?}")),
    };
    for _ in 0..3 {
        not_damage(refresh(store))?;
        let waiting = match store.waiting() {
            Ok(waiting) => waiting,
            Err(Error::Damaged(_)) => continue,
            Err(error) => return Err(format!("{error:?}")),
        };
        if let Some(why) = waiting.disagreement {
            return Err(why);
        }
        if waiting.saves.is_empty() {
            return Ok(());
        }
        // Damage met while sending is mended by the next refresh.
        let replayed = store.replay_apart(MAY_WRITE, 1, &Again(None));
        not_damage(replayed.and_then(|replayed| {
            assert!(replayed.in_question.is_empty(), "{replayed:?}");
            replayed.not_sent.map_or(Ok(()), Err)
        }))?;
    }
    match store.waiting() {
        Ok(waiting) if waiting.saves.is_empty() => Ok(()),
        waiting => Err(format!("not mended: {waiting:?}")),
    }
}

/// A save is read at the commit it is given, or with none at the one the
/// branch is at, and keeps it after `start_again` and a refresh.
#[test]
fn a_save_keeps_the_commit_it_was_read_at() {
    let server = Server::start();
    let (store, _root) = fetched(&server.url());
    let first = store.commit().unwrap();
    assert_eq!(first, server.head());
    kept_and_known_unsent(&store, &server, "one.json", "1");
    let save = writes(&[("two.json", "2")]);
    let two = keep(&store, None, &save, "Two", "2", Some(&first)).unwrap();
    let read_at = |store: &GitStore| {
        let saves = store.waiting().unwrap().saves;
        saves.into_iter().map(|s| s.read_at).collect::<Vec<_>>()
    };
    assert_eq!(read_at(&store), [Some(first.clone()), Some(first.clone())]);
    let three = writes(&[("three.json", "3")]);
    assert_eq!(store.commit().unwrap(), two.commit);
    keep(&store, None, &three, "Three", "3", None).unwrap();
    assert_eq!(read_at(&store)[2], Some(two.commit.clone()));

    for not_one in ["", "main", "a commit"] {
        let error = keep(&store, None, &three, "Not", "", Some(not_one));
        assert!(error.unwrap_err().why().contains("not a commit's id"));
    }
    Server::move_on(&server.repo());
    refresh(&store).unwrap();
    store.start_again().unwrap();
    let two = Some(two.commit);
    assert_eq!(read_at(&store), [Some(first.clone()), Some(first), two]);
}

/// The files at a commit are read after the branch moved off it, and after
/// it was packed: nothing is removed from the copy. One not here is none.
#[test]
fn the_files_at_a_commit_are_read_after_the_branch_moved_off_it() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let first = store.commit().unwrap();
    let kept = kept_and_known_unsent(&store, &server, "kept.json", "act");
    let at = |commit: &str| {
        let files = store.files_at(commit).unwrap().unwrap();
        assert_eq!(files.commit().unwrap(), commit);
        files.list(ALL).unwrap()
    };
    assert!(!at(&first).contains(&"kept.json".to_string()));
    assert!(at(&kept.commit).contains(&"kept.json".to_string()));

    Server::move_on(&server.repo());
    refresh(&store).unwrap();
    store.start_again().unwrap();
    assert!(!paths(&store).contains(&"kept.json".to_string()));
    let read = store.files_at(&kept.commit).unwrap().unwrap();
    let read = read.read("kept.json").unwrap();
    assert_eq!(read[0].text, "act");

    let copy = root.path().join("copy");
    let repo = crate::repository::Repository::open(&copy).unwrap();
    crate::packing::pack_loose(&repo, &store.place.packing, 0).unwrap();
    assert_eq!(repo.loose().iter().count(), 0);
    assert!(at(&kept.commit).contains(&"kept.json".to_string()));

    let tree = git(&copy, &["rev-parse", &format!("{}^{{tree}}", kept.commit)]);
    for not_here in ["0123456789abcdef0123456789abcdef01234567", &tree] {
        assert!(store.files_at(not_here).unwrap().is_none(), "{not_here}");
    }
    let error = store.files_at("main").err().unwrap();
    assert!(error.why().contains("not a commit's id"), "{error}");
}

/// Nothing is removed from the copy's storage: a commit off every ref is
/// still read, after packing too, whether it was the server's and the
/// server's branch was put back by force, or a save's that a replay built
/// again on the server's newer commit.
#[test]
fn a_commit_off_every_ref_is_still_read_after_packing() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let first = server.head();
    let dropped = Server::change(&server.repo(), &[("dropped.json", "{}")]);
    refresh(&store).unwrap();
    git(&server.repo(), &["update-ref", "refs/heads/main", &first]);
    refresh(&store).unwrap();
    assert_eq!(store.commit().unwrap(), first);
    let kept = kept_and_known_unsent(&store, &server, "kept.json", "kept.json");
    Server::move_on(&server.repo());
    let replayed = store.replay_apart(MAY_WRITE, 1, &Again(None)).unwrap();
    assert!(replayed.in_question.is_empty() && replayed.not_sent.is_none());
    assert_ne!(server.head(), kept.commit);

    let copy = root.path().join("copy");
    let repo = crate::repository::Repository::open(&copy).unwrap();
    crate::packing::pack_loose(&repo, &store.place.packing, 0).unwrap();
    assert_eq!(repo.loose().iter().count(), 0);
    for (commit, path, text) in [
        (&dropped, "dropped.json", None),
        (&kept.commit, "kept.json", Some("kept.json")),
    ] {
        let on = git(&copy, &["for-each-ref", "--contains", commit]);
        assert_eq!(on, "", "{commit} is on a ref");
        let files = store.files_at(commit).unwrap().unwrap();
        let read = files.read(path).unwrap();
        assert_eq!(read.len(), 1, "{path} at {commit}");
        if let Some(text) = text {
            assert_eq!(read[0].text, text);
        }
    }
}

/// A file of version 1, with a save waiting, is read with no commit read at,
/// and written as version 3, the save keeping its id, its first commit's.
#[test]
fn a_file_of_version_1_is_read_and_written_as_version_3() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let kept = kept_and_known_unsent(&store, &server, "kept.json", "kept");
    let file = root.path().join("waiting.json");
    let mut record: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    let save = record["saves"][0].as_object_mut().unwrap();
    assert!(save.remove("read_at").is_some(), "{save:?}");
    let intent = save.remove("intent").unwrap();
    save.insert("act".into(), intent);
    assert!(save.remove("commits").is_some(), "{save:?}");
    save.insert("id".into(), kept.commit.clone().into());
    record["version"] = 1.into();
    fs::write(&file, serde_json::to_vec(&record).unwrap()).unwrap();

    let saves = store.waiting().unwrap().saves;
    let found: Vec<_> = saves
        .iter()
        .map(|s| (&*s.intent, s.read_at.clone()))
        .collect();
    assert_eq!(found, [("kept", None)]);
    assert_eq!(saves[0].id, kept.commit);
    keep(
        &store,
        None,
        &writes(&[("new.json", "")]),
        "New",
        "new",
        None,
    )
    .unwrap();
    let written: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    assert_eq!(written["version"], 3);
    let saves = written["saves"].as_array().unwrap();
    assert_eq!(saves[0]["id"], kept.commit.as_str());
    assert_eq!(saves[0]["commits"], serde_json::json!([kept.commit]));
    assert_eq!(saves[0]["intent"], "kept");
    assert_eq!(saves[0]["read_at"], serde_json::Value::Null);
    assert!(saves[0].get("act").is_none(), "{written}");
    assert_eq!(saves[1]["read_at"], kept.commit.as_str());
}
