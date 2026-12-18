// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Replaying the saves waiting, against a git server the test starts.

use std::fs;
use std::path::PathBuf;

use crate::testing::{fetched, git, writes, Server, MAY_WRITE};
use crate::{Error, Files, GitStore, Held, Replay, Replayed, Replays, WaitingSave, REPLAY_ROUNDS};

/// An application whose one use case adds the file its intent names.
#[derive(Default)]
struct App<'a> {
    /// The intent that no longer fits.
    refuses: Option<&'a str>,
    /// The intent that turns out to change nothing.
    changes_nothing: Option<&'a str>,
    /// The intent that now writes where a directory is.
    writes_a_directory: Option<&'a str>,
    /// Where another writer pushes first, each time it is asked.
    contended: Option<&'a Server>,
    /// The intents it was asked for, and whether each was shown the one before.
    asked: Vec<String>,
}

impl Replay for App<'_> {
    fn replay(&mut self, files: &Files, save: &WaitingSave) -> Replayed {
        self.asked.push(save.intent.clone());
        if let Some(server) = self.contended {
            moves_on_before_the_next_push(server);
        }
        if self.refuses == Some(&save.intent) {
            return Replayed::Held(format!("{} no longer fits", save.intent));
        }
        if !files.list(&save.intent).unwrap().is_empty() {
            return Replayed::SentAlready;
        }
        if self.writes_a_directory == Some(&save.intent) {
            return adds("records");
        }
        let changeset = match self.changes_nothing == Some(&save.intent) {
            true => Default::default(),
            // What it writes is what it was made over.
            false => writes(&[(&save.intent, &files.list("*.json").unwrap().join(" "))]),
        };
        Replayed::Keep {
            changeset,
            message: format!("Add {}", save.intent),
            intent: save.intent.clone(),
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
        store
            .keep(None, &save, path, path, None, None)
            .unwrap()
            .save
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

/// Only a branch that moved on is worth another round. What had nothing to do
/// waits in its place among those kept, until they are sent.
#[test]
fn a_push_refused_for_another_reason_is_not_tried_again() {
    let server = Server::start();
    let (store, _root) = fetched(&server.url());
    let saves = kept(&store, &["a.json", "b.json", "c.json"]);
    server.refuse_pushes("not today");
    let mut app = App {
        changes_nothing: Some("b.json"),
        ..Default::default()
    };
    let replays = store.replay(MAY_WRITE, REPLAY_ROUNDS, &mut app).unwrap();
    assert!(
        matches!(replays.not_sent, Some(Error::NotTaken(_))),
        "{replays:?}"
    );
    assert_eq!(app.asked.len(), 3);
    let name = |at: usize| saves[at].clone();
    assert_eq!(
        waiting(&store),
        [(name(0), true), (name(1), false), (name(2), true)]
    );

    // The store takes a push refused to be in doubt still, so a send comes first.
    store
        .replay(MAY_WRITE, REPLAY_ROUNDS, &mut app)
        .unwrap_err();
    assert!(store.waiting().unwrap().in_doubt);

    fs::remove_file(server.repo().join("hooks/pre-receive")).unwrap();
    store.send(MAY_WRITE).unwrap();
    assert_eq!(waiting(&store), [(name(1), false)]);
    let replays = store.replay(MAY_WRITE, REPLAY_ROUNDS, &mut app).unwrap();
    assert_eq!(replays, Replays::default());
    assert!(waiting(&store).is_empty());
}

/// Two use cases: the first writes `a.json`, and answers `then` when asked
/// again; the second writes `b.json`, unless `a.json` is there.
struct Depends {
    then: Replayed,
    asked: usize,
}

impl Replay for Depends {
    fn replay(&mut self, files: &Files, save: &WaitingSave) -> Replayed {
        if save.intent == "a.json" {
            self.asked += 1;
            if self.asked > 1 {
                return self.then.clone();
            }
        } else if !files.list("a.json").unwrap().is_empty() {
            return Replayed::SentAlready;
        }
        adds(&save.intent)
    }
}

fn adds(path: &str) -> Replayed {
    Replayed::Keep {
        changeset: writes(&[(path, "{}")]),
        message: format!("Add {path}"),
        intent: path.to_string(),
    }
}

/// A save with nothing to do because of one kept only here is not dropped
/// when that one's push is refused, and it then no longer does the same.
#[test]
fn a_save_dropped_because_of_one_not_sent_is_asked_about_again() {
    for then in [Replayed::Held("no".to_string()), adds("c.json")] {
        let server = Server::start();
        let (store, _root) = fetched(&server.url());
        let first = server.head();
        let saves = kept(&store, &["a.json", "b.json"]);
        moves_on_before_the_next_push(&server);
        let mut app = Depends { then, asked: 0 };
        let replays = store.replay(MAY_WRITE, REPLAY_ROUNDS, &mut app).unwrap();
        assert_eq!((app.asked, replays.not_sent), (2, None));
        let sent = subjects(&server, &first);
        if replays.held.is_some() {
            assert_eq!(sent, "Made elsewhere");
            let both = [(saves[0].clone(), false), (saves[1].clone(), false)];
            assert_eq!(waiting(&store), both);
        } else {
            assert_eq!(sent, "Made elsewhere\nAdd c.json\nAdd b.json");
            assert!(waiting(&store).is_empty());
        }
    }
}

#[test]
fn a_save_whose_changeset_is_refused_is_held_and_those_before_it_sent() {
    let server = Server::start();
    let (store, _root) = fetched(&server.url());
    let first = server.head();
    let saves = kept(&store, &["a.json", "b.json", "c.json"]);
    let mut app = App {
        writes_a_directory: Some("b.json"),
        ..Default::default()
    };
    let replays = store.replay(MAY_WRITE, REPLAY_ROUNDS, &mut app).unwrap();
    let held = replays.held.unwrap();
    assert_eq!(held.save, saves[1]);
    assert!(held.why.contains("is a directory"), "{held:?}");
    assert_eq!((replays.not_sent, app.asked.len()), (None, 2));
    assert_eq!(subjects(&server, &first), "Add a.json");
    let behind = [(saves[1].clone(), false), (saves[2].clone(), false)];
    assert_eq!(waiting(&store), behind);
}

/// Loses one of the copy's objects when it is asked.
struct Damages(PathBuf);

impl Replay for Damages {
    fn replay(&mut self, _: &Files, save: &WaitingSave) -> Replayed {
        fs::remove_file(&self.0).unwrap();
        adds(&save.intent)
    }
}

#[test]
fn damage_is_an_error_and_not_the_saves() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let apply = |path| store.apply(MAY_WRITE, &writes(&[(path, "{}")]), path);
    // The commit behind the last, which a save looks for.
    let behind = apply("one.json").unwrap();
    let first = apply("two.json").unwrap();
    kept(&store, &["a.json"]);
    let object = format!("copy/objects/{}/{}", &behind[..2], &behind[2..]);
    let mut damages = Damages(root.path().join(object));
    let stopped = store.replay(MAY_WRITE, REPLAY_ROUNDS, &mut damages);
    assert!(matches!(stopped, Err(Error::Damaged(_))), "{stopped:?}");
    let mut app = App::default();
    let replays = store.replay(MAY_WRITE, REPLAY_ROUNDS, &mut app).unwrap();
    assert_eq!(replays, Replays::default());
    assert_eq!(subjects(&server, &first), "Add a.json");
}

/// The ordinary case: saved with the server out of reach, which leaves a push
/// in doubt, then back online. A replay alone is refused, with nothing asked;
/// after a send that succeeds, or finds that the branch moved on, it is not.
#[test]
fn saves_made_offline_are_sent_and_then_replayed() {
    for moved in [false, true] {
        let server = Server::start();
        let (store, _root) = fetched(&server.url());
        let first = server.head();
        for path in ["a.json", "b.json"] {
            server.before_next_push(|| false);
            let (save, message) = (writes(&[(path, "{}")]), format!("Add {path}"));
            let kept = store.keep(Some(MAY_WRITE), &save, &message, path, None, None);
            assert!(kept.unwrap().not_sent.is_some());
        }
        let mut app = App::default();
        store
            .replay(MAY_WRITE, REPLAY_ROUNDS, &mut app)
            .unwrap_err();
        assert!(store.waiting().unwrap().in_doubt && app.asked.is_empty());
        assert_eq!(waiting(&store).len(), 2);

        if moved {
            Server::move_on(&server.repo());
        }
        let sent = store.send(MAY_WRITE);
        assert_eq!(matches!(sent, Err(Error::MovedOn(_))), moved, "{sent:?}");
        let replays = store.replay(MAY_WRITE, REPLAY_ROUNDS, &mut app).unwrap();
        assert_eq!(replays, Replays::default());
        assert_eq!(app.asked.len(), if moved { 2 } else { 0 });
        let elsewhere = if moved { "Made elsewhere\n" } else { "" };
        let all = format!("{elsewhere}Add a.json\nAdd b.json");
        assert_eq!(subjects(&server, &first), all);
        assert!(waiting(&store).is_empty());
    }
}

/// A send that succeeds sends only the commits here: a save held before it
/// still waits, and is replayed after.
#[test]
fn a_send_that_succeeds_leaves_a_save_held_to_be_replayed() {
    let server = Server::start();
    let (store, _root) = fetched(&server.url());
    let first = server.head();
    let saves = kept(&store, &["a.json", "b.json"]);
    server.before_next_push(|| false);
    let mut app = App {
        refuses: Some("b.json"),
        ..Default::default()
    };
    let replays = store.replay(MAY_WRITE, REPLAY_ROUNDS, &mut app).unwrap();
    assert!(replays.held.is_some() && replays.not_sent.is_some());
    store.send(MAY_WRITE).unwrap();
    assert_eq!(waiting(&store), [(saves[1].clone(), false)]);
    let replays = store.replay(MAY_WRITE, REPLAY_ROUNDS, &mut App::default());
    assert_eq!(replays.unwrap(), Replays::default());
    assert_eq!(subjects(&server, &first), "Add a.json\nAdd b.json");
}

#[test]
fn over_a_repository_with_no_commit_nothing_waits() {
    let server = Server::start();
    let (store, _root) = fetched(&server.url().replace("data.git", "empty.git"));
    let mut app = App::default();
    let replays = store.replay(MAY_WRITE, REPLAY_ROUNDS, &mut app).unwrap();
    assert_eq!(replays, Replays::default());
}

/// Nothing is asked of the application, or dropped, until `start_again`, the
/// person's decision.
#[test]
fn a_disagreement_stops_it_before_anything_is_dropped() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let first = server.head();
    kept(&store, &["a.json"]);
    fs::remove_file(root.path().join("waiting.json")).unwrap();
    let mut app = App::default();
    store
        .replay(MAY_WRITE, REPLAY_ROUNDS, &mut app)
        .unwrap_err();
    assert!(store.waiting().unwrap().disagreement.is_some());
    assert_eq!(store.list("a.json").unwrap(), ["a.json"]);
    assert!(app.asked.is_empty());
    store.start_again().unwrap();
    let replays = store.replay(MAY_WRITE, REPLAY_ROUNDS, &mut app).unwrap();
    assert_eq!(replays, Replays::default());
    assert_eq!(server.head(), first);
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
