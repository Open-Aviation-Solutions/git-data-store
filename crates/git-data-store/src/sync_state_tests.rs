// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The one sync state a host shows, put together from what the copy here is
//! and what waits (git-data-store#50).

use std::fs;
use std::path::Path;

use serde_json::json;
use tempfile::tempdir;

use crate::connect_tests::{on_device, started};
use crate::testing::{fetched, keep, writes, Server, MAY_WRITE};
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
    assert_eq!(crate::testing::store(root, url).sync_state().unwrap(), here);
    let SyncState {
        state,
        waiting,
        in_question,
        fetched,
        backed_up,
    } = here;
    assert_eq!(
        (waiting, in_question, fetched, backed_up),
        (0, 0, None, None)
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
/// both counts; and saves to be tried are counted with those in question.
#[test]
fn in_question_or_to_be_tried_leads_saves_waiting() {
    let server = Server::start();
    let (store, _root) = fetched(&server.url());
    kept_here(&store, "asked.json");
    Server::move_on(&server.repo());
    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &Asks).unwrap();
    assert_eq!(replayed.in_question.len(), 1, "{replayed:?}");
    assert_eq!(state(&store), (SyncStateKind::InQuestion, 0, 1));
    kept_here(&store, "after.json");
    assert_eq!(state(&store), (SyncStateKind::InQuestion, 1, 1));

    let (store, _root) = fetched(&server.url());
    kept_here(&store, "one.json");
    kept_here(&store, "two.json");
    assert_eq!(store.start_again().unwrap().len(), 2);
    kept_here(&store, "three.json");
    assert_eq!(state(&store), (SyncStateKind::InQuestion, 1, 2));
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

/// As a host reads it: the state by its name, beside the counts and times,
/// null where there are none, and why beside a disagreement alone.
#[test]
fn the_answer_is_spelled_for_a_host() {
    let answer = |state, fetched| SyncState {
        state,
        waiting: 2,
        in_question: 1,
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
                "fetched": null,
                "backed_up": null,
            })
        );
    }
}
