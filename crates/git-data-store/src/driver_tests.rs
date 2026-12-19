// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Replaying the saves waiting apart, and putting a save on the tip as it
//! arrives or as an answer, against a git server the test starts, with a small
//! logbook of the tests' own.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use crate::testing::{
    feed_git, fetched, git, keep, refresh, stopped_at, when_at, writes, Server, MAY_WRITE,
};
use crate::{
    three_way, Base, Changeset, Compared, Error, FieldClash, Files, GitStore, InQuestion, Put,
    Question, QuestionKind, Replay, Replayed, Saved, REPLAY_ROUNDS,
};

/// A logbook: each log is `logs/<id>.json`, `{"landings": n}`. An intent is
/// `{"log": id, "landings": n}`, a new log, `{"correct": id, "landings":
/// n}`, a correction of one, or `{"delete": id}`, its deletion. Each compares
/// three ways. A log with `"confirmed": true` has had its cautions confirmed.
#[derive(Default)]
struct Logbook<'a> {
    /// The logs whose cautions the person is asked to confirm.
    cautions: BTreeSet<&'a str>,
    /// Logs the person changed, answering: their landings, in place of what
    /// was asked, as `replay_apart` is given them.
    changed: BTreeMap<&'a str, u64>,
    /// Whether it keeps what is asked without comparing, as a use case
    /// written without the comparison would.
    unchecked: bool,
    /// Where another writer pushes first, each time a save is replayed.
    contended: Option<&'a Server>,
    /// A log whose saves it can't replay, as an app older than them, or one
    /// that can't read the records as they are, could not.
    failing: Option<&'a str>,
    /// How many replays it makes before it fails, as one that can't read
    /// records another device pushed meanwhile would.
    failing_after: usize,
    /// The intents it was asked about, in order.
    asked: RefCell<Vec<String>>,
}

fn path(id: &str) -> String {
    format!("logs/{id}.json")
}

fn view(files: &Files, id: &str) -> Option<Value> {
    let found = files.read(&path(id)).unwrap();
    found
        .first()
        .map(|file| serde_json::from_str(&file.text).unwrap())
}

impl Replay for Logbook<'_> {
    fn replay(&self, intent: &str, was: Option<&Files>, now: &Files) -> Replayed {
        self.asked.borrow_mut().push(intent.to_string());
        if let Some(server) = self.contended {
            moves_on_before_the_next_push(server);
        }
        let intent: Value = serde_json::from_str(intent).unwrap();
        let about = [&intent["log"], &intent["correct"], &intent["delete"]];
        let past = self.asked.borrow().len() > self.failing_after;
        if let Some(id) = self.failing.filter(|_| past) {
            if about.iter().any(|about| about.as_str() == Some(id)) {
                return Replayed::Failed(format!("{id} can't be read"));
            }
        }
        if let Value::String(id) = &intent["delete"] {
            return deletion(id, was, now);
        }
        let (id, new) = match (&intent["log"], &intent["correct"]) {
            (Value::String(id), _) => (id.as_str(), true),
            (_, Value::String(id)) => (id.as_str(), false),
            _ => panic!("not an intent: {intent}"),
        };
        if new && self.cautions.contains(id) && intent["confirmed"] != json!(true) {
            return ask(id, QuestionKind::Cautions, Vec::new());
        }
        let landings = match self.changed.get(id) {
            Some(changed) if new => json!(changed),
            _ => intent["landings"].clone(),
        };
        let asked = json!({ "landings": landings });
        let base = match was {
            None => Base::Unknown,
            Some(files) => view(files, id).map_or(Base::Absent, Base::Present),
        };
        let now = view(now, id);
        let keep = |record: &Value, compared| Replayed::Keep {
            changeset: writes(&[(&path(id), &record.to_string())]),
            message: format!("{} {id}", if new { "Log" } else { "Correct" }),
            compared,
        };
        if self.unchecked {
            return keep(&asked, None);
        }
        let (compared, made) = three_way(&base, Some(&asked), now.as_ref());
        let made = Some(made);
        match compared {
            Compared::Unchanged => keep(&asked, made),
            Compared::Merged(record) => keep(&record, made),
            Compared::AlreadyThere => Replayed::Nothing,
            Compared::Clash(fields) if now.is_none() => ask(id, QuestionKind::Gone, fields),
            Compared::Clash(fields) => ask(id, QuestionKind::Clash, fields),
        }
    }
}

/// A log's deletion, compared three ways: nothing asked of the log.
fn deletion(id: &str, was: Option<&Files>, now: &Files) -> Replayed {
    let base = match was {
        None => Base::Unknown,
        Some(files) => view(files, id).map_or(Base::Absent, Base::Present),
    };
    let (compared, made) = three_way(&base, None, view(now, id).as_ref());
    match compared {
        Compared::Unchanged => Replayed::Keep {
            changeset: Changeset {
                deletes: vec![path(id)],
                ..Default::default()
            },
            message: format!("Delete {id}"),
            compared: Some(made),
        },
        Compared::AlreadyThere => Replayed::Nothing,
        Compared::Merged(_) | Compared::Clash(_) => ask(id, QuestionKind::Clash, Vec::new()),
    }
}

fn ask(id: &str, kind: QuestionKind, fields: Vec<FieldClash>) -> Replayed {
    Replayed::Ask(Question {
        kind,
        why: format!("{kind:?}"),
        path: Some(path(id)),
        fields,
        read_at: None,
        depends_on: None,
    })
}

fn moves_on_before_the_next_push(server: &Server) {
    let repo = server.repo();
    server.before_next_push(move || {
        Server::move_on(&repo);
        true
    });
}

/// Keep a save made offline, read at the branch's commit. Answers its name.
fn kept(store: &GitStore, intent: Value) -> String {
    let id = intent["log"]
        .as_str()
        .or(intent["correct"].as_str())
        .unwrap();
    let record = json!({ "landings": intent["landings"] });
    let save = writes(&[(&path(id), &record.to_string())]);
    let kept = keep(store, None, &save, id, &intent.to_string(), None);
    kept.unwrap().save
}

/// Keep a log's deletion made offline, read at the branch's commit. Answers
/// its name.
fn deleted(store: &GitStore, id: &str) -> String {
    let save = Changeset {
        deletes: vec![path(id)],
        ..Default::default()
    };
    let intent = json!({ "delete": id }).to_string();
    keep(store, None, &save, id, &intent, None).unwrap().save
}

fn log(id: &str, landings: u64) -> Value {
    json!({ "log": id, "landings": landings })
}

fn correct(id: &str, landings: u64) -> Value {
    json!({ "correct": id, "landings": landings })
}

/// The saves waiting: each one's name, whether it is a commit here, whether
/// it is in question, and what it depends on.
fn waiting(store: &GitStore) -> Vec<(String, bool, bool, Option<String>)> {
    let saves = store.waiting().unwrap().saves;
    let each = |s: crate::WaitingSave| (s.id, s.committed, s.in_question, s.depends_on);
    saves.into_iter().map(each).collect()
}

/// The subjects of what the server's branch has since a commit, oldest first.
fn subjects(server: &Server, since: &str) -> String {
    let range = format!("{since}..main");
    git(&server.repo(), &["log", "--reverse", "--format=%s", &range])
}

fn landings(store: &GitStore, id: &str) -> Option<Value> {
    let found = store.read(&path(id)).unwrap();
    found
        .first()
        .map(|file| serde_json::from_str(&file.text).unwrap())
}

/// pilot-logbook#435: a log and its correction wait (1 landing, corrected to
/// 2). The log is put in question, and the correction, finding nothing
/// there, depends on it. The person changes the log to 4: the correction is
/// then asked about with was 1, yours 2, now 4, and does not undo it.
#[test]
fn a_correction_behind_a_log_changed_in_question_is_asked_about() {
    let server = Server::start();
    let (store, _root) = fetched(&server.url());
    let logged = kept(&store, log("f1", 1));
    let corrected = kept(&store, correct("f1", 2));
    let elsewhere = Server::move_on(&server.repo());

    let app = Logbook {
        cautions: BTreeSet::from(["f1"]),
        ..Default::default()
    };
    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app).unwrap();
    assert!(replayed.not_sent.is_none(), "{replayed:?}");
    let kinds: Vec<_> = replayed
        .in_question
        .iter()
        .map(|q| q.question.kind)
        .collect();
    assert_eq!(kinds, [QuestionKind::Cautions, QuestionKind::Gone]);
    let InQuestion { save, question } = &replayed.in_question[1];
    assert_eq!(save, &corrected);
    assert_eq!(question.depends_on.as_ref(), Some(&logged));
    assert_eq!(question.read_at.as_deref(), Some(elsewhere.as_str()));
    assert_eq!(
        waiting(&store),
        [
            (logged.clone(), false, true, None),
            (corrected.clone(), false, true, Some(logged.clone())),
        ]
    );
    // Neither is shown: what is shown is the server's.
    assert_eq!(landings(&store, "f1"), None);
    assert_eq!(store.commit().unwrap(), elsewhere);

    let app = Logbook {
        changed: BTreeMap::from([("f1", 4)]),
        ..Default::default()
    };
    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app).unwrap();
    assert!(replayed.not_sent.is_none(), "{replayed:?}");
    assert_eq!(subjects(&server, &elsewhere), "Log f1");
    assert_eq!(landings(&store, "f1"), Some(json!({ "landings": 4 })));
    let [InQuestion { save, question }] = &replayed.in_question[..] else {
        panic!("{replayed:?}");
    };
    assert_eq!((save, question.kind), (&corrected, QuestionKind::Clash));
    assert_eq!(question.depends_on, None);
    let clash = FieldClash {
        field: vec!["landings".to_string()],
        was: Base::Present(json!(1)),
        asked: Some(json!(2)),
        now: Some(json!(4)),
    };
    assert_eq!(question.fields, [clash]);
    assert_eq!(waiting(&store), [(corrected, false, true, None)]);
}

/// A save about another record is sent past one in question. One whose
/// record is there already is not dropped while a save in question it was
/// read over waits (git-data-store#27, #29): it waits, to be tried.
#[test]
fn a_save_about_another_record_is_sent_past_one_in_question() {
    let server = Server::start();
    let (store, _root) = fetched(&server.url());
    let first = server.head();
    let logged = kept(&store, log("f1", 1));
    kept(&store, log("f2", 3));
    let there = kept(&store, log("f3", 2));
    // Another device sent f3 already, as it was.
    Server::change(&server.repo(), &[(&path("f3"), r#"{"landings":2}"#)]);

    let app = Logbook {
        cautions: BTreeSet::from(["f1"]),
        ..Default::default()
    };
    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app).unwrap();
    assert!(replayed.not_sent.is_none(), "{replayed:?}");
    assert_eq!(app.asked.borrow().len(), 3);
    assert_eq!(subjects(&server, &first), "Made elsewhere\nLog f2");
    assert_eq!(server.head(), store.commit().unwrap());
    assert_eq!(
        waiting(&store),
        [(logged, false, true, None), (there, false, false, None)]
    );
    assert_eq!(landings(&store, "f2"), Some(json!({ "landings": 3 })));
}

/// Stopped before its one write, a replay leaves what was shown before it;
/// stopped after it, the next use finishes it. Either way the next replay
/// goes on, and each save is sent once.
#[test]
fn a_replay_stopped_at_each_step_leaves_what_was_shown_and_the_next_goes_on() {
    for (point, finished) in [
        ("replay apart: built", false),
        ("replay apart: journal written", true),
        ("replay apart: branch moved", true),
        ("replay apart: sent", true),
    ] {
        let server = Server::start();
        let (store, _root) = fetched(&server.url());
        let first = server.head();
        kept(&store, log("f1", 1));
        kept(&store, log("f2", 2));
        kept(&store, log("f3", 3));
        let shown = store.commit().unwrap();
        Server::change(&server.repo(), &[(&path("f3"), r#"{"landings":3}"#)]);

        stopped_at(point, || {
            store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &Logbook::default())
        });
        // What the app does when it starts again: a read, then `waiting`.
        assert_eq!(store.commit().unwrap() == shown, !finished, "{point}");
        assert_eq!(landings(&store, "f1"), Some(json!({ "landings": 1 })));
        assert!(store.waiting().unwrap().disagreement.is_none(), "{point}");

        let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &Logbook::default());
        let replayed = replayed.unwrap();
        assert!(replayed.not_sent.is_none() && replayed.in_question.is_empty());
        assert_eq!(
            subjects(&server, &first),
            "Made elsewhere\nLog f1\nLog f2",
            "{point}"
        );
        assert!(waiting(&store).is_empty(), "{point}");
    }
}

/// With the server's branch where it was, the commits waiting are pushed as
/// they are, and the application is asked nothing. Refused because another
/// writer was first, it goes round again, and is replayed then.
#[test]
fn a_push_refused_as_another_writer_was_first_goes_round_again() {
    let server = Server::start();
    let (store, _root) = fetched(&server.url());
    let first = server.head();
    kept(&store, log("f1", 1));
    moves_on_before_the_next_push(&server);

    let app = Logbook::default();
    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app).unwrap();
    assert!(replayed.not_sent.is_none(), "{replayed:?}");
    assert_eq!(app.asked.borrow().len(), 1);
    assert_eq!(subjects(&server, &first), "Made elsewhere\nLog f1");
    assert!(waiting(&store).is_empty());
}

#[test]
fn at_the_limit_the_saves_are_still_waiting_and_shown() {
    for (rounds, asked) in [(0, 1), (1, 1), (REPLAY_ROUNDS, 3)] {
        let server = Server::start();
        let (store, _root) = fetched(&server.url());
        let saved = kept(&store, log("f1", 1));
        Server::move_on(&server.repo());
        let app = Logbook {
            contended: Some(&server),
            ..Default::default()
        };
        let replayed = store.replay_apart(MAY_WRITE, rounds, &app).unwrap();
        assert!(
            matches!(replayed.not_sent, Some(Error::MovedOn(_))),
            "{replayed:?}"
        );
        assert_eq!(app.asked.borrow().len(), asked);
        assert_eq!(waiting(&store), [(saved, true, false, None)]);
        assert_eq!(landings(&store, "f1"), Some(json!({ "landings": 1 })));

        let last = server.head();
        let replayed = store.replay_apart(MAY_WRITE, 1, &Logbook::default());
        assert!(replayed.unwrap().not_sent.is_none());
        assert_eq!(subjects(&server, &last), "Log f1");
    }
}

/// A push in doubt, as after a save kept with the server out of reach, is
/// settled inside the driver by sending again.
#[test]
fn a_push_in_doubt_is_settled_by_sending_again() {
    for moved in [false, true] {
        let server = Server::start();
        let (store, _root) = fetched(&server.url());
        let first = server.head();
        server.before_next_push(|| false);
        let intent = log("f1", 1).to_string();
        let save = writes(&[(&path("f1"), r#"{"landings":1}"#)]);
        let kept = keep(&store, Some(MAY_WRITE), &save, "Log f1", &intent, None);
        assert!(kept.unwrap().not_sent.is_some());
        assert!(store.waiting().unwrap().in_doubt);
        if moved {
            Server::move_on(&server.repo());
        }

        let app = Logbook::default();
        let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app).unwrap();
        assert!(replayed.not_sent.is_none(), "{replayed:?}");
        assert_eq!(app.asked.borrow().len(), usize::from(moved));
        let elsewhere = if moved { "Made elsewhere\n" } else { "" };
        assert_eq!(subjects(&server, &first), format!("{elsewhere}Log f1"));
        assert!(waiting(&store).is_empty());
    }
}

/// A push in doubt, and then the copy replaced while the server's branch is
/// where the push would move it from: no commit of the push is here to send
/// again, so the save is replayed, and sent once.
#[test]
fn a_push_in_doubt_and_then_a_copy_replaced_is_replayed_and_sent() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let first = server.head();
    server.before_next_push(|| false);
    let intent = log("f1", 1).to_string();
    let save = writes(&[(&path("f1"), r#"{"landings":1}"#)]);
    let kept = keep(&store, Some(MAY_WRITE), &save, "Log f1", &intent, None);
    assert!(kept.unwrap().not_sent.is_some());
    std::fs::write(root.path().join("copy/HEAD"), "").unwrap();
    refresh(&store).unwrap();
    assert!(store.waiting().unwrap().in_doubt);
    assert_eq!(server.head(), first);

    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &Logbook::default());
    assert!(replayed.unwrap().not_sent.is_none());
    assert_eq!(subjects(&server, &first), "Log f1");
    assert!(waiting(&store).is_empty());
}

/// The push taken, the saves that changed nothing could not be dropped (the
/// file could not be written): the questions are still answered, and the
/// next replay drops them.
#[test]
fn a_push_taken_answers_its_questions_though_what_changed_nothing_waits() {
    use std::os::unix::fs::PermissionsExt;
    let may_write = |path: &std::path::Path, may: bool| {
        let mode = std::fs::Permissions::from_mode(if may { 0o755 } else { 0o555 });
        std::fs::set_permissions(path, mode).unwrap();
    };
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let first = server.head();
    kept(&store, log("f1", 1));
    let nothing = kept(&store, log("f3", 3));
    let asked = kept(&store, log("f2", 2));
    Server::change(&server.repo(), &[(&path("f3"), r#"{"landings":3}"#)]);
    let app = Logbook {
        cautions: BTreeSet::from(["f2"]),
        ..Default::default()
    };

    let unwritable = root.path().to_path_buf();
    when_at("replay apart: sent", move || may_write(&unwritable, false));
    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app);
    may_write(root.path(), true);
    let replayed = replayed.unwrap();
    assert!(replayed.not_sent.is_none(), "{replayed:?}");
    assert_eq!(replayed.in_question.len(), 1);
    assert_eq!(subjects(&server, &first), "Made elsewhere\nLog f1");
    let in_question = (asked.clone(), false, true, None);
    assert_eq!(
        waiting(&store),
        [(nothing, false, false, None), in_question.clone()]
    );

    store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app).unwrap();
    assert_eq!(waiting(&store), [in_question]);
}

/// Nothing is asked of the application, or moved, until the person decides.
#[test]
fn a_disagreement_stops_it_before_anything_is_asked() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    kept(&store, log("f1", 1));
    std::fs::remove_file(root.path().join("waiting.json")).unwrap();
    Server::move_on(&server.repo());
    let app = Logbook::default();
    store
        .replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app)
        .unwrap_err();
    assert!(app.asked.borrow().is_empty());
    assert_eq!(landings(&store, "f1"), Some(json!({ "landings": 1 })));
}

/// A commit's id that no copy holds.
const NOWHERE: &str = "0123456789012345678901234567890123456789";

/// Two logs put in question and a correction of the first: the correction
/// depends on the log that wrote its record, not on the nearest before it.
#[test]
fn a_save_in_question_depends_on_the_one_that_wrote_its_record() {
    let server = Server::start();
    let (store, _root) = fetched(&server.url());
    let logged = kept(&store, log("f1", 1));
    let other = kept(&store, log("f2", 5));
    let corrected = kept(&store, correct("f1", 2));
    Server::move_on(&server.repo());
    let app = Logbook {
        cautions: BTreeSet::from(["f1", "f2"]),
        ..Default::default()
    };
    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app).unwrap();
    let depends: Vec<_> = replayed
        .in_question
        .iter()
        .map(|q| q.question.depends_on.as_ref())
        .collect();
    assert_eq!(depends, [None, None, Some(&logged)]);
    assert_eq!(
        waiting(&store),
        [
            (logged.clone(), false, true, None),
            (other, false, true, None),
            (corrected, false, true, Some(logged)),
        ]
    );
}

/// The safety net: a `Keep` written without the comparison, over a file
/// changed since the save was read, is put in question. Where what it was
/// read at can't be read, a file the server has counts as changed, and a new
/// one, or one an earlier save in the replay wrote, does not.
#[test]
fn a_keep_without_the_comparison_over_a_changed_file_is_put_in_question() {
    let server = Server::start();
    let (store, _root) = fetched(&server.url());
    let first = server.head();
    Server::change(&server.repo(), &[(&path("f1"), r#"{"landings":1}"#)]);
    refresh(&store).unwrap();
    let changed = kept(&store, correct("f1", 2));
    let new = log("f9", 1).to_string();
    let save = writes(&[(&path("f9"), r#"{"landings":1}"#)]);
    keep(&store, None, &save, "f9", &new, Some(NOWHERE)).unwrap();
    let again = correct("f9", 2).to_string();
    let save = writes(&[(&path("f9"), r#"{"landings":2}"#)]);
    keep(&store, None, &save, "f9", &again, Some(NOWHERE)).unwrap();
    let unknown = correct("f1", 4).to_string();
    let save = writes(&[(&path("f1"), r#"{"landings":4}"#)]);
    let unknown = keep(&store, None, &save, "f1", &unknown, None)
        .unwrap()
        .save;
    // Kept now, it would be asked about on arrival: what it was read at is
    // made unknown after.
    let mut record = crate::Record::read(&store.place.waiting, &server.url()).unwrap();
    let found = record.saves.iter_mut().find(|save| save.id == unknown);
    found.unwrap().read_at = Some(NOWHERE.to_string());
    record.write(&store.place.waiting).unwrap();
    Server::change(&server.repo(), &[(&path("f1"), r#"{"landings":3}"#)]);

    let unchecked = Logbook {
        unchecked: true,
        ..Default::default()
    };
    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &unchecked);
    let replayed = replayed.unwrap();
    assert!(replayed.not_sent.is_none(), "{replayed:?}");
    let asked: Vec<_> = replayed.in_question.iter().map(|q| &q.save).collect();
    assert_eq!(asked, [&changed, &unknown]);
    for InQuestion { question, .. } in &replayed.in_question {
        assert_eq!(question.kind, QuestionKind::Clash);
        assert_eq!(question.path, Some(path("f1")));
        assert!(question.fields.is_empty());
    }
    assert_eq!(
        subjects(&server, &first),
        "Made elsewhere\nMade elsewhere\nLog f9\nCorrect f9"
    );
    assert_eq!(landings(&store, "f1"), Some(json!({ "landings": 3 })));
}

/// An application that keeps one changeset, whatever it is asked.
struct Writes(crate::Changeset);

impl Replay for Writes {
    fn replay(&self, _: &str, _: Option<&Files>, _: &Files) -> Replayed {
        Replayed::Keep {
            changeset: self.0.clone(),
            message: "Write".to_string(),
            compared: None,
        }
    }
}

/// Every directory within `path`, and it, may be written to, or not.
fn may_write(path: &std::path::Path, may: bool) {
    use std::os::unix::fs::PermissionsExt;
    for entry in std::fs::read_dir(path).unwrap() {
        let entry = entry.unwrap().path();
        if entry.is_dir() {
            may_write(&entry, may);
        }
    }
    let mode = std::fs::Permissions::from_mode(if may { 0o755 } else { 0o555 });
    std::fs::set_permissions(path, mode).unwrap();
}

/// A changeset the store refuses puts the save in question; a disk that
/// fails while the commit is made stops the replay, and nobody is asked.
#[test]
fn a_disk_error_is_not_a_refusal() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let saved = kept(&store, log("f1", 1));
    let shown = store.commit().unwrap();
    let before = waiting(&store);

    Server::move_on(&server.repo());
    let objects = root.path().join("copy/objects");
    let unwritable = objects.clone();
    when_at("refresh: branch moved", move || {
        may_write(&unwritable, false)
    });
    let new = Writes(writes(&[(&path("f2"), r#"{"landings":2}"#)]));
    let failed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &new);
    may_write(&objects, true);
    assert!(matches!(failed, Err(Error::Other(_))), "{failed:?}");
    assert_eq!(store.commit().unwrap(), shown);
    assert_eq!(waiting(&store), before);

    // Tried again with the server moved on once more, it is refused.
    Server::move_on(&server.repo());
    let outside = Writes(writes(&[("logs/../x.json", "{}")]));
    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &outside);
    let replayed = replayed.unwrap();
    let [InQuestion { save, question }] = &replayed.in_question[..] else {
        panic!("{replayed:?}");
    };
    assert_eq!((save, question.kind), (&saved, QuestionKind::Refused));
}

/// A question is spelled for a host as ADR 0001's section 4 outlines it.
#[test]
fn a_question_is_spelled_for_a_host_in_one_outline() {
    let question = Question {
        kind: QuestionKind::Clash,
        why: "Changed elsewhere".to_string(),
        path: Some(path("f1")),
        fields: vec![
            FieldClash {
                field: vec!["landings".to_string()],
                was: Base::Present(json!(1)),
                asked: Some(json!(2)),
                now: Some(json!(4)),
            },
            FieldClash {
                field: vec!["remarks".to_string()],
                was: Base::Unknown,
                asked: Some(Value::Null),
                now: None,
            },
            FieldClash {
                field: Vec::new(),
                was: Base::Absent,
                asked: None,
                now: Some(json!({})),
            },
        ],
        read_at: Some("abc".to_string()),
        depends_on: None,
    };
    let in_question = InQuestion {
        save: "def".to_string(),
        question,
    };
    assert_eq!(
        serde_json::to_value(&in_question).unwrap(),
        json!({
            "save": "def",
            "question": {
                "kind": "clash",
                "why": "Changed elsewhere",
                "path": "logs/f1.json",
                "fields": [
                    { "field": ["landings"], "was": 1, "yours": 2, "now": 4 },
                    { "field": ["remarks"], "was_unknown": true, "yours": null },
                    { "field": [], "now": {} },
                ],
                "read_at": "abc",
                "depends_on": null,
            },
        })
    );
}

/// What a host passes on of a save put on the tip, and of the saves waiting,
/// is spelled one way, as a question is (above).
#[test]
fn a_save_put_and_the_saves_waiting_are_spelled_one_way_for_a_host() {
    let kept = Saved::Kept {
        save: "abc".to_string(),
        commit: "def".to_string(),
    };
    let spelled = |saved: &Saved| serde_json::to_value(saved).unwrap();
    assert_eq!(
        spelled(&kept),
        json!({ "kept": { "save": "abc", "commit": "def" } })
    );
    assert_eq!(spelled(&Saved::Nothing), json!("nothing"));
    let held = Saved::Held {
        save: "abc".to_string(),
    };
    assert_eq!(spelled(&held), json!({ "held": { "save": "abc" } }));
    let question = Question {
        kind: QuestionKind::Gone,
        why: "Deleted elsewhere".to_string(),
        path: None,
        fields: Vec::new(),
        read_at: None,
        depends_on: None,
    };
    let asked = spelled(&Saved::Asked(question.clone()));
    assert_eq!(
        asked,
        json!({ "asked": serde_json::to_value(&question).unwrap() })
    );
    assert_eq!(asked["asked"]["kind"], "gone");

    let waiting = crate::Waiting {
        saves: vec![crate::WaitingSave {
            id: "abc".to_string(),
            intent: "{}".to_string(),
            read_at: None,
            saved: 1765800000,
            committed: false,
            in_question: true,
            depends_on: Some("def".to_string()),
        }],
        fetched: Some(1765800001),
        backed_up: None,
        disagreement: None,
        in_doubt: false,
    };
    assert_eq!(
        serde_json::to_value(&waiting).unwrap(),
        json!({
            "saves": [{
                "id": "abc",
                "intent": "{}",
                "read_at": null,
                "saved": 1765800000,
                "committed": false,
                "in_question": true,
                "depends_on": "def",
            }],
            "fetched": 1765800001,
            "backed_up": null,
            "disagreement": null,
            "in_doubt": false,
        })
    );
}

/// What a save put on the tip came to, for a test that expects it kept: its
/// commit. Its name is its own, not the commit's.
fn kept_on_tip(put: crate::Result<Put>) -> String {
    match put.unwrap() {
        Put {
            saved: Saved::Kept { save, commit },
            ..
        } => {
            assert_ne!(save, commit);
            commit
        }
        put => panic!("not kept: {put:?}"),
    }
}

/// What a save put on the tip came to, for a test that expects it asked
/// about: the question.
fn asked_on_tip(put: crate::Result<Put>) -> Question {
    match put.unwrap() {
        Put {
            saved: Saved::Asked(question),
            ..
        } => question,
        put => panic!("not asked about: {put:?}"),
    }
}

/// A save read before the record it corrects was changed is asked about as it
/// arrives, with nothing kept: the page asks then and there. Read at what is
/// shown, it is kept, and sent with the saves before it.
#[test]
fn a_save_read_before_a_change_is_asked_about_on_arrival_with_nothing_kept() {
    let server = Server::start();
    let (store, _root) = fetched(&server.url());
    let first = server.head();
    kept(&store, log("f1", 1));
    let read_at = store.commit().unwrap();
    kept(&store, correct("f1", 3));
    let shown = store.commit().unwrap();
    let before = waiting(&store);

    let app = Logbook::default();
    let intent = correct("f1", 2).to_string();
    let question = asked_on_tip(store.put(Some(MAY_WRITE), &intent, Some(&read_at), &app));
    assert_eq!(question.kind, QuestionKind::Clash);
    let clash = FieldClash {
        field: vec!["landings".to_string()],
        was: Base::Present(json!(1)),
        asked: Some(json!(2)),
        now: Some(json!(3)),
    };
    assert_eq!(question.fields, [clash]);
    assert_eq!(question.read_at.as_deref(), Some(shown.as_str()));
    assert_eq!(question.depends_on, None);
    assert_eq!(store.commit().unwrap(), shown);
    assert_eq!(waiting(&store), before);
    assert_eq!(server.head(), first, "nothing was sent");

    let commit = kept_on_tip(store.put(Some(MAY_WRITE), &intent, Some(&shown), &app));
    assert_eq!(landings(&store, "f1"), Some(json!({ "landings": 2 })));
    assert_eq!(subjects(&server, &first), "f1\nf1\nCorrect f1");
    assert!(waiting(&store).is_empty());
    assert_eq!(store.commit().unwrap(), commit);
}

/// Two logs put in question and a correction of the first: the correction
/// depends on the log that wrote its record, not on the nearest before it.
/// Answered in its place, the log is kept, made from the intent it replaces,
/// and the correction that depended on it is released and kept after it. The
/// saves stay in the order they were tried, the tip's: those on the branch,
/// the answer, then each tried after it.
#[test]
fn a_save_in_question_answered_releases_the_one_that_depended_on_it() {
    let server = Server::start();
    let (store, _root) = fetched(&server.url());
    let logged = kept(&store, log("f1", 1));
    let other = kept(&store, log("f2", 5));
    let corrected = kept(&store, correct("f1", 2));
    Server::move_on(&server.repo());
    let app = Logbook {
        cautions: BTreeSet::from(["f1", "f2"]),
        ..Default::default()
    };
    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app).unwrap();
    let depends: Vec<_> = replayed
        .in_question
        .iter()
        .map(|q| &q.question.depends_on)
        .collect();
    assert_eq!(depends, [&None, &None, &Some(logged.clone())]);
    let shown = store.commit().unwrap();

    let replaced = RefCell::new(String::new());
    let confirmed = |intent: &str| {
        *replaced.borrow_mut() = intent.to_string();
        let mut intent: Value = serde_json::from_str(intent).unwrap();
        intent["confirmed"] = json!(true);
        intent.to_string()
    };
    let put = store.in_place_of(None, &logged, Some(&shown), confirmed, &app);
    let put = put.unwrap();
    assert_eq!(replaced.into_inner(), log("f1", 1).to_string());
    let Saved::Kept { save: answer, .. } = put.saved.clone() else {
        panic!("{put:?}");
    };
    let [InQuestion { save, .. }] = &put.in_question[..] else {
        panic!("{put:?}");
    };
    assert_eq!(save, &other);
    assert_eq!(landings(&store, "f1"), Some(json!({ "landings": 2 })));
    assert_eq!(
        waiting(&store),
        [
            (answer, true, false, None),
            (other, false, true, None),
            (corrected, true, false, None),
        ]
    );
}

/// A log and a correction asking for what it already wrote, both in
/// question. The log answered in its place is kept and sent; the correction,
/// tried again, changes nothing, and is dropped once the push is taken: not
/// left waiting, to be tried, untold.
#[test]
fn a_save_in_question_that_changes_nothing_after_an_answer_is_dropped_once_sent() {
    let server = Server::start();
    let (store, _root) = fetched(&server.url());
    let logged = kept(&store, log("f1", 1));
    kept(&store, correct("f1", 1));
    Server::move_on(&server.repo());
    let app = Logbook {
        cautions: BTreeSet::from(["f1"]),
        ..Default::default()
    };
    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app).unwrap();
    assert_eq!(replayed.in_question.len(), 2);
    let elsewhere = server.head();
    let shown = store.commit().unwrap();
    let confirm = |intent: &str| {
        let mut intent: Value = serde_json::from_str(intent).unwrap();
        intent["confirmed"] = json!(true);
        intent.to_string()
    };

    let put = store.in_place_of(Some(MAY_WRITE), &logged, Some(&shown), confirm, &app);
    let put = put.unwrap();
    assert!(put.not_sent.is_none(), "{put:?}");
    assert!(matches!(put.saved, Saved::Kept { .. }), "{put:?}");
    assert!(put.in_question.is_empty(), "{put:?}");
    assert_eq!(subjects(&server, &elsewhere), "Log f1");
    assert!(waiting(&store).is_empty());
    let waiting = store.waiting().unwrap();
    assert!(waiting.backed_up >= waiting.fetched, "{waiting:?}");
}

/// A save in question dropped: no save is tried, and the drop answers the
/// ids still in question. The one that depended on it is left as it was,
/// naming the save dropped, until the next replay asks about it again,
/// depending on none (git-data-store#26).
#[test]
fn a_drop_tries_no_save_and_leaves_the_one_that_depended_on_it_as_it_was() {
    let server = Server::start();
    let (store, _root) = fetched(&server.url());
    let logged = kept(&store, log("f1", 1));
    let corrected = kept(&store, correct("f1", 2));
    Server::move_on(&server.repo());
    let app = Logbook {
        cautions: BTreeSet::from(["f1"]),
        ..Default::default()
    };
    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app).unwrap();
    assert_eq!(replayed.in_question.len(), 2);
    let elsewhere = server.head();
    let shown = store.commit().unwrap();
    app.asked.borrow_mut().clear();

    let dropped = store.drop_save(&logged).unwrap();
    assert_eq!(dropped.in_question, std::slice::from_ref(&corrected));
    assert!(dropped.to_be_tried.is_empty(), "{dropped:?}");
    assert!(app.asked.borrow().is_empty(), "no save was tried");
    let depending = (corrected.clone(), false, true, Some(logged.clone()));
    assert_eq!(waiting(&store), [depending]);
    assert_eq!(store.commit().unwrap(), shown);
    assert_eq!(server.head(), elsewhere);

    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app).unwrap();
    let [InQuestion { save, question }] = &replayed.in_question[..] else {
        panic!("{replayed:?}");
    };
    assert_eq!((save, question.kind), (&corrected, QuestionKind::Gone));
    assert_eq!(question.depends_on, None);
    assert_eq!(waiting(&store), [(corrected.clone(), false, true, None)]);

    let dropped = store.drop_save(&corrected).unwrap();
    assert!(dropped.in_question.is_empty(), "{dropped:?}");
    assert!(waiting(&store).is_empty());
    store.drop_save(&corrected).unwrap_err();
}

/// Two saves in question that the application fails at both: a replay stops
/// on either, but each is dropped, as a drop tries no other save
/// (git-data-store#26).
#[test]
fn two_failing_saves_in_question_are_each_dropped() {
    let server = Server::start();
    let (store, _root) = fetched(&server.url());
    let logged = kept(&store, log("f1", 1));
    let other = kept(&store, log("f2", 2));
    Server::move_on(&server.repo());
    let app = Logbook {
        cautions: BTreeSet::from(["f1", "f2"]),
        ..Default::default()
    };
    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app).unwrap();
    assert_eq!(replayed.in_question.len(), 2);
    let elsewhere = server.head();
    let shown = store.commit().unwrap();
    for (failing, save) in [("f1", &logged), ("f2", &other)] {
        let app = Logbook {
            cautions: BTreeSet::from(["f1", "f2"]),
            failing: Some(failing),
            ..Default::default()
        };
        let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app);
        assert_eq!(replayed.unwrap_err(), failed(Some(save), failing));
    }

    let dropped = store.drop_save(&logged).unwrap();
    assert_eq!(dropped.in_question, std::slice::from_ref(&other));
    let spelled = serde_json::to_value(&dropped).unwrap();
    assert_eq!(
        spelled,
        json!({ "in_question": [other], "to_be_tried": [] })
    );
    assert_eq!(waiting(&store), [(other.clone(), false, true, None)]);
    let dropped = store.drop_save(&other).unwrap();
    assert!(dropped.in_question.is_empty(), "{dropped:?}");
    assert!(waiting(&store).is_empty());
    assert_eq!(store.commit().unwrap(), shown);
    assert_eq!(server.head(), elsewhere, "nothing was sent");
}

/// A log made offline and then deleted, the log put in question by a replay
/// (git-data-store#27). Answers the store, the server's commit, and the two
/// saves' names.
fn a_deletion_behind_a_log_in_question(
) -> (Server, GitStore, tempfile::TempDir, String, String, String) {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let logged = kept(&store, log("f1", 1));
    let deletion = deleted(&store, "f1");
    let elsewhere = Server::move_on(&server.repo());
    let app = Logbook {
        cautions: BTreeSet::from(["f1"]),
        ..Default::default()
    };
    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app).unwrap();
    assert!(replayed.not_sent.is_none(), "{replayed:?}");
    let [InQuestion { save, .. }] = &replayed.in_question[..] else {
        panic!("{replayed:?}");
    };
    assert_eq!(save, &logged);
    (server, store, root, elsewhere, logged, deletion)
}

/// A deletion of a log whose making is in question finds nothing there, but
/// is not dropped: it waits, to be tried, not in question, and so through
/// every replay until the log is answered.
#[test]
fn a_deletion_of_a_record_made_by_a_save_in_question_waits_to_be_tried() {
    let (server, store, _root, elsewhere, logged, deletion) = a_deletion_behind_a_log_in_question();
    let waits = [
        (logged.clone(), false, true, None),
        (deletion.clone(), false, false, None),
    ];
    assert_eq!(waiting(&store), waits);
    assert_eq!(landings(&store, "f1"), None);

    let app = Logbook {
        cautions: BTreeSet::from(["f1"]),
        ..Default::default()
    };
    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app).unwrap();
    assert!(replayed.not_sent.is_none(), "{replayed:?}");
    assert_eq!(replayed.in_question.len(), 1);
    assert_eq!(app.asked.borrow().len(), 2, "the deletion is tried again");
    assert_eq!(waiting(&store), waits);
    assert_eq!(server.head(), elsewhere, "nothing was sent");
}

/// The log in question kept, answered in its place: the deletion behind it,
/// tried again, deletes it, and both are sent.
#[test]
fn a_deletion_behind_a_save_in_question_kept_deletes_its_record() {
    let (server, store, _root, elsewhere, logged, _) = a_deletion_behind_a_log_in_question();
    let shown = store.commit().unwrap();
    let confirm = |intent: &str| {
        let mut intent: Value = serde_json::from_str(intent).unwrap();
        intent["confirmed"] = json!(true);
        intent.to_string()
    };
    let app = Logbook {
        cautions: BTreeSet::from(["f1"]),
        ..Default::default()
    };
    let put = store.in_place_of(Some(MAY_WRITE), &logged, Some(&shown), confirm, &app);
    let put = put.unwrap();
    assert!(put.not_sent.is_none(), "{put:?}");
    assert!(matches!(put.saved, Saved::Kept { .. }), "{put:?}");
    assert!(put.in_question.is_empty(), "{put:?}");
    assert_eq!(subjects(&server, &elsewhere), "Log f1\nDelete f1");
    assert_eq!(landings(&store, "f1"), None);
    assert!(waiting(&store).is_empty());
}

/// The log in question dropped: the deletion held behind it came to nothing
/// and nothing holds it any more, so it goes with it (git-data-store#29),
/// and the log made again afterwards is not deleted by it. After a
/// `start_again`, the deletion has not been tried over the server's commit:
/// it stays, never tried, and is answered among those still to be tried, and
/// the replay that tries it finds it comes to nothing, and drops it.
#[test]
fn a_drop_removes_a_save_that_came_to_nothing_and_leaves_one_never_tried() {
    let (server, store, _root, elsewhere, logged, _) = a_deletion_behind_a_log_in_question();
    let dropped = store.drop_save(&logged).unwrap();
    assert!(dropped.in_question.is_empty(), "{dropped:?}");
    assert!(dropped.to_be_tried.is_empty(), "{dropped:?}");
    assert!(waiting(&store).is_empty());

    kept(&store, log("f1", 1));
    let app = Logbook::default();
    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app).unwrap();
    assert!(replayed.not_sent.is_none(), "{replayed:?}");
    assert_eq!(subjects(&server, &elsewhere), "f1");
    assert_eq!(landings(&store, "f1"), Some(json!({ "landings": 1 })));

    let (_server, store, _root, _, logged, deletion) = a_deletion_behind_a_log_in_question();
    store.start_again().unwrap();
    let dropped = store.drop_save(&logged).unwrap();
    assert_eq!(dropped.to_be_tried, std::slice::from_ref(&deletion));
    assert_eq!(waiting(&store), [(deletion, false, false, None)]);
    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app).unwrap();
    assert!(replayed.not_sent.is_none(), "{replayed:?}");
    assert!(waiting(&store).is_empty());
}

/// The same after the copy is fetched again (`replace`): the deletion has
/// not been tried over the copy fetched, so a drop leaves it.
#[test]
fn a_drop_leaves_a_save_not_tried_since_the_copy_was_replaced() {
    let (_server, store, root, _, logged, deletion) = a_deletion_behind_a_log_in_question();
    std::fs::write(root.path().join("copy/HEAD"), "").unwrap();
    refresh(&store).unwrap();
    let dropped = store.drop_save(&logged).unwrap();
    assert_eq!(dropped.to_be_tried, std::slice::from_ref(&deletion));
    assert_eq!(waiting(&store), [(deletion, false, false, None)]);
}

/// The same after a refresh moves the branch to a newer server commit,
/// where another device made the log again: the deletion came to nothing
/// over the commit before, not over this one, so a drop leaves it, and the
/// next replay tries it there, and it deletes the log.
#[test]
fn a_drop_leaves_a_save_that_came_to_nothing_before_a_refresh_moved_the_branch() {
    let (server, store, _root, _, logged, deletion) = a_deletion_behind_a_log_in_question();
    let elsewhere = Server::change(&server.repo(), &[(&path("f1"), r#"{"landings":1}"#)]);
    refresh(&store).unwrap();
    assert_eq!(store.commit().unwrap(), elsewhere, "the branch moved");
    let dropped = store.drop_save(&logged).unwrap();
    assert_eq!(dropped.to_be_tried, std::slice::from_ref(&deletion));
    assert_eq!(waiting(&store), [(deletion, false, false, None)]);

    let app = Logbook::default();
    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app).unwrap();
    assert!(replayed.not_sent.is_none(), "{replayed:?}");
    assert_eq!(subjects(&server, &elsewhere), "Delete f1");
    assert_eq!(landings(&store, "f1"), None);
    assert!(waiting(&store).is_empty());
}

/// Three logs put in question, and the first answered by its deletion, read
/// over all three: it finds nothing there, and is held behind the others.
/// The second is kept after it and sent; the third is asked about again.
/// The deletion came to nothing over the tip before the second, never over
/// the second, so dropping the third leaves it, and the next replay, which
/// tries it there, drops it.
#[test]
fn a_drop_leaves_an_answer_held_before_a_save_kept_after_it() {
    let server = Server::start();
    let (store, _root) = fetched(&server.url());
    let first = kept(&store, log("f0", 1));
    kept(&store, log("f1", 1));
    let third = kept(&store, log("f2", 1));
    let shown = store.commit().unwrap();
    let elsewhere = Server::move_on(&server.repo());
    let app = Logbook {
        cautions: BTreeSet::from(["f0", "f1", "f2"]),
        ..Default::default()
    };
    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app).unwrap();
    assert_eq!(replayed.in_question.len(), 3, "{replayed:?}");

    let app = Logbook {
        cautions: BTreeSet::from(["f2"]),
        ..Default::default()
    };
    let deleting = |_: &str| json!({ "delete": "f0" }).to_string();
    let put = store.in_place_of(Some(MAY_WRITE), &first, Some(&shown), deleting, &app);
    let put = put.unwrap();
    assert!(put.not_sent.is_none(), "{put:?}");
    let Saved::Held { save: answer } = put.saved else {
        panic!("{put:?}");
    };
    assert_eq!(subjects(&server, &elsewhere), "Log f1");
    assert_eq!(
        waiting(&store),
        [
            (third.clone(), false, true, None),
            (answer.clone(), false, false, None)
        ]
    );

    let dropped = store.drop_save(&third).unwrap();
    assert_eq!(dropped.to_be_tried, std::slice::from_ref(&answer));
    assert_eq!(waiting(&store), [(answer, false, false, None)]);
    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app).unwrap();
    assert!(replayed.not_sent.is_none(), "{replayed:?}");
    assert!(waiting(&store).is_empty());
}

/// Edit the saves in `waiting.json`, as a file written otherwise would be.
fn edit_saves(root: &std::path::Path, edit: impl FnOnce(&mut Vec<Value>)) {
    let file = root.join("waiting.json");
    let mut record: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    edit(record["saves"].as_array_mut().unwrap());
    std::fs::write(&file, record.to_string()).unwrap();
}

/// A save never tried, before one that came to nothing (as a file can hold
/// them where a save's commit was found not here): dropping the save never
/// tried leaves the other, which came to nothing maybe only because of it.
#[test]
fn dropping_a_save_never_tried_leaves_one_that_came_to_nothing_after_it() {
    let (_server, store, root, _, logged, deletion) = a_deletion_behind_a_log_in_question();
    edit_saves(root.path(), |saves| saves[0]["in_question"] = json!(false));
    let dropped = store.drop_save(&logged).unwrap();
    assert_eq!(dropped.to_be_tried, std::slice::from_ref(&deletion));
    assert_eq!(waiting(&store), [(deletion, false, false, None)]);
}

/// Three logs put in question, and a correction asking for what the second
/// wrote, asked about as that log is not there. The first answered with no
/// server: the second is kept, and the correction, tried after it, comes to
/// nothing. The saves stay in the order they were tried, so the correction
/// is after the log not yet sent, and dropping the third leaves it: a save
/// on the branch is still to be sent, wherever it is.
#[test]
fn a_drop_leaves_a_save_that_came_to_nothing_over_one_not_yet_sent() {
    let server = Server::start();
    let (store, _root) = fetched(&server.url());
    let first = kept(&store, log("f0", 1));
    let logged = kept(&store, log("f1", 1));
    let corrected = kept(&store, correct("f1", 1));
    let third = kept(&store, log("f2", 1));
    Server::move_on(&server.repo());
    let app = Logbook {
        cautions: BTreeSet::from(["f0", "f1", "f2"]),
        ..Default::default()
    };
    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app).unwrap();
    assert_eq!(replayed.in_question.len(), 4, "{replayed:?}");

    let shown = store.commit().unwrap();
    let app = Logbook {
        cautions: BTreeSet::from(["f2"]),
        ..Default::default()
    };
    let put = store.in_place_of(None, &first, Some(&shown), confirming, &app);
    let Saved::Kept { save: answer, .. } = put.unwrap().saved else {
        panic!("not kept");
    };
    let dropped = store.drop_save(&third).unwrap();
    assert_eq!(dropped.to_be_tried, std::slice::from_ref(&corrected));
    assert_eq!(
        waiting(&store),
        [
            (answer, true, false, None),
            (logged, true, false, None),
            (corrected, false, false, None),
        ]
    );
}

/// A log made offline and then deleted, both after a log of another record,
/// and all but the deletion put in question; the deletion, read over the log
/// in question, held. The first answered with no server, and the log kept
/// after it as the person changed it: the deletion, tried after that, is
/// asked about, as the log changed since it was read. It stays after the log
/// it was tried over, so the next replay tries it over that log again, and
/// asks again, rather than trying it first, over no log, where it would come
/// to nothing and be dropped.
#[test]
fn a_save_asked_about_after_an_answer_is_tried_after_what_the_answer_kept() {
    let server = Server::start();
    let (store, _root) = fetched(&server.url());
    let first = kept(&store, log("f0", 1));
    let logged = kept(&store, log("f1", 1));
    let deletion = deleted(&store, "f1");
    Server::move_on(&server.repo());
    let app = Logbook {
        cautions: BTreeSet::from(["f0", "f1"]),
        ..Default::default()
    };
    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app).unwrap();
    assert_eq!(replayed.in_question.len(), 2, "{replayed:?}");

    let shown = store.commit().unwrap();
    let app = Logbook {
        changed: BTreeMap::from([("f1", 5)]),
        ..Default::default()
    };
    let put = store.in_place_of(None, &first, Some(&shown), confirming, &app);
    let put = put.unwrap();
    assert_eq!(put.in_question.len(), 1, "{put:?}");
    let Saved::Kept { save: answer, .. } = put.saved else {
        panic!("not kept");
    };
    assert_eq!(
        waiting(&store),
        [
            (answer, true, false, None),
            (logged, true, false, None),
            (deletion.clone(), false, true, None),
        ]
    );

    let elsewhere = Server::move_on(&server.repo());
    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app).unwrap();
    assert!(replayed.not_sent.is_none(), "{replayed:?}");
    assert_eq!(replayed.in_question.len(), 1, "{replayed:?}");
    assert_eq!(subjects(&server, &elsewhere), "Log f0\nLog f1");
    assert_eq!(waiting(&store), [(deletion, false, true, None)]);
}

/// A log made offline, put in question by a replay while the page still
/// shows its commit; then its deletion arrives, read there
/// (git-data-store#29). Answers the store, the server's commit before the
/// log, the server's now, the log's name, and what the deletion came to.
fn a_deletion_arriving_over_a_log_in_question(
    read_before: bool,
) -> (Server, GitStore, tempfile::TempDir, String, String, Put) {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let first = server.head();
    let logged = kept(&store, log("f1", 1));
    let shown = store.commit().unwrap();
    let elsewhere = Server::move_on(&server.repo());
    let app = Logbook {
        cautions: BTreeSet::from(["f1"]),
        ..Default::default()
    };
    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app).unwrap();
    assert_eq!(replayed.in_question.len(), 1, "{replayed:?}");
    let read_at = if read_before { first } else { shown };
    let intent = json!({ "delete": "f1" }).to_string();
    let put = store.put(Some(MAY_WRITE), &intent, Some(&read_at), &app);
    (server, store, root, elsewhere, logged, put.unwrap())
}

/// A deletion arriving over the log in question it was read over finds
/// nothing there, and is kept to be tried, answered as held, with an id of
/// its own; nothing is sent.
#[test]
fn a_deletion_arriving_over_a_save_in_question_it_was_read_over_is_held() {
    let (server, store, _root, elsewhere, logged, put) =
        a_deletion_arriving_over_a_log_in_question(false);
    assert!(put.not_sent.is_none(), "{put:?}");
    let Saved::Held { save: deletion } = put.saved else {
        panic!("{put:?}");
    };
    assert_eq!(
        waiting(&store),
        [(logged, false, true, None), (deletion, false, false, None)]
    );
    assert_eq!(server.head(), elsewhere, "nothing was sent");
    assert_eq!(store.commit().unwrap(), elsewhere);
}

/// The log kept, answered in its place: the deletion held as it arrived,
/// tried again after it, deletes it, and both are sent.
#[test]
fn a_deletion_held_as_it_arrived_deletes_the_record_once_its_save_is_kept() {
    let (server, store, _root, elsewhere, logged, _) =
        a_deletion_arriving_over_a_log_in_question(false);
    let shown = store.commit().unwrap();
    let app = Logbook::default();
    let put = store.in_place_of(Some(MAY_WRITE), &logged, Some(&shown), confirming, &app);
    let put = put.unwrap();
    assert!(put.not_sent.is_none(), "{put:?}");
    assert_eq!(subjects(&server, &elsewhere), "Log f1\nDelete f1");
    assert_eq!(landings(&store, "f1"), None);
    assert!(waiting(&store).is_empty());
}

/// The log dropped: the deletion held as it arrived goes with it.
#[test]
fn a_deletion_held_as_it_arrived_goes_once_its_save_is_dropped() {
    let (server, store, _root, elsewhere, logged, _) =
        a_deletion_arriving_over_a_log_in_question(false);
    let dropped = store.drop_save(&logged).unwrap();
    assert!(dropped.in_question.is_empty(), "{dropped:?}");
    assert!(dropped.to_be_tried.is_empty(), "{dropped:?}");
    assert!(waiting(&store).is_empty());
    assert_eq!(server.head(), elsewhere);
}

/// A log kept by a plain `put` after the deletion held as it arrived, and
/// sent with no replay: the deletion came to nothing over the commit before
/// that log, never over it, so dropping the log in question leaves it, and
/// the next replay, which tries it there, drops it.
#[test]
fn a_drop_leaves_a_deletion_held_as_it_arrived_before_a_save_put_after_it() {
    let (server, store, _root, elsewhere, logged, put) =
        a_deletion_arriving_over_a_log_in_question(false);
    let Saved::Held { save: deletion } = put.saved else {
        panic!("{put:?}");
    };
    let app = Logbook::default();
    let shown = store.commit().unwrap();
    let intent = log("f3", 1).to_string();
    let put = store
        .put(Some(MAY_WRITE), &intent, Some(&shown), &app)
        .unwrap();
    assert!(put.not_sent.is_none(), "{put:?}");
    assert!(matches!(put.saved, Saved::Kept { .. }), "{put:?}");
    assert_eq!(subjects(&server, &elsewhere), "Log f3");
    assert_eq!(app.asked.borrow().len(), 1, "sent with no replay");

    let dropped = store.drop_save(&logged).unwrap();
    assert_eq!(dropped.to_be_tried, std::slice::from_ref(&deletion));
    assert_eq!(waiting(&store), [(deletion, false, false, None)]);
    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app).unwrap();
    assert!(replayed.not_sent.is_none(), "{replayed:?}");
    assert!(waiting(&store).is_empty());
}

/// A deletion arriving read before the log in question was made is not read
/// over it: it comes to nothing, as before git-data-store#29.
#[test]
fn a_deletion_arriving_read_before_the_save_in_question_is_nothing() {
    let (_server, store, _root, _, logged, put) = a_deletion_arriving_over_a_log_in_question(true);
    assert_eq!(put.saved, Saved::Nothing);
    assert_eq!(waiting(&store), [(logged, false, true, None)]);
}

/// A log put in question by a replay; then another log is deleted, read
/// where the log in question is not, and another device deletes that log
/// too. Replayed, the deletion comes to nothing. Answers the saves waiting
/// after it, with the file written as version 2 first where `migrated`, as
/// 0.5 wrote it.
fn a_deletion_not_read_over_a_save_in_question(
    migrated: bool,
) -> Vec<(String, bool, bool, Option<String>)> {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    Server::change(&server.repo(), &[(&path("f2"), r#"{"landings":2}"#)]);
    refresh(&store).unwrap();
    kept(&store, log("f1", 1));
    Server::move_on(&server.repo());
    let app = Logbook {
        cautions: BTreeSet::from(["f1"]),
        ..Default::default()
    };
    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app).unwrap();
    assert_eq!(replayed.in_question.len(), 1, "{replayed:?}");
    deleted(&store, "f2");
    delete_elsewhere(&server.repo(), &path("f2"));
    if migrated {
        as_version_2(root.path());
    }

    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app).unwrap();
    assert!(replayed.not_sent.is_none(), "{replayed:?}");
    assert_eq!(replayed.in_question.len(), 1, "{replayed:?}");
    assert_eq!(app.asked.borrow().len(), 3);
    waiting(&store)
}

/// A save that came to nothing, replayed behind a save in question it was
/// not read over, is dropped once the push is taken, as before
/// git-data-store#27: it does not depend on that one.
#[test]
fn a_save_that_came_to_nothing_not_read_over_the_save_in_question_is_dropped() {
    let left = a_deletion_not_read_over_a_save_in_question(false);
    assert!(matches!(&left[..], [(_, false, true, None)]), "{left:?}");
}

/// Behind a save in question kept before 0.6.0, whose commits were not all
/// noted, which save was read over it can't be told: the save that came to
/// nothing is held.
#[test]
fn a_save_that_came_to_nothing_behind_one_kept_before_0_6_0_is_held() {
    let left = a_deletion_not_read_over_a_save_in_question(true);
    let held = matches!(&left[..], [(_, false, true, None), (_, false, false, None)]);
    assert!(held, "{left:?}");
}

/// Write `waiting.json` back as version 2, as 0.5 kept it: each save's id
/// its first commit, and none of what version 3 added.
fn as_version_2(root: &std::path::Path) {
    let file = root.join("waiting.json");
    let mut record: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    record["version"] = json!(2);
    for save in record["saves"].as_array_mut().unwrap() {
        save["id"] = save["commits"][0].clone();
        let save = save.as_object_mut().unwrap();
        for added in [
            "commits",
            "answered",
            "came_to_nothing_over",
            "not_all_noted",
        ] {
            save.remove(added);
        }
    }
    std::fs::write(&file, record.to_string()).unwrap();
}

/// A log kept by a replay, its commit made again, and the push refused; then
/// deleted, read over that commit, and the log put in question, all by 0.5,
/// which noted only the log's first commit. Answered in its place, as it
/// was, with no server, the deletion is kept over the answer. Put in
/// question again, the answer holds the deletion, which came to nothing:
/// that it was read over the save the answer carries on can't be told, as
/// the commit it was read at was not noted.
#[test]
fn a_save_that_came_to_nothing_behind_an_answer_to_one_kept_before_0_6_0_is_held() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    kept(&store, log("f1", 1));
    Server::move_on(&server.repo());
    let app = Logbook {
        contended: Some(&server),
        ..Default::default()
    };
    let replayed = store.replay_apart(MAY_WRITE, 1, &app).unwrap();
    assert!(matches!(replayed.not_sent, Some(Error::MovedOn(_))));
    deleted(&store, "f1");
    let app = Logbook {
        cautions: BTreeSet::from(["f1"]),
        ..Default::default()
    };
    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app).unwrap();
    assert_eq!(replayed.in_question.len(), 1, "{replayed:?}");
    as_version_2(root.path());
    let logged = waiting(&store)[0].0.clone();

    let shown = store.commit().unwrap();
    let as_it_was = |intent: &str| intent.to_string();
    let put = store.in_place_of(None, &logged, Some(&shown), as_it_was, &Logbook::default());
    let Saved::Kept { save: answer, .. } = put.unwrap().saved else {
        panic!("not kept");
    };
    let left = waiting(&store);
    assert!(matches!(&left[..], [_, (_, true, false, None)]), "{left:?}");
    let deletion = left[1].0.clone();
    Server::move_on(&server.repo());

    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app).unwrap();
    assert!(replayed.not_sent.is_none(), "{replayed:?}");
    assert_eq!(replayed.in_question.len(), 1, "{replayed:?}");
    assert_eq!(
        waiting(&store),
        [(answer, false, true, None), (deletion, false, false, None)]
    );
}

/// A save that comes to nothing with no save in question before it is
/// dropped once the push is taken, as before git-data-store#27, though a save
/// after it is in question.
#[test]
fn a_save_that_comes_to_nothing_before_any_in_question_is_dropped() {
    let server = Server::start();
    let (store, _root) = fetched(&server.url());
    let first = server.head();
    kept(&store, log("f3", 2));
    let logged = kept(&store, log("f1", 1));
    // Another device sent f3 already, as it was.
    Server::change(&server.repo(), &[(&path("f3"), r#"{"landings":2}"#)]);

    let app = Logbook {
        cautions: BTreeSet::from(["f1"]),
        ..Default::default()
    };
    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app).unwrap();
    assert!(replayed.not_sent.is_none(), "{replayed:?}");
    assert_eq!(app.asked.borrow().len(), 2);
    assert_eq!(subjects(&server, &first), "Made elsewhere");
    assert_eq!(waiting(&store), [(logged, false, true, None)]);
}

/// Confirm a log's cautions, answering it in its place.
fn confirming(intent: &str) -> String {
    let mut intent: Value = serde_json::from_str(intent).unwrap();
    intent["confirmed"] = json!(true);
    intent.to_string()
}

/// A log kept by a replay, its commit made again on a new tip, and the push
/// refused; then deleted, read over that new commit, not over the log's
/// first (its id). Put in question by the next replay, the log holds the
/// deletion, which waits, to be tried; kept, the deletion deletes it.
#[test]
fn a_deletion_read_over_a_save_committed_again_by_a_replay_is_held() {
    let server = Server::start();
    let (store, _root) = fetched(&server.url());
    let logged = kept(&store, log("f1", 1));
    Server::move_on(&server.repo());
    let app = Logbook {
        contended: Some(&server),
        ..Default::default()
    };
    let replayed = store.replay_apart(MAY_WRITE, 1, &app).unwrap();
    assert!(matches!(replayed.not_sent, Some(Error::MovedOn(_))));
    let again = store.commit().unwrap();
    assert_ne!(again, logged, "its commit made again");
    let deletion = deleted(&store, "f1");

    let app = Logbook {
        cautions: BTreeSet::from(["f1"]),
        ..Default::default()
    };
    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app).unwrap();
    assert!(replayed.not_sent.is_none(), "{replayed:?}");
    assert_eq!(replayed.in_question.len(), 1);
    assert_eq!(
        waiting(&store),
        [
            (logged.clone(), false, true, None),
            (deletion, false, false, None)
        ]
    );

    let elsewhere = server.head();
    let shown = store.commit().unwrap();
    let put = store.in_place_of(Some(MAY_WRITE), &logged, Some(&shown), confirming, &app);
    let put = put.unwrap();
    assert!(put.not_sent.is_none(), "{put:?}");
    assert_eq!(subjects(&server, &elsewhere), "Log f1\nDelete f1");
    assert_eq!(landings(&store, "f1"), None);
    assert!(waiting(&store).is_empty());
}

/// Each save's id, the commits that have carried it, and those that carried
/// the save it answered, as `waiting.json` notes them.
fn carried(root: &std::path::Path) -> Vec<(String, Vec<String>, Vec<String>)> {
    let file = std::fs::read(root.join("waiting.json")).unwrap();
    let record: Value = serde_json::from_slice(&file).unwrap();
    assert_eq!(record["version"], 3);
    let saves = record["saves"].as_array().unwrap().iter();
    let strings = |value: &Value| {
        let values = value.as_array().unwrap().iter();
        values.map(|v| v.as_str().unwrap().to_string()).collect()
    };
    saves
        .map(|save| {
            (
                save["id"].as_str().unwrap().to_string(),
                strings(&save["commits"]),
                strings(&save["answered"]),
            )
        })
        .collect()
}

/// A save's id is its own, tied to no commit (git-data-store#29): it stays
/// the same when a replay commits the save again, and when it is put in
/// question, and `waiting.json` notes each commit that has carried it. An
/// answer in its place is a save with a new id, which notes those commits
/// apart from its own.
#[test]
fn a_save_keeps_its_id_and_notes_each_commit_that_carried_it() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let logged = kept(&store, log("f1", 1));
    let first = store.commit().unwrap();
    assert_ne!(logged, first, "an id of its own");
    assert_eq!(
        carried(root.path()),
        [(logged.clone(), vec![first.clone()], vec![])]
    );

    Server::move_on(&server.repo());
    let app = Logbook {
        contended: Some(&server),
        ..Default::default()
    };
    let replayed = store.replay_apart(MAY_WRITE, 1, &app).unwrap();
    assert!(matches!(replayed.not_sent, Some(Error::MovedOn(_))));
    let again = store.commit().unwrap();
    assert_ne!(again, first, "its commit made again");
    let both = vec![first.clone(), again.clone()];
    let as_now = [(logged.clone(), both.clone(), vec![])];
    assert_eq!(carried(root.path()), as_now);

    let app = Logbook {
        cautions: BTreeSet::from(["f1"]),
        ..Default::default()
    };
    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app).unwrap();
    assert_eq!(replayed.in_question.len(), 1, "{replayed:?}");
    assert_eq!(waiting(&store), [(logged.clone(), false, true, None)]);
    assert_eq!(carried(root.path()), as_now);

    let shown = store.commit().unwrap();
    let put = store.in_place_of(None, &logged, Some(&shown), confirming, &app);
    let Saved::Kept {
        save: answer,
        commit,
    } = put.unwrap().saved
    else {
        panic!("not kept");
    };
    assert_ne!(answer, logged, "a new id");
    assert_ne!(answer, commit, "an id of its own");
    assert_eq!(carried(root.path()), [(answer, vec![commit], both)]);
}

/// A save answered in its place by one that writes another record: a save
/// put in question after it, about that record, depends on the answer, by
/// the answer's own commit, not the commit of the save it answered, as in
/// 0.5.
#[test]
fn a_save_asked_about_what_an_answer_wrote_depends_on_the_answer() {
    let server = Server::start();
    let (store, _root) = fetched(&server.url());
    let logged = kept(&store, log("f1", 1));
    Server::move_on(&server.repo());
    let app = Logbook {
        cautions: BTreeSet::from(["f1"]),
        ..Default::default()
    };
    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app).unwrap();
    assert_eq!(replayed.in_question.len(), 1, "{replayed:?}");

    let shown = store.commit().unwrap();
    let elsewhere = |_: &str| log("f2", 2).to_string();
    let put = store.in_place_of(None, &logged, Some(&shown), elsewhere, &app);
    let Saved::Kept { save: answer, .. } = put.unwrap().saved else {
        panic!("not kept");
    };
    let corrected = kept(&store, correct("f2", 3));

    Server::move_on(&server.repo());
    let app = Logbook {
        cautions: BTreeSet::from(["f2"]),
        ..Default::default()
    };
    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app).unwrap();
    let asked: Vec<_> = replayed
        .in_question
        .iter()
        .map(|q| (&q.save, &q.question.depends_on))
        .collect();
    assert_eq!(
        asked,
        [(&answer, &None), (&corrected, &Some(answer.clone()))]
    );
}

/// A log in question answered in its place, as it was, with no server: a
/// save with a new id, and the deletion behind it kept over it. Put in
/// question again by the next replay, the answer holds the deletion, which
/// was read over the log's first commit, not the answer's: it waits, to be
/// tried; and the answer kept, it deletes the log.
#[test]
fn a_deletion_behind_a_save_answered_in_its_place_is_held() {
    let (server, store, _root, _, logged, deletion) = a_deletion_behind_a_log_in_question();
    let shown = store.commit().unwrap();
    let as_it_was = |intent: &str| intent.to_string();
    let put = store.in_place_of(None, &logged, Some(&shown), as_it_was, &Logbook::default());
    let Saved::Kept { save: answer, .. } = put.unwrap().saved else {
        panic!("not kept");
    };
    assert_ne!(answer, logged, "a new id");
    let both = [
        (answer.clone(), true, false, None),
        (deletion.clone(), true, false, None),
    ];
    assert_eq!(waiting(&store), both);
    Server::move_on(&server.repo());

    let app = Logbook {
        cautions: BTreeSet::from(["f1"]),
        ..Default::default()
    };
    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app).unwrap();
    assert!(replayed.not_sent.is_none(), "{replayed:?}");
    assert_eq!(replayed.in_question.len(), 1);
    assert_eq!(
        waiting(&store),
        [
            (answer.clone(), false, true, None),
            (deletion, false, false, None)
        ]
    );

    let elsewhere = server.head();
    let shown = store.commit().unwrap();
    let put = store.in_place_of(Some(MAY_WRITE), &answer, Some(&shown), confirming, &app);
    let put = put.unwrap();
    assert!(put.not_sent.is_none(), "{put:?}");
    assert_eq!(subjects(&server, &elsewhere), "Log f1\nDelete f1");
    assert_eq!(landings(&store, "f1"), None);
    assert!(waiting(&store).is_empty());
}

/// The cost of holding, as it is known (git-data-store#27): a deletion of
/// another record, read over a save in question and held behind it as another device deleted
/// that record too, is tried again once the save is kept. Meanwhile that
/// device made the record again with the same content: the deletion, compared
/// by content, finds it as it read it, and deletes it, with no one asked.
#[test]
fn a_deletion_held_deletes_a_record_made_again_with_the_same_content() {
    let server = Server::start();
    let (store, _root) = fetched(&server.url());
    Server::change(&server.repo(), &[(&path("f2"), r#"{"landings":2}"#)]);
    refresh(&store).unwrap();
    let logged = kept(&store, log("f1", 1));
    let deletion = deleted(&store, "f2");
    delete_elsewhere(&server.repo(), &path("f2"));

    let app = Logbook {
        cautions: BTreeSet::from(["f1"]),
        ..Default::default()
    };
    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app).unwrap();
    assert!(replayed.not_sent.is_none(), "{replayed:?}");
    assert_eq!(app.asked.borrow().len(), 2);
    assert_eq!(
        waiting(&store),
        [(logged, false, true, None), (deletion, false, false, None)]
    );

    // Made again elsewhere, as it was; then the log fits.
    let elsewhere = Server::change(&server.repo(), &[(&path("f2"), r#"{"landings":2}"#)]);
    let app = Logbook::default();
    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app).unwrap();
    assert!(replayed.not_sent.is_none(), "{replayed:?}");
    assert!(replayed.in_question.is_empty(), "{replayed:?}");
    assert_eq!(subjects(&server, &elsewhere), "Log f1\nDelete f2");
    assert_eq!(landings(&store, "f2"), None, "deleted, unasked");
    assert!(waiting(&store).is_empty());
}

/// Delete a file on the server's branch, as another device would.
fn delete_elsewhere(repo: &std::path::Path, path: &str) {
    let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
    let message = "Deleted elsewhere";
    let commit = format!(
        "commit refs/heads/main\ncommitter Elsewhere <elsewhere@example.invalid> {now} +0000\n\
         data {}\n{message}\nfrom refs/heads/main^0\nD {path}\n",
        message.len()
    );
    feed_git(repo, &["fast-import", "--quiet"], commit.as_bytes());
}

/// An answer needs no server: nothing in it fetches. Made with no token, it
/// is a commit here, shown, and sent later; made with one while the server's
/// branch has moved on, it is `MovedOn`, and waits.
#[test]
fn an_answer_with_no_server_is_a_commit_here_and_sent_later() {
    let server = Server::start();
    let (store, _root) = fetched(&server.url());
    let logged = kept(&store, log("f1", 1));
    let other = kept(&store, log("f2", 2));
    let app = Logbook {
        cautions: BTreeSet::from(["f1", "f2"]),
        ..Default::default()
    };
    Server::move_on(&server.repo());
    store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app).unwrap();
    let elsewhere = server.head();
    let confirm = |intent: &str| {
        let mut intent: Value = serde_json::from_str(intent).unwrap();
        intent["confirmed"] = json!(true);
        intent.to_string()
    };

    let shown = store.commit().unwrap();
    let put = store.in_place_of(None, &logged, Some(&shown), confirm, &app);
    let put = put.unwrap();
    assert!(put.not_sent.is_some(), "{put:?}");
    assert!(matches!(put.saved, Saved::Kept { .. }), "{put:?}");
    assert_eq!(landings(&store, "f1"), Some(json!({ "landings": 1 })));
    assert_eq!(server.head(), elsewhere);

    let last = Server::move_on(&server.repo());
    let shown = store.commit().unwrap();
    let put = store.in_place_of(Some(MAY_WRITE), &other, Some(&shown), confirm, &app);
    let put = put.unwrap();
    assert!(matches!(put.not_sent, Some(Error::MovedOn(_))), "{put:?}");
    assert_eq!(server.head(), last);
    assert_eq!(landings(&store, "f2"), Some(json!({ "landings": 2 })));

    store
        .replay_apart(MAY_WRITE, REPLAY_ROUNDS, &Logbook::default())
        .unwrap();
    assert_eq!(subjects(&server, &last), "Log f1\nLog f2");
    assert!(waiting(&store).is_empty());
}

/// The safety net: a `Keep` written without the comparison, over a file
/// changed since the save was read, is put in question as it arrives. Where
/// what it was read at can't be read, a file the server has counts as
/// changed, and a new one, or one only a save here wrote, does not.
#[test]
fn a_keep_without_the_comparison_is_put_in_question_on_arrival() {
    let server = Server::start();
    Server::change(&server.repo(), &[(&path("f1"), r#"{"landings":1}"#)]);
    let (store, _root) = fetched(&server.url());
    let read_at = store.commit().unwrap();
    kept(&store, correct("f1", 3));
    let shown = store.commit().unwrap();
    let unchecked = Logbook {
        unchecked: true,
        ..Default::default()
    };

    let intent = correct("f1", 2).to_string();
    let question = asked_on_tip(store.put(None, &intent, Some(&read_at), &unchecked));
    assert_eq!(question.kind, QuestionKind::Clash);
    assert_eq!(question.path, Some(path("f1")));
    assert_eq!(store.commit().unwrap(), shown);
    let question = asked_on_tip(store.put(None, &intent, Some(NOWHERE), &unchecked));
    assert_eq!(question.path, Some(path("f1")));
    let new = log("f9", 1).to_string();
    kept_on_tip(store.put(None, &new, Some(NOWHERE), &unchecked));
    let again = correct("f9", 2).to_string();
    kept_on_tip(store.put(None, &again, Some(NOWHERE), &unchecked));
    kept_on_tip(store.put(None, &intent, Some(&store.commit().unwrap()), &unchecked));
    assert_eq!(landings(&store, "f1"), Some(json!({ "landings": 2 })));
}

/// A changeset the store refuses is asked about; a disk that fails while
/// the commit is made is an error, the save not made, and nobody asked.
#[test]
fn a_disk_error_on_arrival_is_not_a_refusal() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    kept(&store, log("f1", 1));
    let before = waiting(&store);
    let shown = store.commit().unwrap();

    let beneath = Writes(writes(&[(&format!("{}/x", path("f1")), "{}")]));
    let question = asked_on_tip(store.put(None, "{}", None, &beneath));
    assert_eq!(question.kind, QuestionKind::Refused);

    let objects = root.path().join("copy/objects");
    may_write(&objects, false);
    let new = Writes(writes(&[(&path("f2"), r#"{"landings":2}"#)]));
    let failed = store.put(None, "{}", None, &new);
    may_write(&objects, true);
    assert!(matches!(failed, Err(Error::Other(_))), "{failed:?}");
    assert_eq!(store.commit().unwrap(), shown);
    assert_eq!(waiting(&store), before);
}

/// An answer stopped at each step of its write leaves the save in question
/// as it was, or the answer kept, whole; and the next use goes on.
#[test]
fn an_answer_stopped_at_each_step_leaves_it_whole() {
    for (point, finished) in [
        ("put: built", false),
        ("keep: journal written", false),
        ("keep: branch moved", true),
    ] {
        let server = Server::start();
        let (store, _root) = fetched(&server.url());
        let logged = kept(&store, log("f1", 1));
        let corrected = kept(&store, correct("f1", 2));
        Server::move_on(&server.repo());
        let app = Logbook {
            cautions: BTreeSet::from(["f1"]),
            ..Default::default()
        };
        store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app).unwrap();
        let shown = store.commit().unwrap();
        let confirm = |intent: &str| {
            let mut intent: Value = serde_json::from_str(intent).unwrap();
            intent["confirmed"] = json!(true);
            intent.to_string()
        };

        stopped_at(point, || {
            store.in_place_of(None, &logged, Some(&shown), confirm, &app)
        });
        // What the app does when it starts again: a read, then `waiting`.
        let f1 = landings(&store, "f1");
        let saves = waiting(&store);
        assert_eq!(f1.is_some(), finished, "{point}");
        assert_eq!(
            saves.iter().all(|save| save.1),
            finished,
            "{point}: {saves:?}"
        );
        if !finished {
            assert_eq!(saves[0], (logged.clone(), false, true, None), "{point}");
            let put = store.in_place_of(None, &logged, Some(&shown), confirm, &app);
            assert!(matches!(put.unwrap().saved, Saved::Kept { .. }), "{point}");
        }
        assert_eq!(landings(&store, "f1"), Some(json!({ "landings": 2 })));
        let last = waiting(&store).pop().unwrap();
        assert_eq!(last, (corrected, true, false, None), "{point}");
    }
}

/// The error of a replay that failed, of the save `save` (none for one not
/// kept yet), about the log `id`.
fn failed(save: Option<&str>, id: &str) -> Error {
    Error::ReplayFailed {
        save: save.map(str::to_string),
        why: format!("{id} can't be read"),
    }
}

/// The file of saves waiting, as it is on the disk.
fn waiting_file(root: &tempfile::TempDir) -> Vec<u8> {
    std::fs::read(root.path().join("waiting.json")).unwrap()
}

/// A replay that fails as the save arrives keeps nothing, and the call
/// answers the application's error, not a question; the save waiting before
/// it is not sent (git-data-store#26).
#[test]
fn a_replay_that_fails_on_arrival_keeps_nothing_and_answers_the_error() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let first = server.head();
    kept(&store, log("f1", 1));
    let shown = store.commit().unwrap();
    let file = waiting_file(&root);

    let app = Logbook {
        failing: Some("f2"),
        ..Default::default()
    };
    let intent = log("f2", 2).to_string();
    let put = store.put(Some(MAY_WRITE), &intent, None, &app);
    assert_eq!(put.unwrap_err(), failed(None, "f2"), "naming no save kept");
    assert_eq!(store.commit().unwrap(), shown);
    assert_eq!(waiting_file(&root), file);
    assert_eq!(server.head(), first, "nothing was sent");
}

/// A replay apart that fails after saves that fit, and one asked about,
/// leaves the branch, the saves waiting and the server as they were, and
/// answers the error: none is kept, dropped, put in question or sent. The
/// next, with the failure gone, replays them all and sends them
/// (git-data-store#26).
#[test]
fn a_replay_that_fails_apart_after_saves_that_fit_changes_nothing() {
    let server = Server::start();
    let (store, _root) = fetched(&server.url());
    kept(&store, log("f1", 1));
    kept(&store, log("f2", 2));
    let third = kept(&store, log("f3", 3));
    Server::move_on(&server.repo());
    // Fetched already, so that the round's own refresh, a write of its own
    // before the replay, notes no more than when it fetched.
    refresh(&store).unwrap();
    let elsewhere = server.head();
    let shown = store.commit().unwrap();
    let before = store.waiting().unwrap();

    let app = Logbook {
        cautions: BTreeSet::from(["f2"]),
        failing: Some("f3"),
        ..Default::default()
    };
    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app);
    assert_eq!(replayed.unwrap_err(), failed(Some(&third), "f3"));
    assert_eq!(
        app.asked.borrow().len(),
        3,
        "the saves before it were tried"
    );
    assert_eq!(store.commit().unwrap(), shown);
    let after = store.waiting().unwrap();
    assert_eq!(after.saves, before.saves);
    assert_eq!(after.backed_up, before.backed_up);
    assert!(after.disagreement.is_none() && !after.in_doubt, "{after:?}");
    assert_eq!(server.head(), elsewhere, "nothing was sent");

    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &Logbook::default());
    let replayed = replayed.unwrap();
    assert!(replayed.not_sent.is_none(), "{replayed:?}");
    assert!(replayed.in_question.is_empty(), "{replayed:?}");
    assert_eq!(subjects(&server, &elsewhere), "Log f1\nLog f2\nLog f3");
    assert!(waiting(&store).is_empty());
    assert_eq!(store.commit().unwrap(), server.head());
}

/// An answer in its place whose replay fails is not made: of the new save, or
/// of a save tried again after it. The save in question
/// stays as it was, and nothing is written or sent. With the failure gone,
/// the answer is made, and every save sent (git-data-store#26).
#[test]
fn an_answer_whose_replay_fails_is_not_made() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let logged = kept(&store, log("f1", 1));
    let other = kept(&store, log("f2", 2));
    Server::move_on(&server.repo());
    let app = Logbook {
        cautions: BTreeSet::from(["f1", "f2"]),
        ..Default::default()
    };
    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app).unwrap();
    assert_eq!(replayed.in_question.len(), 2);
    let elsewhere = server.head();
    let shown = store.commit().unwrap();
    let file = waiting_file(&root);
    let as_it_was = |what: &str| {
        assert_eq!(store.commit().unwrap(), shown, "{what}");
        assert_eq!(waiting_file(&root), file, "{what}");
        assert_eq!(server.head(), elsewhere, "{what}: nothing was sent");
    };

    for (failing, save) in [("f1", None), ("f2", Some(other.as_str()))] {
        let app = Logbook {
            failing: Some(failing),
            ..Default::default()
        };
        let why = failed(save, failing);
        let put = store.in_place_of(Some(MAY_WRITE), &logged, Some(&shown), confirming, &app);
        assert_eq!(put.unwrap_err(), why, "in place of, {failing} failing");
        as_it_was(&format!("in place of, {failing} failing"));
    }
    let app = Logbook::default();
    let put = store.in_place_of(Some(MAY_WRITE), &logged, Some(&shown), confirming, &app);
    let put = put.unwrap();
    assert!(put.not_sent.is_none(), "{put:?}");
    assert!(matches!(put.saved, Saved::Kept { .. }), "{put:?}");
    assert!(put.in_question.is_empty(), "{put:?}");
    assert_eq!(subjects(&server, &elsewhere), "Log f1\nLog f2");
    assert!(waiting(&store).is_empty());
}

/// A replay apart whose first round is kept and meets a server that moved
/// on, and whose second fails: what the first round wrote stands (a save put
/// in question, one kept on the branch), the error is answered alone, and
/// `waiting` says what it left. The second writes nothing more
/// (git-data-store#26).
#[test]
fn a_replay_that_fails_in_a_second_round_leaves_what_the_first_wrote() {
    let server = Server::start();
    let (store, _root) = fetched(&server.url());
    let first = server.head();
    let logged = kept(&store, log("f1", 1));
    let other = kept(&store, log("f2", 2));
    Server::move_on(&server.repo());
    assert!(waiting(&store).iter().all(|save| save.1 && !save.2));

    // Each round asks about f1 and f2: f2 fails from the third replay on, in
    // the second round, after another device pushed during the first.
    let app = Logbook {
        cautions: BTreeSet::from(["f1"]),
        contended: Some(&server),
        failing: Some("f2"),
        failing_after: 2,
        ..Default::default()
    };
    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app);
    assert_eq!(replayed.unwrap_err(), failed(Some(&other), "f2"));
    assert_eq!(app.asked.borrow().len(), 4, "two rounds of two");
    assert_eq!(
        waiting(&store),
        [(logged, false, true, None), (other, true, false, None)],
        "as the first round left them"
    );
    assert_eq!(landings(&store, "f2"), Some(json!({ "landings": 2 })));
    assert!(landings(&store, "f1").is_none());
    let sent = subjects(&server, &first);
    assert!(!sent.contains("Log"), "nothing was sent: {sent}");
}

/// A save to be tried that the application fails at every time (here after
/// `start_again`, which keeps every save, to be tried) is dropped by the id
/// the error names, without trying any save, so that another failing too
/// does not hold it; the next replay then sends the rest (git-data-store#26).
#[test]
fn a_save_to_be_tried_that_fails_is_dropped_by_its_id() {
    let server = Server::start();
    let (store, _root) = fetched(&server.url());
    let logged = kept(&store, log("f1", 1));
    let other = kept(&store, log("f2", 2));
    Server::move_on(&server.repo());
    refresh(&store).unwrap();
    let again = store.start_again().unwrap();
    let ids: Vec<_> = again
        .iter()
        .map(|save| (&save.id, save.committed))
        .collect();
    assert_eq!(
        ids,
        [(&logged, false), (&other, false)],
        "kept, to be tried"
    );
    let elsewhere = server.head();

    let app = Logbook {
        failing: Some("f1"),
        ..Default::default()
    };
    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app);
    let error = replayed.unwrap_err();
    assert_eq!(error, failed(Some(&logged), "f1"));
    let Error::ReplayFailed { save: Some(id), .. } = error else {
        panic!("{error:?}");
    };
    assert_eq!(
        waiting(&store),
        [
            (logged.clone(), false, false, None),
            (other.clone(), false, false, None)
        ]
    );

    app.asked.borrow_mut().clear();
    let dropped = store.drop_save(&id).unwrap();
    assert!(dropped.in_question.is_empty(), "{dropped:?}");
    assert_eq!(dropped.to_be_tried, std::slice::from_ref(&other));
    assert!(app.asked.borrow().is_empty(), "no save was tried");
    assert_eq!(waiting(&store), [(other, false, false, None)]);
    assert_eq!(server.head(), elsewhere);
    store.drop_save(&id).unwrap_err();

    let replayed = store.replay_apart(MAY_WRITE, REPLAY_ROUNDS, &app).unwrap();
    assert!(replayed.not_sent.is_none() && replayed.in_question.is_empty());
    assert_eq!(subjects(&server, &elsewhere), "Log f2");
    assert!(waiting(&store).is_empty());
}

/// A save on the branch (one with a commit) is not dropped: the drop is
/// refused, and nothing is written. `start_again` first makes it to be tried
/// (git-data-store#26).
#[test]
fn a_save_on_the_branch_is_refused_by_a_drop() {
    let server = Server::start();
    let (store, root) = fetched(&server.url());
    let logged = kept(&store, log("f1", 1));
    let shown = store.commit().unwrap();
    let file = waiting_file(&root);

    let error = store.drop_save(&logged).unwrap_err();
    assert!(error.why().contains("on the branch"), "{error}");
    assert_eq!(waiting(&store), [(logged, true, false, None)]);
    assert_eq!(waiting_file(&root), file);
    assert_eq!(store.commit().unwrap(), shown);
}
