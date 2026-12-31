// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Starting again only from what the person was warned of
//! (`GitStore::start_again_as_warned`, git-data-store#114).

use std::fs;
use std::path::Path;

use tempfile::TempDir;

use crate::connect_tests::{on_device, started};
use crate::testing::{
    fetched, git, keep, refresh, snapshot, store, when_at, writes, Made, Server, MAY_WRITE,
};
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

fn lose_the_branch(root: &Path) {
    git(&root.join("copy"), &["update-ref", "-d", "refs/heads/main"]);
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
fn with_the_servers_ref_lost_and_nothing_waiting_a_refresh_shows_what_it_fetched() {
    // Whether the server moved on, there are commits here that it lacks, or a save
    // waits; and whether what was fetched is then shown, and they still disagree.
    for (moved_on, unsent, waits, shows, disagree) in [
        (true, false, false, true, false),
        (false, false, false, true, false),
        (true, true, false, false, true),
        (false, true, false, false, true),
        (true, true, true, false, false),
    ] {
        let state = format!("moved on: {moved_on}, unsent: {unsent}, waits: {waits}");
        let server = Server::start();
        let (store, root) = fetched(&server.url());
        if unsent {
            kept(&store, "one.json");
        }
        if !waits {
            fs::remove_file(root.path().join("waiting.json")).unwrap();
        }
        lose_the_servers_ref(root.path());
        let before = warned(&store);
        let why = store.waiting().unwrap().disagreement;
        assert_eq!(why.as_deref(), Some(LAST_FETCHED_NOT_KNOWN), "{state}");
        if moved_on {
            Server::move_on(&server.repo());
        }

        refresh(&store).unwrap();
        let at = if shows { Some(server.head()) } else { before.1 };
        assert_eq!(warned(&store), (before.0, at), "{state}");
        let there = git(&root.path().join("copy"), &["rev-parse", SERVERS]);
        assert_eq!(there, server.head(), "{state}");
        let waiting = store.waiting().unwrap();
        assert_eq!(waiting.disagreement.is_some(), disagree, "{state}");
        assert!(waiting.fetched.is_some(), "{state}");
        if shows {
            assert_eq!(waiting.backed_up, waiting.fetched, "{state}");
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

    // It can't be read, whether or not the server's ref is lost too: also as
    // warned of before that.
    for both in [false, true] {
        let (store, root) = disagreeing(&server);
        let before = warned(&store);
        lose_the_branch(root.path());
        if both {
            lose_the_servers_ref(root.path());
        }
        for from in [&before, &warned(&store)] {
            let error = refused(&store, root.path(), from).unwrap_err();
            assert!(matches!(error, Error::Damaged(_)), "{both}: {error:?}");
        }
        assert!(store.take_replaced().is_none());
    }
}

/// The table in the crate's instructions, but for a copy started here (below):
/// given just what `waiting` and `commit` answer there, what it answers. A row is
/// the state, what is done for it (by what waits: nothing, a save, or one in doubt),
/// whether there is then anything to warn of, whether there is a commit, and the answer.
#[test]
fn in_each_state_it_answers_by_what_waiting_and_commit_answer() {
    let server = Server::start();
    let nothing = |_: &Path| {};
    let no_copy = |root: &Path| fs::remove_dir_all(root.join("copy")).unwrap();
    let noted = |root: &Path| fs::write(root.join("copy").join(crate::DAMAGED), "").unwrap();
    let lose_both_refs = |root: &Path| {
        lose_the_branch(root);
        lose_the_servers_ref(root);
    };
    let lose = |root: &Path, object: &str| {
        let id = git(&root.join("copy"), &["rev-parse", object]);
        let (directory, file) = id.split_at(2);
        fs::remove_file(root.join("copy/objects").join(directory).join(file)).unwrap();
    };
    let lose_the_commit = |root: &Path| lose(root, "refs/heads/main");
    let lose_its_files = |root: &Path| lose(root, "refs/heads/main^{tree}");
    // Fetched anew while the repository has no commit.
    let of_none = |root: &Path| {
        let head = server.head();
        git(&server.repo(), &["update-ref", "-d", "refs/heads/main"]);
        no_copy(root);
        refresh(&store(root, &server.url())).unwrap();
        git(&server.repo(), &["update-ref", "refs/heads/main", &head]);
    };
    // As where the file is of before its commit was made.
    let in_question = |root: &Path| {
        let file = root.join("waiting.json");
        let mut record: serde_json::Value =
            serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        record["saves"][0]["commit"] = serde_json::Value::Null;
        record["saves"][0]["in_question"] = true.into();
        fs::write(&file, record.to_string()).unwrap();
    };
    let put_back = |root: &Path| {
        git(
            &root.join("copy"),
            &["update-ref", "refs/heads/main", SERVERS],
        );
    };
    let put_back_and_noted = |root: &Path| {
        put_back(root);
        noted(root);
    };
    let put_back_and_lose = |root: &Path| {
        put_back(root);
        lose_the_servers_ref(root);
    };
    let lose_the_file = |root: &Path| fs::remove_file(root.join("waiting.json")).unwrap();
    let cut_the_file = |root: &Path| fs::write(root.join("waiting.json"), "{").unwrap();
    let (no, yes) = (false, true);
    type Row<'a> = (&'a str, &'a dyn Fn(&Path), bool, bool, &'a str);
    // By what waits.
    let none: &[Row] = &[
        ("as it was", &nothing, no, yes, "not as warned"),
        ("no copy", &no_copy, no, no, "not as warned"),
        ("of no commit", &of_none, no, no, "not as warned"),
        ("neither ref", &lose_both_refs, no, no, "not as warned"),
        ("no branch", &lose_the_branch, no, no, "damaged"),
        (
            "no server's ref",
            &lose_the_servers_ref,
            yes,
            yes,
            "disagreement",
        ),
    ];
    let one: &[Row] = &[
        ("as it was", &nothing, no, yes, "not as warned"),
        ("no copy", &no_copy, yes, no, "disagreement"),
        ("of no commit", &of_none, yes, no, "damaged"),
        ("no branch", &lose_the_branch, yes, no, "damaged"),
        ("neither ref", &lose_both_refs, yes, no, "damaged"),
        ("commit lost", &lose_the_commit, yes, yes, "damaged"),
        ("files lost", &lose_its_files, yes, yes, "damaged"),
        ("noted", &noted, no, yes, "damaged"),
        ("put back, noted", &put_back_and_noted, yes, yes, "damaged"),
        (
            "put back, no server's ref",
            &put_back_and_lose,
            yes,
            yes,
            "disagreement",
        ),
        ("put back", &put_back, yes, yes, "again"),
        ("no waiting.json", &lose_the_file, yes, yes, "again"),
        ("in question", &in_question, yes, yes, "again"),
        ("waiting.json cut", &cut_the_file, no, yes, "other"),
    ];
    let in_doubt: &[Row] = &[
        ("as it was", &nothing, no, yes, "not as warned"),
        ("no copy", &no_copy, yes, no, "disagreement"),
        ("neither ref", &lose_both_refs, yes, no, "damaged"),
        (
            "no server's ref",
            &lose_the_servers_ref,
            yes,
            yes,
            "in_doubt",
        ),
        ("put back", &put_back, yes, yes, "in_doubt"),
        ("in question", &in_question, yes, yes, "in_doubt"),
    ];
    let rows = [(no, no, none), (yes, no, one), (yes, yes, in_doubt)];
    let rows = rows
        .iter()
        .flat_map(|(saves, in_doubt, rows)| rows.iter().map(move |row| (*saves, *in_doubt, row)));
    for (saves, in_doubt, &(state, make, disagrees, has_commit, expected)) in rows {
        let state = format!("{state}, saves: {saves}, in doubt: {in_doubt}");
        let (store, root) = fetched(&server.url());
        if in_doubt {
            server.before_next_push(|| false);
        }
        if saves {
            let (token, change) = (in_doubt.then_some(MAY_WRITE), writes(&[("a.json", "{}")]));
            keep(&store, token, &change, "a", "a", None).unwrap();
        }
        make(root.path());

        let waiting = store.waiting();
        let from = match &waiting {
            Ok(waiting) => {
                assert_eq!(waiting.disagreement.is_some(), disagrees, "{state}");
                assert_eq!(waiting.in_doubt, in_doubt, "{state}");
                warned(&store)
            }
            Err(error) => {
                assert_eq!(error.kind(), expected, "{state}");
                (vec![], store.commit().ok())
            }
        };
        let branch = || git(&root.path().join("copy"), &["rev-parse", "refs/heads/main"]);
        assert_eq!(from.1, has_commit.then(branch), "{state}");
        let answer = match expected {
            "again" => again(&store, &from),
            _ => refused(&store, root.path(), &from),
        };
        let answer = match &answer {
            Ok(StartedAgain::Again(saves)) => {
                assert!(saves.iter().map(|save| &save.id).eq(&from.0), "{state}");
                "again"
            }
            Ok(StartedAgain::NotAsWarned) => "not as warned",
            Err(error) => error.kind(),
        };
        assert_eq!(answer, expected, "{state}");
    }
}

/// The copy went since the warning, so there is another to show, of the saves
/// and no commit. From that one, the answer is to refresh first, which takes a
/// copy, and nothing is lost.
#[test]
fn with_no_copy_and_a_save_waiting_it_says_to_refresh_first() {
    let server = Server::start();
    let (store, root) = disagreeing(&server);
    let from = warned(&store);
    fs::remove_dir_all(root.path().join("copy")).unwrap();
    let answer = refused(&store, root.path(), &from).unwrap();
    assert_eq!(answer, StartedAgain::NotAsWarned);
    let now = warned(&store);
    assert_eq!(now, (from.0.clone(), None));
    let error = refused(&store, root.path(), &now).unwrap_err();
    assert!(matches!(error, Error::Disagreement(_)), "{error:?}");
    assert!(error.why().contains("refresh first"), "{error:?}");
    refresh(&store).unwrap();
    let waiting = store.waiting().unwrap();
    assert_eq!((waiting.disagreement, warned(&store).0), (None, from.0));
}

/// Neither no commit nor another one: that it could not be read.
#[test]
fn where_the_commit_cant_be_read_that_is_the_error() {
    let server = Server::start();
    for shown in [true, false] {
        let (store, root) = disagreeing(&server);
        let (saves, at) = warned(&store);
        let head = root.path().join("copy/HEAD");
        when_at("start again as warned: commit read", move || {
            fs::remove_file(&head).unwrap();
            std::os::unix::fs::symlink(&head, &head).unwrap();
        });
        let error = again(&store, &(saves, at.filter(|_| shown))).unwrap_err();
        assert!(matches!(error, Error::Disk(_)), "{error:?}");
    }
}

/// A save or a replay refused for a disagreement says to start again only where
/// that isn't refused too: not where the server's ref is lost, a push is in doubt,
/// or the repository has no commit.
#[test]
fn a_save_refused_for_a_disagreement_says_the_way_out() {
    let server = Server::start();
    let (store, root) = disagreeing(&server);
    let why = || store.send(MAY_WRITE).unwrap_err().why().to_string();
    assert!(why().contains(": start again from"), "{}", why());
    lose_the_servers_ref(root.path());
    assert!(why().contains(": refresh first"), "{}", why());

    let (store, root) = fetched(&server.url());
    server.before_next_push(|| false);
    let change = writes(&[("late.json", "{}")]);
    keep(&store, Some(MAY_WRITE), &change, "late", "late", None).unwrap();
    git(
        &root.path().join("copy"),
        &["update-ref", "refs/heads/main", SERVERS],
    );
    let error = store.send(MAY_WRITE).unwrap_err();
    assert!(error.why().contains(": refresh first"), "{error:?}");
    assert!(!error.why().contains("start again"), "{error:?}");

    let (store, root) = fetched(&server.url());
    kept(&store, "one.json");
    fs::remove_dir_all(root.path().join("copy")).unwrap();
    git(&server.repo(), &["update-ref", "-d", "refs/heads/main"]);
    let error = store
        .replay_apart(MAY_WRITE, 1, &Made(&change, "late"))
        .unwrap_err();
    assert!(matches!(error, Error::Disagreement(_)), "{error:?}");
    assert!(!error.why().contains("start again"), "{error:?}");
}

/// One started on the device has nothing to disagree with. Under a store with
/// an address, it fails as `waiting` does.
#[test]
fn over_a_copy_started_here_there_is_nothing_to_start_again() {
    let root = tempfile::tempdir().unwrap();
    started(root.path());
    let device = on_device(root.path());
    let from = (vec![], device.commit().ok());
    let answer = refused(&device, root.path(), &from).unwrap();
    assert_eq!(answer, StartedAgain::NotAsWarned);

    let store = store(root.path(), "http://localhost/data.git");
    let error = refused(&store, root.path(), &from).unwrap_err();
    assert_eq!(error, store.waiting().unwrap_err());

    // Damaged, and with no address: there is nothing to refresh it from.
    fs::remove_file(root.path().join("copy").join(crate::KEEPS_SAVES)).unwrap();
    let error = refused(&device, root.path(), &from).unwrap_err();
    assert!(matches!(error, Error::Damaged(_)), "{error:?}");
    assert_eq!(error, device.waiting().unwrap_err());
}
