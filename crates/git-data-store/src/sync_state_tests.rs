// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The one sync state a host shows, put together from what the copy here is
//! and what waits (git-data-store#50).

use std::fs;
use std::path::Path;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use serde_json::json;
use tempfile::tempdir;

use crate::connect_tests::{empty, on_device, started};
use crate::testing::{fetched, git, keep, refresh, store, writes, Server, MAY_WRITE};
use crate::{
    Error, Files, GitStore, Question, QuestionKind, Replay, Replayed, SyncState, SyncStateKind,
    REPLAY_ROUNDS,
};

/// A use case that asks the person about every save it is given.
struct Asks;

impl Replay for Asks {
    fn replay(&self, _: &str, _: Option<&Files>, _: &Files) -> Replayed {
        Replayed::Ask(Question {
            kind: QuestionKind::Refused,
            why: "made up".to_string(),
            path: None,
            fields: Vec::new(),
            read_at: None,
            depends_on: None,
        })
    }
}

/// Keep a save here and send nothing: no token.
fn kept_here(store: &GitStore, path: &str) {
    keep(store, None, &writes(&[(path, "{}")]), path, path, None).unwrap();
}

/// The state, with how many saves wait to be sent and how many are in
/// question or to be tried.
fn state(store: &GitStore) -> (SyncStateKind, usize, usize) {
    let state = store.sync_state().unwrap();
    (state.state, state.waiting, state.in_question)
}

/// The state over a copy, to a store with no address and to one with `url`:
/// the same, as neither reads what waits for a copy that is not a
/// repository's. Its times are null.
fn without_a_repository(root: &Path, url: &str) -> SyncStateKind {
    let here = on_device(root).sync_state().unwrap();
    assert_eq!(store(root, url).sync_state().unwrap(), here);
    let SyncState {
        state,
        waiting,
        in_question,
        asks,
        fetched,
        backed_up,
    } = here;
    assert_eq!(
        (waiting, in_question, asks, fetched, backed_up),
        (0, 0, 0, None, None)
    );
    state
}

#[test]
fn damaged_none_and_on_this_device_whatever_the_settings_name() {
    let server = Server::start();
    let url = server.url();
    let root = tempdir().unwrap();
    assert_eq!(without_a_repository(root.path(), &url), SyncStateKind::None);

    started(root.path());
    assert_eq!(
        without_a_repository(root.path(), &url),
        SyncStateKind::OnThisDevice
    );

    fs::remove_file(root.path().join("copy").join(crate::KEEPS_SAVES)).unwrap();
    assert_eq!(
        without_a_repository(root.path(), &url),
        SyncStateKind::Damaged
    );
}

#[test]
fn synced_and_waiting() {
    let server = Server::start();
    let (store, _root) = fetched(&server.url());
    let synced = store.sync_state().unwrap();
    assert_eq!(synced.state, SyncStateKind::Synced);
    assert!(
        synced.fetched.is_some() && synced.backed_up.is_some(),
        "{synced:?}"
    );

    kept_here(&store, "one.json");
    kept_here(&store, "two.json");
    let waiting = store.sync_state().unwrap();
    assert_eq!(
        (waiting.state, waiting.waiting, waiting.in_question),
        (SyncStateKind::Waiting, 2, 0)
    );
    // Beside the state, the same times as `waiting` answers.
    let detail = store.waiting().unwrap();
    assert_eq!(
        (waiting.fetched, waiting.backed_up),
        (detail.fetched, detail.backed_up)
    );
}

/// A send that the server hung up on may still arrive: in doubt, with the
/// save it sent still waiting.
#[test]
fn in_doubt_with_the_save_still_waiting() {
    let server = Server::start();
    let (store, _root) = fetched(&server.url());
    server.before_next_push(|| false);
    let kept = keep(
        &store,
        Some(MAY_WRITE),
        &writes(&[("late.json", "{}")]),
        "late",
        "late",
        None,
    );
    assert!(matches!(
        kept.unwrap().not_sent,
        Some(Error::Unreachable(_))
    ));
    assert_eq!(state(&store), (SyncStateKind::InDoubt, 1, 0));
}

/// A save in question with another committed after it is in question, with
/// both counts; and saves to be tried are counted with those in question, but
/// not among those that need an answer. One that needs an answer is counted
/// under a disagreement too, where it can't be answered.
#[test]
fn in_question_or_to_be_tried_leads_saves_waiting() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    kept_here(&store, "asked.json");
    Server::move_on(&server.repo());
    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &Asks).unwrap();
    assert_eq!(replayed.in_question.len(), 1, "{replayed:?}");
    assert_eq!(state(&store), (SyncStateKind::InQuestion, 0, 1));
    kept_here(&store, "after.json");
    assert_eq!(state(&store), (SyncStateKind::InQuestion, 1, 1));
    // The one after it is to be tried too now, and asks nothing.
    assert_eq!(store.start_again().unwrap().len(), 2);
    assert_eq!(state(&store), (SyncStateKind::InQuestion, 0, 2));
    assert_eq!(store.sync_state().unwrap().asks, 1);
    // The copy loses its branch.
    git(
        &root.path().join("copy"),
        &["update-ref", "-d", "refs/heads/main"],
    );
    let lost = store.sync_state().unwrap();
    assert!(
        matches!(lost.state, SyncStateKind::Disagreement { .. }),
        "{lost:?}"
    );
    assert_eq!(lost.asks, 1);
    let save = &replayed.in_question[0].save;
    let answer = store.in_place_of(Some(MAY_WRITE), save, None, str::to_string, &Asks);
    assert!(answer.is_err(), "{answer:?}");

    let (store, _root) = fetched(&server.url());
    kept_here(&store, "one.json");
    kept_here(&store, "two.json");
    assert_eq!(store.start_again().unwrap().len(), 2);
    kept_here(&store, "three.json");
    assert_eq!(state(&store), (SyncStateKind::InQuestion, 1, 2));
    assert_eq!(store.sync_state().unwrap().asks, 0);
}

/// The saves waiting and the copy disagree (a file of them brought back
/// from before the last save): a disagreement, with why, and the saves the
/// file names still counted.
#[test]
fn a_disagreement_with_saves_waiting_is_a_disagreement_with_the_count() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let file = root.path().join("waiting.json");
    kept_here(&store, "one.json");
    let before = fs::read(&file).unwrap();
    kept_here(&store, "two.json");
    fs::write(&file, before).unwrap();

    let why = store.waiting().unwrap().disagreement.unwrap();
    assert_eq!(state(&store), (SyncStateKind::Disagreement { why }, 1, 0));
}

/// With no copy, `none` where nothing of a repository's is kept beside it,
/// with the saves of the settings' repository counted where they are; and an
/// error where `none` would hide saves that would be lost: a repository's
/// kept with no address in the settings, another repository's, or a file of
/// them that can't be read.
#[test]
fn with_no_copy_it_is_none_unless_saves_kept_would_be_hidden() {
    let server = Server::start();
    let url = server.url();
    let (_, root) = fetched(&url);
    fs::remove_dir_all(root.path().join("copy")).unwrap();
    assert_eq!(
        state(&store(root.path(), &url)),
        (SyncStateKind::None, 0, 0)
    );
    let answer = on_device(root.path()).sync_state();
    assert!(
        matches!(&answer, Err(error) if error.why().contains("would be lost")),
        "{answer:?}"
    );

    let (there, root) = fetched(&url);
    kept_here(&there, "kept.json");
    fs::remove_dir_all(root.path().join("copy")).unwrap();
    assert_eq!(
        state(&store(root.path(), &url)),
        (SyncStateKind::None, 1, 0)
    );
    let elsewhere = url.replace("data.git", "elsewhere.git");
    let answer = store(root.path(), &elsewhere).sync_state();
    assert!(answer.is_err(), "{answer:?}");

    fs::write(root.path().join("waiting.json"), "{ not json").unwrap();
    let answer = store(root.path(), &url).sync_state();
    assert!(answer.is_err(), "{answer:?}");
}

/// A repository's copy whose branch can't be read (`HEAD` on a branch that
/// is not there, or the branch lost while the server's ref has a commit) is
/// `damaged`, and never `synced`; with a save waiting over it, that it can't
/// be read is the disagreement, with the count. One fetched from a
/// repository with no commit yet can be read: `synced`.
#[test]
fn a_repositorys_copy_that_cant_be_read_is_damaged() {
    let server = Server::start();
    let breaks: [fn(&Path); 2] = [
        |copy| fs::write(copy.join("HEAD"), "ref: refs/heads/gone\n").unwrap(),
        |copy| {
            git(copy, &["update-ref", "-d", "refs/heads/main"]);
        },
    ];
    for broken in breaks {
        let (there, root) = fetched(&server.url());
        broken(&root.path().join("copy"));
        assert_eq!(state(&there), (SyncStateKind::Damaged, 0, 0));

        let (there, root) = fetched(&server.url());
        kept_here(&there, "kept.json");
        broken(&root.path().join("copy"));
        let (state, waiting, in_question) = state(&there);
        assert!(
            matches!(&state, SyncStateKind::Disagreement { why } if why.contains("can't be read")),
            "{state:?}"
        );
        assert_eq!((waiting, in_question), (1, 0));
    }

    let (url, _) = empty(&server);
    let root = tempdir().unwrap();
    let there = store(root.path(), &url);
    refresh(&there).unwrap();
    assert!(!there.exists());
    assert_eq!(state(&there), (SyncStateKind::Synced, 0, 0));
}

/// With no ref of a server's branch, a branch at a commit that is missing, or
/// whose tree is, is `damaged` too: only a branch at no commit reads as an
/// empty repository's fetch.
#[test]
fn a_damaged_commit_with_no_servers_ref_is_damaged() {
    let server = Server::start();
    let missing = "0123456789abcdef0123456789abcdef01234567";
    let breaks: [fn(&Path, &str) -> String; 2] = [
        |_, missing| missing.to_string(),
        |copy, missing| {
            let commit =
                format!("tree {missing}\nauthor a <a> 0 +0000\ncommitter a <a> 0 +0000\n\nx\n");
            let arguments = [
                "hash-object",
                "-t",
                "commit",
                "-w",
                "--literally",
                "--stdin",
            ];
            crate::testing::feed_git(copy, &arguments, commit.as_bytes())
                .trim()
                .to_string()
        },
    ];
    for broken in breaks {
        let (there, root) = fetched(&server.url());
        let copy = root.path().join("copy");
        for name in git(
            &copy,
            &["for-each-ref", "--format=%(refname)", "refs/remotes/origin"],
        )
        .lines()
        {
            git(&copy, &["update-ref", "-d", "--no-deref", name]);
        }
        assert!(!crate::repository::holds_a_servers_ref(&copy).unwrap());
        let commit = broken(&copy, missing);
        git(&copy, &["update-ref", "-d", "refs/heads/main"]);
        fs::create_dir_all(copy.join("refs/heads")).unwrap();
        fs::write(copy.join("refs/heads/main"), format!("{commit}\n")).unwrap();
        assert_eq!(state(&there), (SyncStateKind::Damaged, 0, 0));
    }
}

/// A branch at no commit whose server's refs are kept in what is damaged
/// (`refs/remotes/origin` a file, `packed-refs` a directory) can't be read:
/// `damaged`, not an error, and after the disagreement where saves wait.
#[test]
fn damaged_ref_storage_is_damaged() {
    let server = Server::start();
    let breaks: [fn(&Path); 2] = [
        |copy| {
            let origin = copy.join("refs/remotes/origin");
            let _ = fs::remove_dir_all(&origin);
            fs::write(origin, "x\n").unwrap();
        },
        |copy| {
            let packed = copy.join("packed-refs");
            let _ = fs::remove_file(&packed);
            fs::create_dir(packed).unwrap();
        },
    ];
    for (broken, saves) in breaks.into_iter().flat_map(|it| [(it, false), (it, true)]) {
        let (there, root) = fetched(&server.url());
        if saves {
            kept_here(&there, "kept.json");
        }
        let copy = root.path().join("copy");
        git(&copy, &["update-ref", "-d", "refs/heads/main"]);
        broken(&copy);
        let (state, waiting, in_question) = state(&there);
        if saves {
            assert!(
                matches!(&state, SyncStateKind::Disagreement { why } if why.contains("can't be read")),
                "{state:?}"
            );
            assert_eq!((waiting, in_question), (1, 0));
        } else {
            assert_eq!(
                (state, waiting, in_question),
                (SyncStateKind::Damaged, 0, 0)
            );
        }
    }
}

/// Where the disk won't say whether the copy is there (a link that leads to
/// itself), with a save waiting, `waiting` and `sync_state` are errors, and
/// the copy is not taken for none, nor the save for a disagreement.
#[test]
fn a_copy_the_disk_wont_say_is_there_is_an_error() {
    let server = Server::start();
    let (there, root) = fetched(&server.url());
    kept_here(&there, "kept.json");
    let copy = root.path().join("copy");
    fs::rename(&copy, root.path().join("moved")).unwrap();
    std::os::unix::fs::symlink(&copy, &copy).unwrap();
    let (waiting, answer) = (there.waiting(), there.sync_state());
    assert!(matches!(waiting, Err(Error::Disk(_))), "{waiting:?}");
    assert!(matches!(answer, Err(Error::Disk(_))), "{answer:?}");
}

/// Asked from a refresh's `Progress`, which is called while the refresh holds
/// the copy (as a host drawing its icon might), it is an error, and does not
/// wait for the refresh for ever.
#[test]
fn asked_from_within_a_refresh_it_is_an_error_and_does_not_wait() {
    let server = Server::start();
    let url = server.url();
    let root = tempdir().unwrap();
    let path = root.path().to_path_buf();
    let (done, finished) = mpsc::channel();
    thread::spawn(move || {
        let there = store(&path, &url);
        let within = store(&path, &url);
        let mut answers = Vec::new();
        let refreshed = there.refresh(MAY_WRITE, &mut |_| answers.push(within.sync_state()));
        let _ = done.send((refreshed, answers));
    });
    let (refreshed, answers) = finished
        .recv_timeout(Duration::from_secs(60))
        .expect("it waited for the refresh");
    refreshed.unwrap();
    assert!(!answers.is_empty());
    for answer in answers {
        assert!(
            matches!(&answer, Err(Error::Other(why)) if why.contains("callback")),
            "{answer:?}"
        );
    }
    // Once the refresh is done, it answers.
    let there = store(root.path(), &server.url());
    assert_eq!(state(&there), (SyncStateKind::Synced, 0, 0));
}

/// Where the disk won't say whether a file is there (a link that leads to
/// itself), it is the error, and never a state.
#[test]
fn a_disk_that_wont_say_is_an_error() {
    let looped = |path: &Path| {
        let _ = fs::remove_file(path);
        std::os::unix::fs::symlink(path, path).unwrap();
    };
    let root = tempdir().unwrap();
    started(root.path());
    looped(&root.path().join("copy").join(crate::KEEPS_SAVES));
    let answer = on_device(root.path()).sync_state();
    assert!(answer.is_err(), "{answer:?}");

    let server = Server::start();
    let (store, root) = fetched(&server.url());
    looped(&root.path().join("waiting.json"));
    let answer = store.sync_state();
    assert!(answer.is_err(), "{answer:?}");
}

/// Where the system won't let what `can_be_read` reads be read, that is an
/// error, not a copy that can't be read: the objects, or a server's refs of a
/// copy whose branch is at no commit, with saves waiting or none (`waiting`
/// takes it for no disagreement either). Skipped as root, who reads it all.
#[test]
fn a_copy_the_system_wont_read_is_an_error_and_not_damaged() {
    use std::os::unix::fs::PermissionsExt;
    let mode = |path: &Path, mode| fs::set_permissions(path, fs::Permissions::from_mode(mode));
    let probe = tempdir().unwrap();
    mode(probe.path(), 0o000).unwrap();
    let as_root = fs::read_dir(probe.path()).is_ok();
    mode(probe.path(), 0o755).unwrap();
    if as_root {
        eprintln!("skipped: run as root, which reads any directory");
        return;
    }
    let server = Server::start();
    let unreadable = ["objects", "refs/remotes/origin"];
    for (directory, saves) in unreadable
        .into_iter()
        .flat_map(|it| [(it, false), (it, true)])
    {
        let (there, root) = fetched(&server.url());
        if saves {
            kept_here(&there, "kept.json");
        }
        let copy = root.path().join("copy");
        if directory == "refs/remotes/origin" {
            // The branch at no commit, so that the server's refs are read.
            git(&copy, &["update-ref", "-d", "refs/heads/main"]);
            let _ = fs::remove_file(copy.join("packed-refs"));
        }
        let directory = copy.join(directory);
        assert!(directory.is_dir(), "{directory:?}");
        mode(&directory, 0o000).unwrap();
        let (answer, waiting) = (there.sync_state(), there.waiting());
        mode(&directory, 0o755).unwrap();
        assert!(matches!(answer, Err(Error::Disk(_))), "{answer:?}");
        if directory.ends_with("objects") {
            assert!(matches!(waiting, Err(Error::Disk(_))), "{waiting:?}");
        }
    }
}

/// As a host reads it: the state by its name, beside the counts and times,
/// null where there are none, and why beside a disagreement alone.
#[test]
fn the_answer_is_spelled_for_a_host() {
    let answer = |state, fetched| SyncState {
        state,
        waiting: 2,
        in_question: 1,
        asks: 1,
        fetched,
        backed_up: None,
    };
    let why = "the saves waiting here can't be checked".to_string();
    assert_eq!(
        serde_json::to_value(answer(
            SyncStateKind::Disagreement { why },
            Some(1765800000)
        ))
        .unwrap(),
        json!({
            "state": "disagreement",
            "why": "the saves waiting here can't be checked",
            "waiting": 2,
            "in_question": 1,
            "asks": 1,
            "fetched": 1765800000,
            "backed_up": null,
        })
    );
    let names = [
        (SyncStateKind::Damaged, "damaged"),
        (SyncStateKind::None, "none"),
        (SyncStateKind::OnThisDevice, "on_this_device"),
        (SyncStateKind::InDoubt, "in_doubt"),
        (SyncStateKind::InQuestion, "in_question"),
        (SyncStateKind::Waiting, "waiting"),
        (SyncStateKind::Synced, "synced"),
    ];
    for (state, name) in names {
        assert_eq!(
            serde_json::to_value(answer(state, None)).unwrap(),
            json!({
                "state": name,
                "waiting": 2,
                "in_question": 1,
                "asks": 1,
                "fetched": null,
                "backed_up": null,
            })
        );
    }
}

/// A journal the disk would not let move the branch to a commit that is not
/// here leaves that commit unshown: it is a disagreement, not damage nor the
/// disk's error, and `start_again` is still the way out (git-data-store#54).
#[test]
fn a_journal_to_a_commit_not_here_unfinished_is_a_disagreement() {
    use std::os::unix::fs::PermissionsExt;
    let server = Server::start();
    let (there, root) = fetched(&server.url());
    let copy = root.path().join("copy");
    let origin = git(&copy, &["rev-parse", "refs/remotes/origin/main"]);
    let file = root.path().join("waiting.json");
    let mut record: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    record["journal"] = json!({
        "write": "start_again",
        "branch": "1".repeat(origin.len()),
        "origin": origin,
    });
    fs::write(&file, serde_json::to_vec(&record).unwrap()).unwrap();
    let heads = copy.join("refs/heads");
    let mode = |mode| fs::set_permissions(&heads, fs::Permissions::from_mode(mode)).unwrap();
    mode(0o555);
    if fs::write(heads.join("probe"), "").is_ok() {
        mode(0o755);
        eprintln!("skipped: run as root, which writes any directory");
        return;
    }
    let waiting = there.waiting();
    let answer = there.sync_state();
    let started_again = there.start_again();
    mode(0o755);
    assert!(waiting.unwrap().disagreement.is_some());
    let answer = answer.unwrap().state;
    assert!(
        matches!(answer, SyncStateKind::Disagreement { .. }),
        "{answer:?}"
    );
    assert!(started_again.unwrap().is_empty());
    assert_eq!(git(&copy, &["rev-parse", "main"]), origin);
    assert_eq!(state(&there).0, SyncStateKind::Synced);
}
