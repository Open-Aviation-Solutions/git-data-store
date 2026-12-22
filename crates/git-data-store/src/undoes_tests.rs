// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! An answer stands over the saves held when it was given (git-data-store#69):
//! two devices of one person, over a git server the test starts, with one
//! made-up record. The store is opened anew for every call, as an app started
//! again would open it, so each test is of a restart between its steps too.

use serde_json::{json, Value};
use tempfile::{tempdir, TempDir};

use crate::repository::Repository;
use crate::testing::{git, stopped_at, writes, Server, MAY_WRITE};
use crate::undoes::undoes;
use crate::{
    commit_id, three_way, Base, Changeset, Compared, Files, GitStore, InQuestion, Put, Question,
    QuestionKind, Replay, Replayed, Saved, REPLAY_ROUNDS,
};

/// Keeps the record `r1`, in a file named by its date. An intent is the record
/// as its form was saved, whole, compared three ways; or null, its deletion.
struct App;

fn read(files: &Files) -> Option<(String, Value)> {
    let found = files.read("logs/*--r1.json").unwrap().pop();
    found.map(|file| (file.path, serde_json::from_str(&file.text).unwrap()))
}

impl Replay for App {
    fn replay(&self, intent: &str, was: Option<&Files>, now: &Files) -> Replayed {
        let asked: Option<Value> = serde_json::from_str(intent).unwrap();
        let was = match was.map(read) {
            None => Base::Unknown,
            Some(found) => found.map_or(Base::Absent, |(_, record)| Base::Present(record)),
        };
        let (path, now) = read(now).unzip();
        let (compared, made) = three_way(&was, asked.as_ref(), now.as_ref());
        let record = match compared {
            Compared::AlreadyThere => return Replayed::Nothing,
            Compared::Unchanged => asked,
            Compared::Merged(record) => Some(record),
            Compared::Clash(fields) => {
                return Replayed::Ask(Question {
                    kind: QuestionKind::Clash,
                    why: "changed".to_string(),
                    path,
                    fields,
                    read_at: None,
                    depends_on: None,
                })
            }
        };
        let mut changeset = Changeset::default();
        if let Some(record) = &record {
            let date = record["date"].as_str().unwrap();
            let to = format!("logs/{date}--r1.json");
            changeset = writes(&[(&to, &record.to_string())]);
        }
        let kept = |path: &String| changeset.writes.iter().any(|file| &file.path == path);
        changeset.deletes = path.into_iter().filter(|path| !kept(path)).collect();
        Replayed::Keep {
            changeset,
            message: "Save r1".to_string(),
            compared: Some(made),
        }
    }
}

struct Two {
    server: Server,
    here: TempDir,
    there: TempDir,
}

fn record(notes: &str, landings: u64) -> Value {
    json!({ "id": "r1", "date": "2025-03-01", "notes": notes, "landings": landings })
}

impl Two {
    fn new() -> Two {
        let server = Server::start();
        let first = record("As logged", 1).to_string();
        Server::change(&server.repo(), &[("logs/2025-03-01--r1.json", &first)]);
        let two = Two {
            server,
            here: tempdir().unwrap(),
            there: tempdir().unwrap(),
        };
        crate::testing::refresh(&two.store()).unwrap();
        two
    }

    fn store(&self) -> GitStore {
        crate::testing::store(self.here.path(), &self.server.url())
    }

    /// The commit shown here now.
    fn shown(&self) -> String {
        self.store().commit().unwrap()
    }

    /// The record's form saved here, read at a commit (none: the one shown).
    fn save(&self, read_at: Option<&str>, asked: &Value) -> Saved {
        let put = self.store().put(None, &asked.to_string(), read_at, &App);
        put.unwrap().saved
    }

    /// The record saved on the other device, over the server's newest, and
    /// sent.
    fn theirs(&self, asked: &Value) {
        let there = crate::testing::store(self.there.path(), &self.server.url());
        crate::testing::refresh(&there).unwrap();
        let put = there.put(Some(MAY_WRITE), &asked.to_string(), None, &App);
        let put = put.unwrap();
        assert!(matches!(put.saved, Saved::Kept { .. }), "{put:?}");
        assert!(put.not_sent.is_none(), "{put:?}");
    }

    fn send(&self) -> Vec<InQuestion> {
        let replayed = self.store().replay_apart(MAY_WRITE, REPLAY_ROUNDS, &App);
        let replayed = replayed.unwrap();
        assert!(replayed.not_sent.is_none(), "{replayed:?}");
        replayed.in_question
    }

    /// Saved again in place of a save in question, over what is shown.
    fn answer(&self, token: Option<&str>, save: &str, asked: &Value) -> Put {
        let shown = self.shown();
        let intent = |_: &str| asked.to_string();
        let put = self
            .store()
            .in_place_of(token, save, Some(&shown), intent, &App);
        put.unwrap()
    }

    fn here(&self) -> Option<Value> {
        read(&self.store().files()).map(|(_, record)| record)
    }

    fn on_the_server(&self) -> Value {
        let path = git(
            &self.server.repo(),
            &["ls-tree", "--name-only", "main:logs"],
        );
        let text = git(
            &self.server.repo(),
            &["show", &format!("main:logs/{}", path.trim())],
        );
        serde_json::from_str(&text).unwrap()
    }

    fn waiting(&self) -> usize {
        self.store().waiting().unwrap().saves.len()
    }

    /// "Mine" saved here offline, and the form opened again over it; "Theirs"
    /// sent from the other device, and "Mine" put in question by a send; then
    /// the open form saved as `held`, which is there already. Answers the
    /// save in question, and the one held.
    fn held(theirs: &Value, held: &Value) -> (Two, String, String) {
        let two = Two::new();
        two.save(None, &record("Mine", 1));
        let open = two.shown();
        two.theirs(theirs);
        let first = one(two.send());
        let Saved::Held { save } = two.save(Some(&open), held) else {
            panic!("not held");
        };
        (two, first, save)
    }

    /// The same, with the form saved as theirs has it: the issue's steps.
    fn theirs_held() -> (Two, String, String) {
        Two::held(&record("Theirs", 1), &record("Theirs", 1))
    }
}

/// The one save in question.
fn one(in_question: Vec<InQuestion>) -> String {
    let [asked] = &in_question[..] else {
        panic!("{in_question:?}");
    };
    asked.save.clone()
}

/// That the held save alone is asked about, as a clash over the notes.
fn asked_about_the_notes(in_question: &[InQuestion], held: &str, yours: &str, now: &str) {
    let [InQuestion { save, question }] = in_question else {
        panic!("{in_question:?}");
    };
    assert_eq!((save.as_str(), question.kind), (held, QuestionKind::Clash));
    assert_eq!(question.path.as_deref(), Some("logs/2025-03-01--r1.json"));
    assert!(question.read_at.is_some());
    let [field] = &question.fields[..] else {
        panic!("{question:?}");
    };
    assert_eq!(field.field, ["notes"]);
    assert_eq!(
        (&field.asked, &field.now),
        (&Some(json!(yours)), &Some(json!(now)))
    );
}

/// The three orders of events of the issue, each answered with and without a
/// server: the answer stands, the older save is asked about, and both hold
/// over later sends, of another device's commits too.
#[test]
fn an_answer_stands_over_a_save_held_before_it_in_each_order_of_events() {
    let (mine, theirs) = (record("Mine", 1), record("Theirs", 1));
    for order in [
        "sent, then the open form",
        "the open form, then sent",
        "two corrections",
    ] {
        for token in [Some(MAY_WRITE), None] {
            let two = Two::new();
            two.save(None, &mine);
            let open = two.shown();
            if order == "two corrections" {
                two.save(None, &theirs);
            }
            two.theirs(&theirs);
            if order == "the open form, then sent" {
                two.save(Some(&open), &theirs);
            }
            let first = one(two.send());
            if order == "sent, then the open form" {
                two.save(Some(&open), &theirs);
            }
            let held = two.store().waiting().unwrap().saves[1].id.clone();

            let put = two.answer(token, &first, &mine);
            assert!(matches!(put.saved, Saved::Kept { .. }), "{order}: {put:?}");
            asked_about_the_notes(&put.in_question, &held, "Theirs", "Mine");
            assert_eq!(two.here(), Some(mine.clone()), "{order}");
            for _ in 0..2 {
                asked_about_the_notes(&two.send(), &held, "Theirs", "Mine");
                Server::move_on(&two.server.repo());
            }
            assert_eq!(two.on_the_server(), mine, "{order}");
        }
    }
}

/// The notes corrected afresh between the held save and the answer: to a
/// third value; and to the answer's own, so that the answer finds it there
/// and makes no commit.
#[test]
fn an_answer_stands_after_a_correction_made_since_the_held_save() {
    for between in ["Third", "Mine"] {
        for sent_between in [false, true] {
            let (two, first, held) = Two::theirs_held();
            let kept = two.save(None, &record(between, 1));
            assert!(matches!(kept, Saved::Kept { .. }), "{kept:?}");
            if sent_between && between == "Third" {
                // Sent, and then the held save is asked about over it, before
                // any answer: it was held all the same.
                assert_eq!(one(two.send()), first);
                assert_eq!(two.send().len(), 2);
            }
            let put = two.answer(Some(MAY_WRITE), &first, &record("Mine", 1));
            asked_about_the_notes(&put.in_question, &held, "Theirs", "Mine");
            asked_about_the_notes(&two.send(), &held, "Theirs", "Mine");
            assert_eq!(two.on_the_server(), record("Mine", 1));
        }
    }
}

/// An answer that also changes a field the held save had set loses neither.
#[test]
fn an_answer_that_changes_a_field_the_held_save_set_loses_nothing() {
    let (two, first, held) = Two::held(&record("Theirs", 3), &record("Mine", 3));
    let put = two.answer(Some(MAY_WRITE), &first, &record("Mine", 1));
    assert_eq!(one(put.in_question), held);
    assert_eq!(one(two.send()), held);
    assert_eq!(two.on_the_server(), record("Mine", 1));
}

/// A held save that changes only a field the answer did not is carried out,
/// with nothing asked.
#[test]
fn a_held_save_of_another_field_is_carried_out() {
    let (two, first, _) = Two::held(&record("Theirs", 3), &record("Mine", 3));
    two.save(None, &record("Theirs", 1));
    let put = two.answer(Some(MAY_WRITE), &first, &record("Mine", 1));
    assert!(put.in_question.is_empty(), "{put:?}");
    assert_eq!(two.on_the_server(), record("Mine", 3));
    assert_eq!(two.waiting(), 0);
}

/// A deletion held behind a correction in question, of a record deleted
/// elsewhere: the answer makes the record again, and it is deleted, with
/// nothing asked, as one held behind the save that made its record is
/// (git-data-store#29, `driver_tests`).
#[test]
fn a_held_deletion_is_carried_out() {
    let (two, first, _) = Two::held(&Value::Null, &Value::Null);
    let put = two.answer(Some(MAY_WRITE), &first, &record("Mine", 1));
    assert!(put.in_question.is_empty(), "{put:?}");
    assert_eq!((two.here(), two.waiting()), (None, 0));
}

/// Two saves held, the second read over the first: each is asked about, and
/// each can be dropped, saved again as it was, or changed, which ends it.
#[test]
fn each_held_save_asked_about_can_be_answered_and_that_ends_it() {
    let (mine, theirs) = (record("Mine", 1), record("Theirs", 1));
    for (again, dropped_first) in [
        (&theirs, true),
        (&theirs, false),
        (&record("Third", 1), true),
    ] {
        let two = Two::new();
        two.save(None, &mine);
        two.save(None, &theirs);
        two.save(None, &record("Theirs", 2));
        two.theirs(&record("Theirs", 2));
        let first = one(two.send());
        let put = two.answer(None, &first, &mine);
        let asked: Vec<_> = put.in_question.iter().map(|asked| &asked.save).collect();
        assert_eq!(asked.len(), 2, "{put:?}");
        assert_eq!(two.here(), Some(record("Mine", 1)));

        if dropped_first {
            two.store().drop_save(asked[0]).unwrap();
        } else {
            let put = two.answer(None, asked[0], &mine);
            assert_eq!((put.saved, put.in_question.len()), (Saved::Nothing, 1));
        }
        let put = two.answer(Some(MAY_WRITE), asked[1], again);
        assert!(matches!(put.saved, Saved::Kept { .. }), "{put:?}");
        assert!(put.in_question.is_empty(), "{put:?}");
        assert!(two.send().is_empty());
        assert_eq!((two.on_the_server(), two.waiting()), (again.clone(), 0));
    }
}

/// The answer's push refused, or met by another's; and the answer stopped
/// part-way: the held save is asked about once it is made.
#[test]
fn an_answer_stands_where_its_send_fails_or_it_is_stopped() {
    let mine = record("Mine", 1);
    for stop in [
        "",
        "moved on",
        "put: built",
        "keep: journal written",
        "keep: branch moved",
        "send: pushed",
    ] {
        let (two, first, held) = Two::theirs_held();
        if stop.is_empty() {
            two.server.answer_next_push("403 Forbidden");
        }
        if stop == "moved on" {
            let repo = two.server.repo();
            two.server.before_next_push(move || {
                Server::move_on(&repo);
                true
            });
        }
        if stop.contains(':') {
            stopped_at(stop, || two.answer(Some(MAY_WRITE), &first, &mine));
            if two.here() != Some(mine.clone()) {
                two.answer(Some(MAY_WRITE), &first, &mine);
            }
        } else {
            let put = two.answer(Some(MAY_WRITE), &first, &mine);
            assert!(put.not_sent.is_some(), "{stop}: {put:?}");
            asked_about_the_notes(&put.in_question, &held, "Theirs", "Mine");
        }
        asked_about_the_notes(&two.send(), &held, "Theirs", "Mine");
        assert_eq!(two.on_the_server(), mine, "{stop}");
    }
}

/// An answer put in question in its turn, and dropped, is no longer one to
/// stand: the held save is carried out again where it fits.
#[test]
fn an_answer_dropped_no_longer_stands() {
    let (two, first, held) = Two::theirs_held();
    two.answer(None, &first, &record("Mine", 1));
    two.theirs(&record("Other", 1));
    let asked = two.send();
    assert_eq!(asked.len(), 2, "{asked:?}");
    two.store().drop_save(&asked[0].save).unwrap();
    assert_eq!(one(two.send()), held);
    two.theirs(&record("Mine", 1));
    assert!(two.send().is_empty());
    assert_eq!(two.on_the_server(), record("Theirs", 1));
}

/// A record moved to another file: by the answer, which the held save would
/// move back; and by another device since the answer, which still stands.
#[test]
fn an_answer_stands_over_a_record_moved() {
    let dated = |date: &str, notes: &str| {
        let mut record = record(notes, 1);
        record["date"] = json!(date);
        record
    };
    let (mine, theirs) = (
        dated("2025-03-05", "As logged"),
        dated("2025-03-02", "As logged"),
    );
    let two = Two::new();
    two.save(None, &mine);
    two.save(None, &theirs);
    two.theirs(&theirs);
    let put = two.answer(Some(MAY_WRITE), &one(two.send()), &mine);
    assert_eq!(put.in_question[0].question.fields[0].field, ["date"]);
    assert_eq!(one(two.send()), one(put.in_question));
    assert_eq!(two.on_the_server(), mine);

    let (two, first, held) = Two::theirs_held();
    two.answer(Some(MAY_WRITE), &first, &record("Mine", 1));
    two.theirs(&dated("2025-03-09", "Mine"));
    assert_eq!(one(two.send()), held);
    assert_eq!(two.on_the_server(), dated("2025-03-09", "Mine"));
}

/// An application that asks nothing of a save whose base is not known.
struct Quiet;

impl Replay for Quiet {
    fn replay(&self, intent: &str, was: Option<&Files>, now: &Files) -> Replayed {
        match was {
            Some(_) => App.replay(intent, was, now),
            None => Replayed::Nothing,
        }
    }
}

/// Where the application has no question for the held save, the store asks
/// its own, naming the record's file and no fields.
#[test]
fn the_store_asks_where_the_application_does_not() {
    let (two, first, held) = Two::theirs_held();
    let (shown, mine) = (two.shown(), record("Mine", 1));
    let intent = |_: &str| mine.to_string();
    let put = two
        .store()
        .in_place_of(None, &first, Some(&shown), intent, &Quiet);
    let asked = put.unwrap().in_question.remove(0);
    let question = asked.question;
    assert_eq!((asked.save, question.kind), (held, QuestionKind::Clash));
    assert_eq!(question.path.as_deref(), Some("logs/2025-03-01--r1.json"));
    assert_eq!(question.read_at, Some(two.shown()));
    assert!(question.fields.is_empty());
}

/// Kept by 0.9.0, which noted neither that a save came to nothing nor what
/// answers were given: read, and a save it held is asked about.
#[test]
fn a_save_held_by_0_9_0_is_asked_about() {
    let (two, first, held) = Two::theirs_held();
    let file = two.here.path().join("waiting.json");
    let mut kept: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    for save in kept["saves"].as_array_mut().unwrap() {
        for added in ["came_to_nothing", "answers"] {
            save.as_object_mut().unwrap().remove(added).unwrap();
        }
    }
    std::fs::write(&file, kept.to_string()).unwrap();
    let put = two.answer(Some(MAY_WRITE), &first, &record("Mine", 1));
    asked_about_the_notes(&put.in_question, &held, "Theirs", "Mine");
}

/// What `undoes` compares: field by field in JSON, a record moved followed to
/// its new file, any other file whole; and where the answer's commit is not
/// here, any change.
#[test]
fn a_change_is_compared_by_field_and_by_record() {
    let server = Server::start();
    let (store, root) = crate::testing::fetched(&server.url());
    let work = server.repo();
    Server::change(
        &work,
        &[
            ("a.json", r#"{"id":1,"x":1,"y":{"p":1,"q":1}}"#),
            ("t.txt", "one\ntwo"),
        ],
    );
    let answer = Server::change(
        &work,
        &[
            ("a.json", r#"{"id":1,"x":1,"y":{"p":2,"q":1}}"#),
            ("t.txt", "one\n2"),
        ],
    );
    crate::testing::refresh(&store).unwrap();
    let copy = std::fs::read_dir(root.path())
        .unwrap()
        .map(|entry| entry.unwrap().path());
    let copy = copy
        .into_iter()
        .find(|path| path.join("HEAD").exists())
        .unwrap();
    let repo = Repository::open(&copy).unwrap();
    let tip = commit_id(&answer).unwrap();
    let found = |commit: &str, files: &[(&str, &str)], deletes: &[&str]| {
        let changeset = Changeset {
            deletes: deletes.iter().map(|path| path.to_string()).collect(),
            ..writes(files)
        };
        undoes(&repo, &[commit.to_string()], &changeset, tip).unwrap()
    };
    let a = Some("a.json".to_string());
    let other_field = r#"{"id":1,"x":2,"y":{"p":2,"q":3}}"#;
    let same_field = r#"{"id":1,"x":1,"y":{"p":3,"q":1}}"#;
    assert_eq!(found(&answer, &[("a.json", other_field)], &[]), None);
    assert_eq!(found(&answer, &[("a.json", same_field)], &[]), a);
    assert_eq!(found(&answer, &[("a.json", r#"{"id":1,"x":1}"#)], &[]), a);
    assert_eq!(
        found(&answer, &[("b.json", other_field)], &["a.json"]),
        None
    );
    assert_eq!(found(&answer, &[("b.json", same_field)], &["a.json"]), a);
    assert_eq!(
        found(&answer, &[("t.txt", "1\n2")], &[]),
        Some("t.txt".to_string())
    );
    assert_eq!(found(&answer, &[], &["a.json"]), None);
    assert_eq!(found(&"0".repeat(40), &[("a.json", other_field)], &[]), a);
}
