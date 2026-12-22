// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! An answer stands over the saves held when it was given (git-data-store#69):
//! two devices of one person, over a git server the test starts, with
//! made-up records. The store is opened anew for every call, as an app started
//! again would open it, so each test is of a restart between its steps too.

use serde_json::{json, Value};
use tempfile::{tempdir, TempDir};

use crate::repository::Repository;
use crate::testing::{feed_git, git, stopped_at, writes, Server, MAY_WRITE};
use crate::undoes::undoes;
use crate::waiting::Answer;
use crate::{
    commit_id, three_way, Base, Changeset, Compared, FieldClash, Files, GitStore, InQuestion, Put,
    Question, QuestionKind, Replay, Replayed, Saved, REPLAY_ROUNDS,
};

/// Keeps each record in a file named by its date and its id, in the directory
/// it is in. An intent is the record as its form was saved, whole, compared
/// three ways, or its deletion (`deletion`). With `ask`, which is not stored,
/// what fits has a caution, confirmed by saving again without it.
struct App;

fn read(files: &Files, id: &str) -> Option<(String, Value)> {
    let found = files.read(&format!("logs/**/*--{id}.json")).unwrap().pop();
    found.map(|file| (file.path, serde_json::from_str(&file.text).unwrap()))
}

fn asked_of(kind: QuestionKind, path: Option<String>, fields: Vec<FieldClash>) -> Replayed {
    Replayed::Ask(Question {
        kind,
        why: format!("{kind:?}"),
        path,
        fields,
        read_at: None,
        depends_on: None,
    })
}

impl Replay for App {
    fn replay(&self, intent: &str, was: Option<&Files>, now: &Files) -> Replayed {
        let mut asked: Value = serde_json::from_str(intent).unwrap();
        let id = asked["id"].as_str().unwrap().to_string();
        let caution = asked.as_object_mut().unwrap().remove("ask").is_some();
        let asked = asked.get("deleted").is_none().then_some(asked);
        let was = match was.map(|was| read(was, &id)) {
            None => Base::Unknown,
            Some(found) => found.map_or(Base::Absent, |(_, record)| Base::Present(record)),
        };
        let (path, now) = read(now, &id).unzip();
        let (compared, made) = three_way(&was, asked.as_ref(), now.as_ref());
        let record = match compared {
            Compared::AlreadyThere => return Replayed::Nothing,
            Compared::Unchanged => asked,
            Compared::Merged(record) => Some(record),
            Compared::Clash(fields) => return asked_of(QuestionKind::Clash, path, fields),
        };
        if caution {
            return asked_of(QuestionKind::Cautions, path, Vec::new());
        }
        let mut changeset = Changeset::default();
        if let Some(record) = &record {
            let date = record["date"].as_str().unwrap();
            let directory = path.as_deref().and_then(|path| path.rsplit_once('/'));
            let directory = directory.map_or("logs", |(directory, _)| directory);
            let to = format!("{directory}/{date}--{id}.json");
            changeset = writes(&[(&to, &record.to_string())]);
        }
        let kept = |path: &String| changeset.writes.iter().any(|file| &file.path == path);
        changeset.deletes = path.into_iter().filter(|path| !kept(path)).collect();
        Replayed::Keep {
            changeset,
            message: format!("Save {id}"),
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
    record_of("r1", notes, landings)
}

fn record_of(id: &str, notes: &str, landings: u64) -> Value {
    json!({ "id": id, "date": "2025-03-01", "notes": notes, "landings": landings })
}

fn deletion(id: &str) -> Value {
    json!({ "id": id, "deleted": true })
}

/// The same, with a caution to be confirmed.
fn cautioned(mut asked: Value) -> Value {
    asked["ask"] = json!(true);
    asked
}

impl Two {
    fn new() -> Two {
        let server = Server::start();
        let [r1, r2] = ["r1", "r2"].map(|id| record_of(id, "As logged", 1).to_string());
        let files = [
            ("logs/2025-03-01--r1.json", r1.as_str()),
            ("logs/2025-03-01--r2.json", r2.as_str()),
        ];
        Server::change(&server.repo(), &files);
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
        read(&self.store().files(), "r1").map(|(_, record)| record)
    }

    /// `r1` as the server has it.
    fn on_the_server(&self) -> Value {
        let repo = self.server.repo();
        let paths = git(&repo, &["ls-tree", "-r", "--name-only", "main"]);
        let path = paths.lines().find(|path| path.ends_with("--r1.json"));
        let text = git(&repo, &["show", &format!("main:{}", path.unwrap())]);
        serde_json::from_str(&text).unwrap()
    }

    /// Change the saves in `waiting.json`.
    fn edit(&self, edit: impl FnOnce(&mut Vec<Value>)) {
        let file = self.here.path().join("waiting.json");
        let mut kept: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        edit(kept["saves"].as_array_mut().unwrap());
        std::fs::write(&file, kept.to_string()).unwrap();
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

/// A deletion held behind the save that made its record is carried out once
/// that one is kept, with nothing asked (git-data-store#29): what the person
/// deleted was their own, new. One of a record that was there before is asked
/// about, where the answer to a correction makes the record again.
#[test]
fn a_held_deletion_is_carried_out_only_of_a_record_the_save_answered_made() {
    let two = Two::new();
    two.save(None, &record_of("r3", "Mine", 1));
    two.save(None, &deletion("r3"));
    Server::move_on(&two.server.repo());
    // The log's caution, asked by a rule it has only now.
    let asked = two
        .store()
        .replay_apart(MAY_WRITE, REPLAY_ROUNDS, &Cautious);
    let first = one(asked.unwrap().in_question);
    let put = two.answer(Some(MAY_WRITE), &first, &record_of("r3", "Changed", 1));
    // Changed since it was read, so the application's own question; as it
    // was, below, it is carried out.
    assert_eq!(put.in_question.len(), 1, "{put:?}");

    let two = Two::new();
    two.save(None, &record_of("r3", "Mine", 1));
    two.save(None, &deletion("r3"));
    Server::move_on(&two.server.repo());
    let asked = two
        .store()
        .replay_apart(MAY_WRITE, REPLAY_ROUNDS, &Cautious);
    let first = one(asked.unwrap().in_question);
    let put = two.answer(Some(MAY_WRITE), &first, &record_of("r3", "Mine", 1));
    assert!(put.in_question.is_empty(), "{put:?}");
    assert!(read(&two.store().files(), "r3").is_none());
    assert_eq!(two.waiting(), 0);

    let (two, first, held) = Two::held(&deletion("r1"), &deletion("r1"));
    let put = two.answer(Some(MAY_WRITE), &first, &record("Mine", 1));
    assert_eq!(one(put.in_question), held);
    assert_eq!(one(two.send()), held);
    assert_eq!(two.on_the_server(), record("Mine", 1));
}

/// The same application, with a caution for every new record.
struct Cautious;

impl Replay for Cautious {
    fn replay(&self, intent: &str, was: Option<&Files>, now: &Files) -> Replayed {
        match App.replay(intent, was, now) {
            Replayed::Keep { changeset, .. } if changeset.deletes.is_empty() => {
                asked_of(QuestionKind::Cautions, None, Vec::new())
            }
            replayed => replayed,
        }
    }
}

/// Two corrections waiting on one clash, neither ever held: the second is
/// asked about too, where it would change what the answer to the first wrote,
/// and is carried out where it wouldn't. The second answered in its turn, and
/// then the first answer in question again and answered last: each ends.
#[test]
fn an_answer_stands_over_a_later_correction_waiting_on_the_same_clash() {
    let two = Two::new();
    two.save(None, &record("Mine", 1));
    two.save(None, &record("Second", 1));
    two.theirs(&record("Theirs", 1));
    let asked = two.send();
    assert_eq!(asked.len(), 2);
    let second = &asked[1].save;
    let put = two.answer(None, &asked[0].save, &record("Mine", 1));
    asked_about_the_notes(&put.in_question, second, "Second", "Mine");
    let put = two.answer(None, second, &record("Second", 1));
    assert!(put.in_question.is_empty(), "{put:?}");
    assert_eq!(two.here(), Some(record("Second", 1)));
    // Both answers wait, and are built again: the later stands, unasked.
    Server::move_on(&two.server.repo());
    assert!(two.send().is_empty());
    assert_eq!(two.on_the_server(), record("Second", 1));
    assert_eq!(two.waiting(), 0);

    let two = Two::new();
    two.save(None, &record("Mine", 1));
    two.save(None, &record("Mine", 5));
    two.theirs(&record("Theirs", 1));
    // Waiting on a caution the rules then no longer have.
    let asked = two
        .store()
        .replay_apart(MAY_WRITE, REPLAY_ROUNDS, &Cautious);
    let asked = asked.unwrap().in_question;
    assert_eq!(asked.len(), 2, "{asked:?}");
    let put = two.answer(Some(MAY_WRITE), &asked[0].save, &record("Mine", 1));
    assert!(put.in_question.is_empty(), "{put:?}");
    assert_eq!(two.on_the_server(), record("Mine", 5));
}

/// Answers given in turn to clashes over one field, one of them put in
/// question again and answered again: a save waiting on them all is held to
/// the last alone, so that asking for what that one wrote is asked nothing.
#[test]
fn a_later_answer_stands_over_an_earlier() {
    let two = Two::new();
    for notes in ["Mine", "Second", "Third"] {
        two.save(None, &record(notes, 1));
    }
    two.theirs(&record("Theirs", 1));
    let asked = two.send();
    let [first, second, third] = [0, 1, 2].map(|at: usize| asked[at].save.clone());
    let put = two.answer(None, &first, &record("Mine", 1));
    assert_eq!(put.in_question.len(), 2, "{put:?}");
    let put = two.answer(None, &second, &record("Third", 1));
    // What the third asks is there, and it is let go.
    assert!(put.in_question.is_empty(), "{put:?}");
    two.theirs(&record("Mine", 1));
    let asked = two.send();
    for _ in 0..4 {
        let Some(asked) = two.send().into_iter().next() else {
            break;
        };
        two.answer(Some(MAY_WRITE), &asked.save, &record("Third", 1));
    }
    assert!(two.send().is_empty(), "asked for ever: {asked:?} {third}");
    assert_eq!(two.on_the_server(), record("Third", 1));
}

/// A save that was a commit here when the answer was given, so that the
/// person saw it and answered over it: kept, it comes before the answer, and
/// nothing is asked. Put out of that order, as it came to nothing over what
/// another device sent, and was held while the answer was sent, it would come
/// after it, and is asked about. The answer is a commit of its own, or finds
/// what it asks there already by a save of the person's.
#[test]
fn a_save_the_answer_was_given_over_is_asked_about_only_once_it_would_come_after_it() {
    for by_a_save in [false, true] {
        for out_of_order in [false, true] {
            let two = Two::new();
            two.save(None, &record("Mine", 1));
            two.theirs(&record("Theirs", 1));
            let first = one(two.send());
            two.save(None, &record_of("r2", "As logged", 2));
            two.save(None, &record("Held", 1));
            let held = two.store().waiting().unwrap().saves[2].id.clone();
            if by_a_save {
                two.save(None, &record("Theirs", 1));
            }
            let put = two.answer(None, &first, &record("Theirs", 1));
            assert_eq!(put.saved == Saved::Nothing, by_a_save, "{put:?}");
            assert_eq!(two.here(), Some(record("Theirs", 1)));
            if out_of_order {
                two.theirs(&record_of("r2", "As logged", 9));
                two.theirs(&record("Held", 1));
                assert_eq!(two.send().len(), 1);
                assert_eq!(two.on_the_server(), record("Theirs", 1));
                let asked = two.send();
                assert_eq!(asked.len(), 2, "{asked:?}");
                asked_about_the_notes(&asked[1..], &held, "Held", "Theirs");
            } else {
                for _ in 0..2 {
                    Server::move_on(&two.server.repo());
                    assert!(two.send().is_empty());
                }
                assert_eq!(two.waiting(), 0);
            }
            assert_eq!(two.on_the_server(), record("Theirs", 1));
        }
    }
}

/// A save made after the answer is the person's later word, and is not asked
/// about for it, sent at once or built again.
#[test]
fn a_save_made_after_the_answer_is_not_asked_about() {
    for moved_on in [false, true] {
        let (two, first, held) = Two::theirs_held();
        two.answer(None, &first, &record("Mine", 1));
        two.save(None, &record("Later", 1));
        if moved_on {
            Server::move_on(&two.server.repo());
        }
        for _ in 0..2 {
            assert_eq!(one(two.send()), held);
        }
        assert_eq!(two.on_the_server(), record("Later", 1));
    }
}

/// What a save is asked about for another reason doesn't say that it would
/// change the answer: the one made in its place is asked about for that, once,
/// a send meanwhile or none, and is then kept. Where the question was of the
/// same field, or the save in its place leaves the answer as it is, nothing
/// more is asked.
#[test]
fn a_save_asked_about_for_another_reason_is_asked_about_the_answer_once() {
    let (third, mine) = (record("Third", 1), record("Mine", 1));
    for sent_between in [false, true] {
        let two = Two::new();
        two.save(None, &mine);
        // Its caution is one the rules have only since it was saved.
        two.save(None, &record("Third", 1));
        caution_the_last(&two);
        two.theirs(&record("Theirs", 1));
        let asked = two.send();
        let second = asked[1].save.clone();
        let put = two.answer(Some(MAY_WRITE), &asked[0].save, &mine);
        assert_eq!(one_kind(&put.in_question), QuestionKind::Cautions);

        let put = two.answer(Some(MAY_WRITE), &second, &third);
        let Saved::Asked(question) = put.saved else {
            panic!("{put:?}");
        };
        let asked = InQuestion {
            save: second.clone(),
            question,
        };
        asked_about_the_notes(&[asked], &second, "Third", "Mine");
        assert_eq!(two.on_the_server(), mine);
        if sent_between {
            assert_eq!(one_kind(&two.send()), QuestionKind::Cautions);
        }
        let put = two.answer(Some(MAY_WRITE), &second, &third);
        assert!(matches!(put.saved, Saved::Kept { .. }), "{put:?}");
        assert!(two.send().is_empty());
        assert_eq!(two.on_the_server(), third);
    }

    // Another device's landings clash; or its notes, which are what the
    // person is asked about, beside the answer's.
    for (theirs, answered, asks) in [
        (record("Mine", 9), record("Third", 7), true),
        (record("Mine", 9), record("Mine", 7), false),
        (record("Other", 1), record("Third", 5), false),
    ] {
        let two = Two::new();
        two.save(None, &mine);
        two.save(None, &record("Third", 5));
        two.theirs(&record("Theirs", 1));
        let asked = two.send();
        two.answer(Some(MAY_WRITE), &asked[0].save, &mine);
        two.theirs(&theirs);
        assert_eq!(one_kind(&two.send()), QuestionKind::Clash);
        let put = two.answer(Some(MAY_WRITE), &asked[1].save, &answered);
        assert_eq!(matches!(put.saved, Saved::Asked(_)), asks, "{put:?}");
        if asks {
            let put = two.answer(Some(MAY_WRITE), &asked[1].save, &answered);
            assert!(matches!(put.saved, Saved::Kept { .. }), "{put:?}");
        }
        assert_eq!(two.on_the_server(), answered);
        assert_eq!(two.waiting(), 0);
    }
}

fn one_kind(in_question: &[InQuestion]) -> QuestionKind {
    let [asked] = in_question else {
        panic!("{in_question:?}");
    };
    asked.question.kind
}

/// Have the last save waiting ask a caution when it is replayed.
fn caution_the_last(two: &Two) {
    two.edit(|saves| {
        let save = saves.last_mut().unwrap();
        let intent = serde_json::from_str(save["intent"].as_str().unwrap()).unwrap();
        save["intent"] = json!(cautioned(intent).to_string());
    });
}

/// Move a directory on the server's branch, as another device would.
fn move_all(repo: &std::path::Path, from: &str, to: &str) {
    let commit = format!(
        "commit refs/heads/main\ncommitter E <e@example.invalid> 1765800000 +0000\n\
         data 5\nMoved\nfrom refs/heads/main^0\nR {from} {to}\n"
    );
    feed_git(repo, &["fast-import", "--quiet"], commit.as_bytes());
}

/// Every record moved to another directory by another device since the
/// answer: a save of another record, waiting, is told from the answer's by
/// its id, and is carried out.
#[test]
fn a_save_of_another_record_is_carried_out_though_every_file_moved() {
    let two = Two::new();
    two.save(None, &record("Mine", 1));
    two.save(None, &record_of("r2", "Other", 1));
    two.theirs(&record("Theirs", 1));
    two.theirs(&record_of("r2", "Other", 1));
    let first = one(two.send());
    two.answer(None, &first, &record("Mine", 1));
    assert_eq!(two.waiting(), 2, "r2's is there already, and is held");
    two.theirs(&record_of("r2", "As logged", 1));
    move_all(&two.server.repo(), "logs", "logs/moved");
    assert!(two.send().is_empty());
    let (path, r2) = read(&two.store().files(), "r2").unwrap();
    assert_eq!(path, "logs/moved/2025-03-01--r2.json");
    assert_eq!(r2, record_of("r2", "Other", 1));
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

/// A file of 0.9.0's, which notes nothing of answers: read, and a save it
/// held, or had since put in question, is asked about once an answer is given.
#[test]
fn a_save_kept_by_0_9_0_is_asked_about() {
    for in_question in [false, true] {
        let (two, first, held) = Two::theirs_held();
        if in_question {
            two.save(None, &record("Third", 1));
            assert_eq!(one(two.send()), first);
            assert_eq!(two.send().len(), 2);
        }
        two.edit(|saves| {
            for save in saves {
                let save = save.as_object_mut().unwrap();
                save.retain(|field, _| !["came_to_nothing", "answers", "told"].contains(&&**field));
            }
        });
        let put = two.answer(Some(MAY_WRITE), &first, &record("Mine", 1));
        asked_about_the_notes(&put.in_question, &held, "Theirs", "Mine");
    }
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
            ("in/n.json", r#"{"x":1,"y":1}"#),
            ("n.json", r#"{"x":1,"y":1}"#),
            ("t.txt", "one\ntwo"),
        ],
    );
    let answer = Server::change(
        &work,
        &[
            ("a.json", r#"{"id":1,"x":1,"y":{"p":2,"q":1}}"#),
            ("n.json", r#"{"x":1,"y":2}"#),
            ("in/n.json", r#"{"x":1,"y":2}"#),
            ("t.txt", "one\n2"),
        ],
    );
    move_all(&work, "in", "out");
    let moved = git(&work, &["rev-parse", "main"]);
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
    let found_at = |tip, commit: &str, files: &[(&str, &str)], deletes: &[&str]| {
        let changeset = Changeset {
            deletes: deletes.iter().map(|path| path.to_string()).collect(),
            ..writes(files)
        };
        let answer = Answer {
            wrote: vec![commit.to_string()],
            at: commit.to_string(),
            after: Vec::new(),
        };
        let undone = undoes(&repo, &[&answer], &changeset, tip).unwrap();
        undone.first().map(|undone| undone.paths[0].clone())
    };
    let found = |commit: &str, files: &[_], deletes: &[_]| found_at(tip, commit, files, deletes);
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
    assert_eq!(found(&answer, &[], &["a.json"]), a);
    // Its record deleted as another like it is made (a renewal), beside its
    // own moved or not; and where no id tells whether it was moved, deleted.
    let like = ("b.json", r#"{"id":2,"x":1,"y":{"p":2,"q":1}}"#);
    assert_eq!(found(&answer, &[like], &["a.json"]), a);
    assert_eq!(
        found(&answer, &[like, ("c.json", same_field)], &["a.json"]),
        a
    );
    assert_eq!(
        found(&answer, &[like, ("c.json", other_field)], &["a.json"]),
        None
    );
    let no_id = ("m.json", r#"{"x":2,"y":2}"#);
    assert_eq!(
        found(&answer, &[no_id], &["n.json"]),
        Some("n.json".to_string())
    );
    assert_eq!(found(&"0".repeat(40), &[("a.json", other_field)], &[]), a);

    // Moved by another's commit since, with no id to tell which it was: it
    // may be the answer's, and is taken for it.
    let moved = commit_id(&moved).unwrap();
    let with_none = ("out/n.json", r#"{"x":1,"y":3}"#);
    assert_eq!(
        found_at(moved, &answer, &[with_none], &[]),
        Some("out/n.json".to_string())
    );
}
