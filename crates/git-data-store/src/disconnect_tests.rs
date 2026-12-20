// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A repository's copy disconnected, and kept as one started on the device
//! (git-data-store#39).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use tempfile::tempdir;

use crate::connect_tests::{empty, on_device, started};
use crate::testing::{fetched, git, keep, refresh, stopped_at, store, writes, Server, MAY_WRITE};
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

/// Every file under `directory`, with what it holds.
fn snapshot(directory: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = BTreeMap::new();
    for entry in fs::read_dir(directory).unwrap().flatten() {
        let path = entry.path();
        match entry.file_type().unwrap().is_dir() {
            true => files.extend(snapshot(&path)),
            false => {
                files.insert(path.clone(), fs::read(&path).unwrap());
            }
        }
    }
    files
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

#[test]
fn what_a_disconnect_would_lose_is_refused_and_nothing_changes() {
    let cases = [
        "to be tried",
        "in question",
        "disagreement",
        "in doubt",
        "moved on",
        "behind",
    ];
    for case in cases {
        let server = Server::start();
        let (store, root) = fetched(&server.url());
        let root = root.path();
        let kept = |path: &str, token: Option<&str>| {
            keep(&store, token, &writes(&[(path, "{}")]), path, path, None).unwrap()
        };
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
            _ => {
                server.before_next_push(|| false);
                let kept = kept("a.json", Some(MAY_WRITE));
                assert!(matches!(kept.not_sent, Some(Error::Unreachable(_))));
                assert!(store.waiting().unwrap().in_doubt);
            }
        }
        let (before, waiting) = (snapshot(root), store.waiting().unwrap());
        let refused = store.disconnect();
        match case {
            "to be tried" => assert!(
                matches!(refused, Err(Error::SavesNotInHistory { saves: 2, .. })),
                "{refused:?}"
            ),
            "in question" => assert!(
                matches!(refused, Err(Error::SavesNotInHistory { saves: 1, .. })),
                "{refused:?}"
            ),
            "disagreement" => assert!(
                matches!(&refused, Err(Error::Other(why)) if why.contains("start again")),
                "{refused:?}"
            ),
            "in doubt" => assert!(
                matches!(&refused, Err(Error::Other(why)) if why.contains("may still")),
                "{refused:?}"
            ),
            _ => assert!(
                matches!(&refused, Err(Error::Other(why)) if why.contains("refresh, and replay")),
                "{case}: {refused:?}"
            ),
        }
        assert_eq!(snapshot(root), before, "{case}");
        assert_eq!(store.waiting().unwrap(), waiting, "{case}");
    }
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
