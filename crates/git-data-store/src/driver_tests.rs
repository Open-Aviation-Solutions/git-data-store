// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Replaying the saves waiting apart, against a git server the test starts,
//! with a small logbook of the tests' own.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use crate::driver::{InQuestion, Question, QuestionKind, Replay, Replayed};
use crate::testing::{fetched, git, refresh, stopped_at, when_at, writes, Server, MAY_WRITE};
use crate::{three_way, Base, Compared, Error, FieldClash, Files, GitStore, REPLAY_ROUNDS};

/// A logbook: each log is `logs/<id>.json`, `{"landings": n}`. An intent is
/// `{"log": id, "landings": n}`, a new log, or `{"correct": id, "landings":
/// n}`, a correction of one. Both compare three ways. A log with
/// `"confirmed": true` has had its cautions confirmed.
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
    let kept = store.keep(None, &save, id, &intent.to_string(), None, None);
    kept.unwrap().save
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

/// A save about another record is sent past one in question, and one whose
/// record is there already is dropped once the push is taken.
#[test]
fn a_save_about_another_record_is_sent_past_one_in_question() {
    let server = Server::start();
    let (store, _root) = fetched(&server.url());
    let first = server.head();
    let logged = kept(&store, log("f1", 1));
    kept(&store, log("f2", 3));
    kept(&store, log("f3", 2));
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
    assert_eq!(waiting(&store), [(logged, false, true, None)]);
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
        let kept = store.keep(Some(MAY_WRITE), &save, "Log f1", &intent, None, None);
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
    let kept = store.keep(Some(MAY_WRITE), &save, "Log f1", &intent, None, None);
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
    let asked = kept(&store, log("f2", 2));
    let nothing = kept(&store, log("f3", 3));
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
        [in_question.clone(), (nothing, false, false, None)]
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
    store
        .keep(None, &save, "f9", &new, Some(NOWHERE), None)
        .unwrap();
    let again = correct("f9", 2).to_string();
    let save = writes(&[(&path("f9"), r#"{"landings":2}"#)]);
    store
        .keep(None, &save, "f9", &again, Some(NOWHERE), None)
        .unwrap();
    let unknown = correct("f1", 4).to_string();
    let save = writes(&[(&path("f1"), r#"{"landings":4}"#)]);
    let unknown = store.keep(None, &save, "f1", &unknown, Some(NOWHERE), None);
    let unknown = unknown.unwrap().save;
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
