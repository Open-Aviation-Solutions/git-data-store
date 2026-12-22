// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A repository's copy disconnected, and kept as one started on the device
//! (git-data-store#39).

use std::fs;
use std::path::Path;

use tempfile::tempdir;

use crate::connect_tests::{empty, on_device, started};
use crate::testing::{
    fetched, git, keep, refresh, snapshot, stopped_at, store, writes, Server, MAY_WRITE,
};
use crate::{Error, Files, Question, QuestionKind, Replay, Replayed};

const ALL: &str = "**";

/// The copy's history and files, as git reads them.
fn held(root: &Path) -> String {
    let copy = root.join("copy");
    let history = git(&copy, &["rev-list", "main"]);
    let files = git(&copy, &["ls-tree", "-r", "main"]);
    format!("{history}\n{files}")
}

/// The copy is one started here, holding what it held, as a store with no
/// address reads it: nothing of the repository's is left, and nothing waits.
fn is_started_here(root: &Path, held: &str) {
    let copy = root.join("copy");
    assert_eq!(self::held(root), held);
    assert!(!git(&copy, &["config", "--list", "--local"]).contains("remote."));
    let refs = git(&copy, &["for-each-ref", "--format=%(refname)"]);
    assert_eq!(refs, "refs/heads/main");
    assert!(!root.join("waiting.json").exists());
    assert!(copy.join("keeps-saves").exists());
    let store = on_device(root);
    assert!(store.holds_repository());
    assert!(!store.read(ALL).unwrap().is_empty());
    assert_eq!(store.waiting().unwrap(), crate::Waiting::default());
}

/// A use case that asks about every save it is given.
struct Asks;

impl Replay for Asks {
    fn replay(&self, _: &str, _: Option<&Files>, _: &Files) -> Replayed {
        Replayed::Ask(Question {
            kind: QuestionKind::Clash,
            why: "asked".to_string(),
            path: None,
            fields: Vec::new(),
            read_at: None,
            depends_on: None,
        })
    }
}

#[test]
fn a_copy_with_nothing_waiting_is_disconnected_and_kept_as_one_started_here() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let root = root.path();
    keep(
        &store,
        Some(MAY_WRITE),
        &writes(&[("a.json", "{}")]),
        "",
        "",
        None,
    )
    .unwrap();
    // The server's ref among the packed refs, as well as a file of its own.
    git(&root.join("copy"), &["pack-refs", "--all"]);
    git(
        &root.join("copy"),
        &["update-ref", "refs/remotes/origin/main", "main"],
    );
    let held = held(root);
    let on_server = server.head();

    assert!(matches!(
        on_device(root).disconnect(),
        Err(Error::NoRepository(_))
    ));
    let elsewhere = store_of_another(root, &server);
    assert!(elsewhere.disconnect().is_err());
    store.disconnect().unwrap();
    is_started_here(root, &held);
    // Done already.
    store.disconnect().unwrap();
    is_started_here(root, &held);

    // No server is asked, and a save is a commit and no more.
    let on_device = on_device(root);
    let no_repository = |answer: Result<(), Error>| {
        assert!(matches!(answer, Err(Error::NoRepository(_))), "{answer:?}")
    };
    no_repository(refresh(&on_device));
    no_repository(on_device.send(MAY_WRITE));
    no_repository(on_device.changed_elsewhere(MAY_WRITE).map(drop));
    no_repository(
        on_device
            .apply(MAY_WRITE, &writes(&[("b.json", "{}")]), "")
            .map(drop),
    );
    let kept = keep(
        &on_device,
        Some(MAY_WRITE),
        &writes(&[("b.json", "{}")]),
        "",
        "",
        None,
    );
    let commit = kept.unwrap().commit;
    assert_eq!(git(&root.join("copy"), &["rev-parse", "main"]), commit);
    assert_eq!(
        on_device.read(ALL).unwrap().len(),
        on_device_files(&held) + 1
    );
    assert!(!root.join("waiting.json").exists());
    assert_eq!(server.head(), on_server);
}

/// The store with another repository's address over the same directory.
fn store_of_another(root: &Path, server: &Server) -> crate::GitStore {
    store(root, &server.url().replace("data.git", "another.git"))
}

#[test]
fn saves_waiting_that_are_commits_stay_and_are_sent_once_connected_again() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let root = root.path();
    let on_server = server.head();
    for path in ["a.json", "b.json"] {
        keep(&store, None, &writes(&[(path, "{}")]), path, "", None).unwrap();
    }
    assert_eq!(store.waiting().unwrap().saves.len(), 2);
    let (held, tip) = (held(root), git(&root.join("copy"), &["rev-parse", "main"]));
    store.disconnect().unwrap();
    is_started_here(root, &held);
    assert_eq!(server.head(), on_server);

    store.connect(MAY_WRITE, &mut |_| {}).unwrap();
    assert_eq!(server.head(), tip);
    let waiting = store.waiting().unwrap();
    assert!(waiting.saves.is_empty() && waiting.disagreement.is_none());
    assert_eq!(store.read(ALL).unwrap().len(), on_device_files(&held));
}

/// How many files `held` names.
fn on_device_files(held: &str) -> usize {
    held.lines().filter(|line| line.contains(" blob ")).count()
}

/// Each refusal is a kind of `Error` of its own, which `may_disconnect` tells
/// ahead, and neither changes anything (git-data-store#54).
#[test]
fn what_a_disconnect_would_lose_is_refused_and_nothing_changes() {
    let cases = [
        "to be tried",
        "in question",
        "disagreement",
        "in doubt",
        "moved on",
        "behind",
        "commit not here",
        "found damaged",
        "another repository's",
        "no copy",
    ];
    for case in cases {
        let server = Server::start();
        let (store, root) = fetched(&server.url());
        let root = root.path();
        let kept = |path: &str, token: Option<&str>| {
            keep(&store, token, &writes(&[(path, "{}")]), path, path, None).unwrap()
        };
        let mut asked = None;
        match case {
            "to be tried" => {
                kept("a.json", None);
                kept("b.json", None);
                assert_eq!(store.start_again().unwrap().len(), 2);
            }
            "in question" => {
                kept("a.json", None);
                Server::move_on(&server.repo());
                let replayed = store.replay_apart(MAY_WRITE, 3, &Asks).unwrap();
                assert_eq!(replayed.in_question.len(), 1);
            }
            "disagreement" => {
                kept("a.json", None);
                fs::remove_file(root.join("copy/refs/remotes/origin/main")).unwrap();
                assert!(store.waiting().unwrap().disagreement.is_some());
            }
            // Saves waiting on what the server's branch has moved past.
            "moved on" => {
                kept("a.json", None);
                Server::move_on(&server.repo());
                refresh(&store).unwrap();
                assert_eq!(store.waiting().unwrap().saves.len(), 1);
            }
            // Nothing waiting, and the branch behind a save pushed, as when
            // `apply` could not show it.
            "behind" => {
                let before = git(&root.join("copy"), &["rev-parse", "main"]);
                kept("a.json", Some(MAY_WRITE));
                git(
                    &root.join("copy"),
                    &["update-ref", "refs/heads/main", &before],
                );
                assert!(store.waiting().unwrap().disagreement.is_none());
            }
            "in doubt" => {
                server.before_next_push(|| false);
                let kept = kept("a.json", Some(MAY_WRITE));
                assert!(matches!(kept.not_sent, Some(Error::Unreachable(_))));
                assert!(store.waiting().unwrap().in_doubt);
            }
            // A save whose commit went with a copy that was replaced: the
            // branch is not on it, and the file names one that is not here.
            "commit not here" => {
                let before = git(&root.join("copy"), &["rev-parse", "main"]);
                let commit = kept("a.json", None).commit;
                git(
                    &root.join("copy"),
                    &["update-ref", "refs/heads/main", &before],
                );
                let file = fs::read_to_string(root.join("waiting.json")).unwrap();
                let gone = "1".repeat(commit.len());
                fs::write(root.join("waiting.json"), file.replace(&commit, &gone)).unwrap();
                let waiting = store.waiting().unwrap();
                assert!(waiting.disagreement.is_none() && waiting.saves.len() == 1);
            }
            // The note a save leaves, which nothing a host reads says.
            "found damaged" => {
                kept("a.json", None);
                fs::write(root.join("copy/damaged"), "").unwrap();
            }
            "another repository's" => asked = Some(store_of_another(root, &server)),
            _ => {
                for entry in fs::read_dir(root).unwrap() {
                    let path = entry.unwrap().path();
                    match path.is_dir() {
                        true => fs::remove_dir_all(path).unwrap(),
                        false => fs::remove_file(path).unwrap(),
                    }
                }
            }
        }
        let asked = asked.as_ref().unwrap_or(&store);
        let (before, waiting) = (snapshot(root), store.waiting());
        let told = asked.may_disconnect();
        assert_eq!(snapshot(root), before, "{case}");
        let refused = asked.disconnect();
        assert_eq!(told, refused, "{case}");
        let kind = match &refused {
            Err(Error::SavesNotInHistory { saves, .. }) => format!("{saves} not in history"),
            Err(Error::Disagreement(_)) => "disagreement".to_string(),
            Err(Error::InDoubt(_)) => "in doubt".to_string(),
            Err(Error::NotOnServersBranch(_)) => "not on the server's branch".to_string(),
            Err(Error::CommitNotHere(_)) => "commit not here".to_string(),
            Err(Error::Damaged { .. }) => "damaged".to_string(),
            Err(Error::OtherRepository(_)) => "another repository's".to_string(),
            Err(Error::NoCopy(_)) => "no copy".to_string(),
            refused => panic!("{case}: {refused:?}"),
        };
        let expected = match case {
            "to be tried" => "2 not in history",
            "in question" => "1 not in history",
            "moved on" | "behind" => "not on the server's branch",
            "found damaged" => "damaged",
            case => case,
        };
        assert_eq!(kind, expected, "{refused:?}");
        assert_eq!(snapshot(root), before, "{case}");
        assert_eq!(store.waiting(), waiting, "{case}");
    }
}

/// A copy that may be disconnected is told so, and so is one where it would
/// be done already, or finished: nothing is changed by asking.
#[test]
fn a_copy_that_may_be_disconnected_is_told_so() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let root = root.path();
    keep(&store, None, &writes(&[("a.json", "{}")]), "", "", None).unwrap();
    let before = snapshot(root);
    store.may_disconnect().unwrap();
    assert_eq!(snapshot(root), before);
    assert!(matches!(
        on_device(root).may_disconnect(),
        Err(Error::NoRepository(_))
    ));

    stopped_at("disconnect: journal written", || store.disconnect());
    store.may_disconnect().unwrap();
    store.disconnect().unwrap();
    store.may_disconnect().unwrap();
}

/// Where the disk won't let the journal be written, a disconnect is the
/// disk's error, and nothing changes: `may_disconnect` can't know it ahead.
#[test]
fn a_disconnect_the_disk_wont_write_is_the_disks_error() {
    use std::os::unix::fs::PermissionsExt;
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let root = root.path();
    keep(&store, None, &writes(&[("a.json", "{}")]), "", "", None).unwrap();
    let mode = |mode| fs::set_permissions(root, fs::Permissions::from_mode(mode)).unwrap();
    mode(0o555);
    if fs::write(root.join("probe"), "").is_ok() {
        mode(0o755);
        eprintln!("skipped: run as root, which writes any directory");
        return;
    }
    let before = snapshot(root);
    let told = store.may_disconnect();
    let refused = store.disconnect();
    mode(0o755);
    told.unwrap();
    assert!(matches!(refused, Err(Error::Disk(_))), "{refused:?}");
    assert_eq!(snapshot(root), before);
    store.disconnect().unwrap();
}

#[test]
fn a_disconnect_killed_at_each_step_is_finished_by_disconnecting_again() {
    let points = [
        "disconnect: journal written",
        "disconnect: server's refs removed",
        "disconnect: address removed",
    ];
    for point in points {
        let server = Server::start();
        let (store, root) = fetched(&server.url());
        let root = root.path();
        keep(&store, None, &writes(&[("a.json", "{}")]), "", "", None).unwrap();
        let (held, on_server) = (held(root), server.head());
        stopped_at(point, || store.disconnect());

        // Still a repository's copy, which nothing else reads or writes.
        let on_device = on_device(root);
        let told = |answer: Result<(), Error>| match answer {
            Err(Error::Disconnecting { url, why }) => {
                assert_eq!(url, server.url(), "{point}");
                assert!(why.contains("disconnect again"), "{point}: {why}");
            }
            answer => panic!("{point}: {answer:?}"),
        };
        told(on_device.read(ALL).map(drop));
        told(on_device.start());
        told(store.read(ALL).map(drop));
        told(store.waiting().map(drop));
        told(store.start_again().map(drop));
        told(refresh(&store));
        told(store.connect(MAY_WRITE, &mut |_| {}));
        told(keep(&store, None, &writes(&[("b.json", "{}")]), "", "", None).map(drop));
        assert!(!on_device.holds_repository(), "{point}");

        store.disconnect().unwrap();
        is_started_here(root, &held);
        assert_eq!(server.head(), on_server, "{point}");
    }
}

#[test]
fn a_copy_whose_connect_was_stopped_is_connected_then_disconnected() {
    let server = Server::start();
    let (url, repo) = empty(&server);
    let root = tempdir().unwrap();
    let root = root.path();
    let history = started(root);
    let held = held(root);
    stopped_at("connect: journal written", || {
        store(root, &url).connect(MAY_WRITE, &mut |_| {})
    });
    store(root, &url).disconnect().unwrap();
    is_started_here(root, &held);
    let on_server = git(&repo, &["rev-list", "--reverse", "main"]);
    assert_eq!(on_server.lines().collect::<Vec<_>>(), history);
}
