// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Starting again only from what the person was warned of
//! (`GitStore::start_again_as_warned`, git-data-store#114).

use std::fs;
use std::path::Path;

use tempfile::TempDir;

use crate::connect_tests::{on_device, started};
use crate::testing::{fetched, git, keep, refresh, snapshot, store, writes, Server, MAY_WRITE};
use crate::{Error, GitStore, StartedAgain, LAST_FETCHED_NOT_KNOWN};

const SERVERS: &str = "refs/remotes/origin/main";

fn kept(store: &GitStore, path: &str) {
    keep(store, None, &writes(&[(path, "{}")]), path, path, None).unwrap();
}

/// What the person is warned of: the saves waiting, and the commit.
fn warned(store: &GitStore) -> (Vec<String>, Option<String>) {
    let saves = store.waiting().unwrap().saves;
    let ids = saves.into_iter().map(|save| save.id).collect();
    (ids, store.commit().ok())
}

fn again(
    store: &GitStore,
    (saves, at): &(Vec<String>, Option<String>),
) -> Result<StartedAgain, Error> {
    store.start_again_as_warned(saves, at.as_deref())
}

/// It is refused, and the copy, `waiting.json` and all else under `root` are
/// byte for byte as they were.
fn refused(
    store: &GitStore,
    root: &Path,
    from: &(Vec<String>, Option<String>),
) -> Result<StartedAgain, Error> {
    let before = snapshot(root);
    let answer = again(store, from);
    assert!(
        !matches!(answer, Ok(StartedAgain::Again(_))),
        "it started again"
    );
    assert!(snapshot(root) == before, "it changed something: {answer:?}");
    answer
}

fn lose_the_servers_ref(root: &Path) {
    git(&root.join("copy"), &["update-ref", "-d", SERVERS]);
}

/// Two saves waiting, which disagree with the copy: its branch was put back.
fn disagreeing(server: &Server) -> (GitStore, TempDir) {
    let (store, root) = fetched(&server.url());
    kept(&store, "one.json");
    kept(&store, "two.json");
    let copy = root.path().join("copy");
    git(&copy, &["update-ref", "refs/heads/main", SERVERS]);
    assert!(store.waiting().unwrap().disagreement.is_some());
    (store, root)
}

#[test]
fn from_the_same_saves_and_commit_it_starts_again_as_start_again_does() {
    let server = Server::start();
    let (store, _root) = disagreeing(&server);
    let from = warned(&store);
    let StartedAgain::Again(saves) = again(&store, &from).unwrap() else {
        panic!("it did not start again");
    };
    let ids: Vec<_> = saves.iter().map(|save| save.id.clone()).collect();
    assert_eq!(ids, from.0);
    assert!(saves.iter().all(|save| !save.committed));
    let waiting = store.waiting().unwrap();
    assert_eq!((waiting.disagreement, waiting.saves), (None, saves));
    // Pressed twice, or in two windows: they disagree no longer.
    let twice = again(&store, &warned(&store)).unwrap();
    assert_eq!(twice, StartedAgain::NotAsWarned);
}

/// Another window saved, dropped or sent one since the warning, or the records
/// moved: as what the person was warned of is then not what is here.
#[test]
fn from_other_saves_or_another_commit_nothing_changes() {
    let server = Server::start();
    let (store, root) = disagreeing(&server);
    let (saves, at) = warned(&store);
    let [one, two] = [saves[0].clone(), saves[1].clone()];
    for (since, was) in [
        ("added", vec![one.clone()]),
        (
            "dropped, or sent",
            vec![one.clone(), two.clone(), "another".to_string()],
        ),
        ("in another order", vec![two, one]),
        ("none before", vec![]),
    ] {
        let answer = refused(&store, root.path(), &(was, at.clone())).unwrap();
        assert_eq!(answer, StartedAgain::NotAsWarned, "{since}");
    }
    for was in [None, Some("1".repeat(40))] {
        let answer = refused(&store, root.path(), &(saves.clone(), was)).unwrap();
        assert_eq!(answer, StartedAgain::NotAsWarned);
    }
}

/// The same, with each made to happen over the copy: a disagreement that has
/// gone, a save added, and the same saves at another commit.
#[test]
fn what_another_window_did_since_the_warning_stops_it() {
    let server = Server::start();
    let (first, root) = disagreeing(&server);
    let from = warned(&first);
    let other = store(root.path(), &server.url());
    let ids = &from.0;

    // The disagreement goes, with the same saves: the branch is put back.
    let copy = root.path().join("copy");
    let file = fs::read_to_string(root.path().join("waiting.json")).unwrap();
    let file: serde_json::Value = serde_json::from_str(&file).unwrap();
    let tip = file["saves"][1]["commit"].as_str().unwrap();
    git(&copy, &["update-ref", "refs/heads/main", tip]);
    let gone = (ids.clone(), other.commit().ok());
    for from in [&from, &gone] {
        let answer = refused(&first, root.path(), from).unwrap();
        assert_eq!(answer, StartedAgain::NotAsWarned);
    }
    // Then it adds one, and they disagree again.
    let back = || {
        git(
            &copy,
            &["update-ref", "refs/heads/main", &format!("{tip}~2")],
        )
    };
    kept(&other, "three.json");
    back();
    assert_eq!(other.waiting().unwrap().saves.len(), 3);
    let answer = refused(&first, root.path(), &from).unwrap();
    assert_eq!(answer, StartedAgain::NotAsWarned);

    let three = other.waiting().unwrap().saves[2].id.clone();
    let StartedAgain::Again(_) = again(&other, &warned(&other)).unwrap() else {
        panic!("it did not start again");
    };
    other.drop_save(&three).unwrap();
    git(&copy, &["update-ref", "refs/heads/main", tip]);
    assert!(other.waiting().unwrap().disagreement.is_some());
    let now = warned(&other);
    assert_eq!(&now.0, ids);
    // The same saves, at another commit than that of the warning.
    let answer = refused(&first, root.path(), &from).unwrap();
    assert_eq!(answer, StartedAgain::NotAsWarned);
}

/// The test that git-data-store#114's decision rests on. With the server's ref
/// lost it is refused, by a kind that `start_again` doesn't answer there. A
/// refresh then ends that disagreement: it is gone, and the save is still to be
/// sent, or it is the one behind it, and the call goes ahead.
#[test]
fn with_the_servers_ref_lost_a_refresh_mends_it_and_then_it_goes_ahead() {
    for behind in [None, Some("the saves"), Some("the commits")] {
        let server = Server::start();
        let (store, root) = match behind {
            Some("the saves") => disagreeing(&server),
            _ => {
                let (store, root) = fetched(&server.url());
                kept(&store, "one.json");
                (store, root)
            }
        };
        if behind == Some("the commits") {
            fs::remove_file(root.path().join("waiting.json")).unwrap();
        }
        lose_the_servers_ref(root.path());
        let why = |store: &GitStore| store.waiting().unwrap().disagreement;
        assert_eq!(why(&store).as_deref(), Some(LAST_FETCHED_NOT_KNOWN));
        let error = refused(&store, root.path(), &warned(&store)).unwrap_err();
        assert!(matches!(error, Error::Disagreement(_)), "{error:?}");
        assert!(matches!(store.start_again(), Err(Error::Other(_))));

        let saves = warned(&store).0;
        refresh(&store).unwrap();
        assert_eq!(warned(&store).0, saves, "{behind:?}: a save was lost");
        assert_eq!(why(&store).is_some(), behind.is_some(), "{behind:?}");
        let answer = again(&store, &warned(&store)).unwrap();
        match behind {
            None => {
                assert_eq!(answer, StartedAgain::NotAsWarned);
                store.send(MAY_WRITE).unwrap();
                assert!(store.waiting().unwrap().saves.is_empty());
            }
            Some(_) => {
                let StartedAgain::Again(again) = answer else {
                    panic!("{behind:?}: it did not start again");
                };
                assert_eq!(again.len(), saves.len(), "{behind:?}");
                assert_eq!(why(&store), None, "{behind:?}");
            }
        }
    }
}

#[test]
fn with_a_push_in_doubt_it_is_refused_as_start_again_is() {
    let server = Server::start();
    for ref_is_lost in [false, true] {
        let (store, root) = fetched(&server.url());
        server.before_next_push(|| false);
        let change = writes(&[("late.json", "{}")]);
        keep(&store, Some(MAY_WRITE), &change, "late", "late", None).unwrap();
        let copy = root.path().join("copy");
        git(&copy, &["update-ref", "refs/heads/main", SERVERS]);
        if ref_is_lost {
            lose_the_servers_ref(root.path());
        }
        let error = refused(&store, root.path(), &warned(&store)).unwrap_err();
        assert!(matches!(error, Error::InDoubt(_)), "{error:?}");
    }
}

/// A copy known to be damaged is left whole, for the refresh that replaces it
/// and keeps it once the person was asked: also where a save alone met the
/// damage, which `start_again` doesn't look for.
#[test]
fn over_a_copy_known_to_be_damaged_nothing_changes() {
    let server = Server::start();
    let (store, root) = disagreeing(&server);
    let from = warned(&store);
    let copy = root.path().join("copy");
    fs::write(copy.join(crate::DAMAGED), "").unwrap();
    let error = refused(&store, root.path(), &from).unwrap_err();
    assert!(matches!(error, Error::Damaged(_)), "{error:?}");
    assert_eq!(store.start_again().unwrap().len(), 2);

    // It can't be read, so there is no commit to be warned of.
    let (store, root) = disagreeing(&server);
    let copy = root.path().join("copy");
    git(&copy, &["update-ref", "-d", "refs/heads/main"]);
    let from = warned(&store);
    assert_eq!(from.1, None);
    let error = refused(&store, root.path(), &from).unwrap_err();
    assert!(matches!(error, Error::Damaged(_)), "{error:?}");
    assert!(store.take_replaced().is_none());
}

/// Nothing disagrees with no copy, or with one started on the device.
#[test]
fn with_no_repositorys_copy_here_there_is_nothing_to_start_again() {
    let server = Server::start();
    let (store, root) = disagreeing(&server);
    let from = warned(&store);
    fs::remove_dir_all(root.path().join("copy")).unwrap();
    let answer = refused(&store, root.path(), &from).unwrap();
    assert_eq!(answer, StartedAgain::NotAsWarned);

    let root = tempfile::tempdir().unwrap();
    started(root.path());
    let store = on_device(root.path());
    let from = (vec![], store.commit().ok());
    let answer = refused(&store, root.path(), &from).unwrap();
    assert_eq!(answer, StartedAgain::NotAsWarned);
}
