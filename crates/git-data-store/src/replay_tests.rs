// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Replaying the saves waiting, against a git server the test starts.

use std::fs;

use crate::testing::{fetched, git, writes, Server, MAY_WRITE};
use crate::{Error, Files, GitStore, Held, Replay, Replayed, Replays, WaitingSave, REPLAY_ROUNDS};

/// An application whose one use case adds the file its intent names.
#[derive(Default)]
struct App<'a> {
    /// The intent that no longer fits.
    refuses: Option<&'a str>,
    /// The intent that turns out to change nothing.
    changes_nothing: Option<&'a str>,
    /// Where another writer pushes first, each time it is asked.
    contended: Option<&'a Server>,
    /// The intents it was asked for, and whether each was shown the one before.
    asked: Vec<String>,
}

impl Replay for App<'_> {
    fn replay(&mut self, files: &Files, save: &WaitingSave) -> Replayed {
        self.asked.push(save.act.clone());
        if let Some(server) = self.contended {
            moves_on_before_the_next_push(server);
        }
        if self.refuses == Some(&save.act) {
            return Replayed::Held(format!("{} no longer fits", save.act));
        }
        if !files.list(&save.act).unwrap().is_empty() {
            return Replayed::SentAlready;
        }
        let changeset = match self.changes_nothing == Some(&save.act) {
            true => Default::default(),
            // What it writes is what it was made over.
            false => writes(&[(&save.act, &files.list("*.json").unwrap().join(" "))]),
        };
        Replayed::Keep {
            changeset,
            message: format!("Add {}", save.act),
            intent: save.act.clone(),
        }
    }
}

fn moves_on_before_the_next_push(server: &Server) {
    let repo = server.repo();
    server.before_next_push(move || {
        Server::move_on(&repo);
        true
    });
}

/// Keep a save for each path, made offline. Answers the store's names for them.
fn kept(store: &GitStore, paths: &[&str]) -> Vec<String> {
    let keep = |path: &&str| {
        let save = writes(&[(path, "offline")]);
        store.keep(None, &save, path, path, None).unwrap().save
    };
    paths.iter().map(keep).collect()
}

/// The saves waiting: each one's name, and whether it is a commit here.
fn waiting(store: &GitStore) -> Vec<(String, bool)> {
    let saves = store.waiting().unwrap().saves;
    saves.into_iter().map(|s| (s.id, s.committed)).collect()
}

/// The subjects of what the server's branch has since a commit, oldest first.
fn subjects(server: &Server, since: &str) -> String {
    let range = format!("{since}..main");
    git(
        &server.repo(),
        &["log", "--reverse", "--format=%s", "--first-parent", &range],
    )
}

#[test]
fn saves_are_replayed_in_order_over_the_servers_files_and_sent_in_one_push() {
    let server = Server::start();
    let (store, _root) = fetched(&server.url());
    kept(&store, &["a.json", "b.json"]);
    let elsewhere = Server::move_on(&server.repo());
    git(
        &server.repo(),
        &["config", "core.logAllRefUpdates", "always"],
    );

    let mut app = App::default();
    let replays = store.replay(MAY_WRITE, REPLAY_ROUNDS, &mut app).unwrap();
    assert_eq!(replays, Replays::default());
    assert_eq!(app.asked, ["a.json", "b.json"]);
    assert_eq!(subjects(&server, &elsewhere), "Add a.json\nAdd b.json");
    // Each was planned over the server's files and the saves before it.
    let text = |path| store.read(path).unwrap().remove(0).text;
    assert_eq!(text("a.json"), "elsewhere.json");
    assert_eq!(text("b.json"), "a.json elsewhere.json");
    let pushes = git(&server.repo(), &["reflog", "show", "--format=%H", "main"]);
    assert_eq!(pushes, server.head());
    assert!(waiting(&store).is_empty());

    // With none waiting, the application is asked nothing.
    let replays = store.replay(MAY_WRITE, REPLAY_ROUNDS, &mut app).unwrap();
    assert_eq!((replays, app.asked.len()), (Replays::default(), 2));
}

#[test]
fn a_save_on_the_server_already_or_with_nothing_to_do_is_dropped() {
    let server = Server::start();
    let (store, _root) = fetched(&server.url());
    kept(&store, &["a.json", "b.json", "c.json"]);
    // By another commit than the one here.
    let there = Server::change(&server.repo(), &[("a.json", "offline")]);

    let mut app = App {
        changes_nothing: Some("b.json"),
        ..Default::default()
    };
    let replays = store.replay(MAY_WRITE, REPLAY_ROUNDS, &mut app).unwrap();
    assert_eq!(replays, Replays::default());
    assert_eq!(subjects(&server, &there), "Add c.json");
    assert!(waiting(&store).is_empty());
}

#[test]
fn a_save_that_no_longer_fits_is_held_with_every_save_after_it() {
    let server = Server::start();
    let (store, _root) = fetched(&server.url());
    let saves = kept(&store, &["a.json", "b.json", "c.json"]);
    let elsewhere = Server::move_on(&server.repo());

    let mut app = App {
        refuses: Some("b.json"),
        ..Default::default()
    };
    let replays = store.replay(MAY_WRITE, REPLAY_ROUNDS, &mut app).unwrap();
    let held = Held {
        save: saves[1].clone(),
        why: "b.json no longer fits".to_string(),
    };
    assert_eq!((replays.held, replays.not_sent), (Some(held), None));
    assert_eq!(app.asked, ["a.json", "b.json"]);
    assert_eq!(subjects(&server, &elsewhere), "Add a.json");
    let behind = [(saves[1].clone(), false), (saves[2].clone(), false)];
    assert_eq!(waiting(&store), behind);

    // Once it fits, they go in order.
    let mut app = App::default();
    let replays = store.replay(MAY_WRITE, REPLAY_ROUNDS, &mut app).unwrap();
    assert_eq!(replays, Replays::default());
    assert_eq!(
        subjects(&server, &elsewhere),
        "Add a.json\nAdd b.json\nAdd c.json"
    );
}

#[test]
fn a_push_refused_as_another_writer_was_first_goes_round_again() {
    let server = Server::start();
    let (store, _root) = fetched(&server.url());
    let first = server.head();
    kept(&store, &["a.json", "b.json"]);
    moves_on_before_the_next_push(&server);

    let mut app = App::default();
    let replays = store.replay(MAY_WRITE, REPLAY_ROUNDS, &mut app).unwrap();
    assert_eq!(replays, Replays::default());
    assert_eq!(app.asked, ["a.json", "b.json", "a.json", "b.json"]);
    assert_eq!(
        subjects(&server, &first),
        "Made elsewhere\nAdd a.json\nAdd b.json"
    );
    assert!(waiting(&store).is_empty());
}

#[test]
fn at_the_limit_the_saves_are_still_waiting_and_shown() {
    for (rounds, asked) in [(0, 1), (1, 1), (REPLAY_ROUNDS, 3)] {
        let server = Server::start();
        let (store, _root) = fetched(&server.url());
        let saves = kept(&store, &["a.json"]);
        let mut app = App {
            contended: Some(&server),
            ..Default::default()
        };
        let replays = store.replay(MAY_WRITE, rounds, &mut app).unwrap();
        assert!(
            matches!(replays.not_sent, Some(Error::MovedOn(_))),
            "{replays:?}"
        );
        assert_eq!((replays.held, app.asked.len()), (None, asked));
        assert_eq!(waiting(&store), [(saves[0].clone(), true)]);
        assert_eq!(store.list("a.json").unwrap(), ["a.json"]);

        let last = server.head();
        let replays = store.replay(MAY_WRITE, 1, &mut App::default()).unwrap();
        assert_eq!(replays, Replays::default());
        assert_eq!(subjects(&server, &last), "Add a.json");
    }
}

/// Only a branch that moved on is worth another round.
#[test]
fn a_push_refused_for_another_reason_is_not_tried_again() {
    let server = Server::start();
    let (store, _root) = fetched(&server.url());
    let saves = kept(&store, &["a.json"]);
    server.refuse_pushes("not today");
    let mut app = App::default();
    let replays = store.replay(MAY_WRITE, REPLAY_ROUNDS, &mut app).unwrap();
    assert!(
        matches!(replays.not_sent, Some(Error::NotTaken(_))),
        "{replays:?}"
    );
    assert_eq!(app.asked.len(), 1);
    assert_eq!(waiting(&store), [(saves[0].clone(), true)]);
}

/// Neither a push in doubt nor saves that disagree with the copy are
/// replayed: nothing is asked of the application, or dropped, until a send
/// settles the one, and `start_again`, the person's decision, the other.
#[test]
fn a_push_in_doubt_or_a_disagreement_stops_it_before_anything_is_dropped() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let first = server.head();
    server.before_next_push(|| false);
    let save = writes(&[("a.json", "offline")]);
    store
        .keep(Some(MAY_WRITE), &save, "Add a.json", "a.json", None)
        .unwrap();
    let mut app = App::default();
    store
        .replay(MAY_WRITE, REPLAY_ROUNDS, &mut app)
        .unwrap_err();
    assert!(store.waiting().unwrap().in_doubt);
    assert_eq!(store.list("a.json").unwrap(), ["a.json"]);
    store.send(MAY_WRITE).unwrap();
    assert_eq!(subjects(&server, &first), "Add a.json");

    let sent = server.head();
    kept(&store, &["b.json"]);
    fs::remove_file(root.path().join("waiting.json")).unwrap();
    store
        .replay(MAY_WRITE, REPLAY_ROUNDS, &mut app)
        .unwrap_err();
    assert!(store.waiting().unwrap().disagreement.is_some());
    assert_eq!(store.list("b.json").unwrap(), ["b.json"]);
    assert!(app.asked.is_empty());
    store.start_again().unwrap();
    let replays = store.replay(MAY_WRITE, REPLAY_ROUNDS, &mut app).unwrap();
    assert_eq!(replays, Replays::default());
    assert_eq!(server.head(), sent);
}

#[test]
fn a_refresh_that_fails_leaves_the_saves_as_they_were() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let saves = kept(&store, &["a.json"]);
    let copy = root.path().join("copy");
    let shown = git(&copy, &["rev-parse", "main"]);
    let mut app = App::default();
    let refused = store.replay("unknown", REPLAY_ROUNDS, &mut app);
    assert!(
        matches!(refused, Err(Error::TokenRefused(_))),
        "{refused:?}"
    );
    assert!(app.asked.is_empty());
    assert_eq!(waiting(&store), [(saves[0].clone(), true)]);
    assert_eq!(git(&copy, &["rev-parse", "main"]), shown);
}
