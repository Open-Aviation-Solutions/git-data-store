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
use crate::undoes::{keeps, undoes};
use crate::waiting::Answer;
use crate::{
    commit_id, three_way, Base, Changeset, Compared, FieldClash, Files, GitStore, InQuestion, Put,
    Question, QuestionKind, Replay, Replayed, Saved, REPLAY_ROUNDS,
};

/// Keeps each record in a file named by its date and its id, in the directory
/// it is in. An intent is the record as its form was saved, whole, compared
/// three ways, or its deletion (`deletion`). With `ask`, which is not stored,
/// what fits has a caution, confirmed by saving again without it. A record
/// `beside` it is made too, where it is not there, as a log may add an
/// aircraft.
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
        let beside = asked.as_object_mut().unwrap().remove("beside");
        let beside = beside.filter(|beside| read(now, beside["id"].as_str().unwrap()).is_none());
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
        if let Some(beside) = beside {
            let to = format!("logs/2025-03-01--{}.json", beside["id"].as_str().unwrap());
            let made = writes(&[(&to, &beside.to_string())]);
            changeset.writes.extend(made.writes);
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
/// with nothing asked: but where the person has changed that field since with
/// a save of its own, that one stands, and it is asked about
/// (git-data-store#89).
#[test]
fn a_held_save_of_another_field_is_carried_out() {
    for by_the_person in [false, true] {
        let (two, first, held) = Two::held(&record("Theirs", 3), &record("Mine", 3));
        match by_the_person {
            true => assert!(matches!(
                two.save(None, &record("Theirs", 1)),
                Saved::Kept { .. }
            )),
            false => {
                two.theirs(&record("Theirs", 1));
                crate::testing::refresh(&two.store()).unwrap();
            }
        }
        let put = two.answer(Some(MAY_WRITE), &first, &record("Mine", 1));
        if by_the_person {
            assert_eq!([one(put.in_question), one(two.send())], [&*held; 2]);
            assert_eq!(two.on_the_server(), record("Mine", 1));
        } else {
            assert!(put.in_question.is_empty(), "{put:?}");
            assert_eq!(two.on_the_server(), record("Mine", 3));
            assert_eq!(two.waiting(), 0);
        }
    }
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

/// The saves made here offline, in order, each read over those before it, and
/// all put in question: the first by a rule its application has only now, the
/// rest as the record it made is not there. Answers their names.
fn in_question(two: &Two, saves: &[Value]) -> Vec<String> {
    for save in saves {
        two.save(None, save);
    }
    cautioned_again(two)
}

/// Everything waiting put in question by the rule.
fn cautioned_again(two: &Two) -> Vec<String> {
    questioned(two, &Cautious)
}

fn questioned(two: &Two, app: &impl Replay) -> Vec<String> {
    Server::move_on(&two.server.repo());
    let asked = two.store().replay_apart(MAY_WRITE, REPLAY_ROUNDS, app);
    let asked = asked.unwrap().in_question.into_iter();
    asked.map(|asked| asked.save).collect()
}

/// That nothing is asked, now or once built again on another device's
/// changes, and that the server then has the record so, with nothing waiting.
fn carried_out(two: &Two, put: &Put, record: &Value) {
    assert!(put.in_question.is_empty(), "{put:?}");
    let here = |two: &Two| read(&two.store().files(), "r3").map(|(_, record)| record);
    assert_eq!(here(two).as_ref(), Some(record));
    for _ in 0..2 {
        Server::move_on(&two.server.repo());
        assert!(two.send().is_empty());
    }
    assert_eq!((here(two).as_ref(), two.waiting()), (Some(record), 0));
}

/// Corrections of a record that the save answered had made, waiting behind it
/// (git-data-store#77): each is carried out in the fields that the answer left
/// as that save had them, and asked about where it changed one of them.
#[test]
fn a_correction_of_a_record_the_save_answered_made_is_carried_out() {
    let r3 = |notes, landings| record_of("r3", notes, landings);
    let moved = |mut record: Value| {
        record["date"] = json!("2025-03-05");
        record
    };
    let logged = r3("Mine", 1);
    let both = moved(r3("Mine", 4));
    for (corrections, answer, kept) in [
        (vec![r3("Second", 1)], &logged, r3("Second", 1)),
        (vec![r3("Second", 1)], &r3("Mine", 4), r3("Second", 4)),
        (vec![moved(logged.clone())], &logged, moved(logged.clone())),
        (vec![moved(logged.clone())], &r3("Mine", 4), both),
        (
            vec![r3("Second", 1), r3("Third", 1), r3("Third", 2)],
            &logged,
            r3("Third", 2),
        ),
    ] {
        let two = Two::new();
        let asked = in_question(
            &two,
            &[std::slice::from_ref(&logged), &corrections[..]].concat(),
        );
        assert_eq!(asked.len(), corrections.len() + 1);
        let put = two.answer(None, &asked[0], answer);
        carried_out(&two, &put, &kept);
    }

    // The answer changed what the correction does: to another value than it
    // was read at, which the application asks about, and to the same, by a
    // correction before it, which only the store can tell.
    for corrections in [vec![r3("Third", 1)], vec![r3("Changed", 1), r3("Third", 1)]] {
        let two = Two::new();
        let asked = in_question(
            &two,
            &[std::slice::from_ref(&logged), &corrections[..]].concat(),
        );
        let put = two.answer(None, &asked[0], &r3("Changed", 1));
        for in_question in [put.in_question, two.send(), two.send()] {
            let [InQuestion { save, question }] = &in_question[..] else {
                panic!("{in_question:?}");
            };
            assert_eq!(Some(save), asked.last());
            let [field] = &question.fields[..] else {
                panic!("{question:?}");
            };
            let values = (&field.asked, &field.now);
            assert_eq!(field.field, ["notes"]);
            assert_eq!(values, (&Some(json!("Third")), &Some(json!("Changed"))));
        }
        assert_eq!(two.waiting(), 1);
    }
}

/// A save answered twice in turn: each answer given while the correction
/// waited is to have left the field as it was, and none given before it.
#[test]
fn a_correction_is_carried_out_past_answers_in_turn_that_left_its_field() {
    let r3 = |notes, landings| record_of("r3", notes, landings);
    // The correction made before the first answer, or after it.
    for (first, second, before, after, kept) in [
        (r3("Mine", 1), r3("Mine", 4), Some("Third"), None, Some(4)),
        (r3("Mine", 4), r3("Mine", 1), None, Some("Third"), Some(1)),
        (r3("New", 1), r3("New", 1), None, Some("Third"), Some(1)),
        (r3("New", 1), r3("Mine", 1), Some("Third"), None, None),
        (r3("New", 1), r3("Mine", 1), None, Some("Third"), None),
    ] {
        let two = Two::new();
        two.save(None, &r3("Mine", 1));
        let landings = |answer: &Value| answer["landings"].as_u64().unwrap();
        if let Some(notes) = before {
            two.save(None, &r3(notes, 1));
        }
        let asked = cautioned_again(&two);
        two.answer(None, &asked[0], &first);
        if let Some(notes) = after {
            two.save(None, &r3(notes, landings(&first)));
        }
        let asked = cautioned_again(&two);
        let put = two.answer(None, &asked[0], &second);
        match kept {
            Some(landings) => carried_out(&two, &put, &r3("Third", landings)),
            None => {
                let correction = one(put.in_question);
                assert_eq!(Some(&correction), asked.last());
                assert_eq!(one(two.send()), correction);
            }
        }
    }
}

/// Two corrections of one field of a record made here, the first asked about by
/// a caution of its own and answered: the second would change what that answer
/// wrote, which did not make the record, so it is asked about. The log answered
/// again as it was has the first correction carried out, and settles nothing of
/// the field, so the second is still asked about, for the first's answer.
#[test]
fn an_answer_that_left_a_field_leaves_an_earlier_one_standing() {
    let two = Two::new();
    let r3 = |notes| record_of("r3", notes, 1);
    two.save(None, &r3("Mine"));
    two.save(None, &r3("Second"));
    caution_the_last(&two);
    two.save(None, &r3("Third"));
    let asked = cautioned_again(&two);
    let put = two.answer(None, &asked[0], &r3("Mine"));
    assert_eq!(put.in_question.len(), 2, "{put:?}");
    let put = two.answer(None, &asked[1], &r3("Second"));
    assert_eq!(one(put.in_question), asked[2]);

    let again = cautioned_again(&two);
    assert_eq!((again.len(), &again[2]), (3, &asked[2]));
    let put = two.answer(None, &again[0], &r3("Mine"));
    assert_eq!(one(put.in_question), asked[2]);
    assert_eq!(one(two.send()), asked[2]);
    let (_, record) = read(&two.store().files(), "r3").unwrap();
    assert_eq!(record, r3("Second"));
}

/// A correction made before the record was: of the one that was there, deleted
/// on another device and then made here again as it was. It was not made over
/// the save answered, so it is asked about.
#[test]
fn a_correction_not_read_over_the_save_that_made_the_record_is_asked_about() {
    let two = Two::new();
    let asked = record("Second", 1);
    two.save(None, &asked);
    two.theirs(&deletion("r1"));
    let correction = one(two.send());
    two.save(None, &record("As logged", 1));
    let waiting = cautioned_again(&two);
    assert_eq!((waiting.len(), &waiting[0]), (2, &correction));
    let put = two.answer(None, &waiting[1], &record("As logged", 1));
    asked_about_the_notes(&put.in_question, &correction, "Second", "As logged");
    asked_about_the_notes(&two.send(), &correction, "Second", "As logged");
    assert_eq!(two.on_the_server(), record("As logged", 1));
}

/// A record that the save answered made beside its own: a correction of it is
/// carried out.
#[test]
fn a_correction_of_a_record_made_beside_the_answered_one_is_carried_out() {
    let two = Two::new();
    let mut logged = record_of("r4", "Mine", 1);
    logged["beside"] = record_of("r3", "As added", 1);
    let corrected = record_of("r3", "Corrected", 1);
    let asked = in_question(&two, &[logged.clone(), corrected.clone()]);
    assert_eq!(asked.len(), 2);
    let put = two.answer(None, &asked[0], &logged);
    carried_out(&two, &put, &corrected);
}

/// The same as `Cautious`, of a record another device may make too, as one
/// known by a code is: one made here is not taken for the one that is there.
struct Shared;

impl Replay for Shared {
    fn replay(&self, intent: &str, was: Option<&Files>, now: &Files) -> Replayed {
        let asked: Value = serde_json::from_str(intent).unwrap();
        let there = |files: &Files| read(files, asked["id"].as_str().unwrap()).is_some();
        Cautious.replay(intent, was.filter(|was| there(was) || !there(now)), now)
    }
}

/// A record that was there already, made on another device, when an answer was
/// given: the answer is over that one, so a correction of it waiting is asked
/// about, whichever of the answers in turn it was, and though it is in another
/// file, or the answer finds what it asks there and makes no commit, or does not
/// write that record. One that no answer was given over makes no difference.
#[test]
fn a_correction_of_a_record_another_device_made_too_is_asked_about() {
    let r3 = |notes, landings| record_of("r3", notes, landings);
    let (mine, theirs) = (r3("Mine", 1), r3("Theirs", 1));
    let mut dated = theirs.clone();
    dated["date"] = json!("2025-03-05");
    let logged = |beside: &Value| {
        let mut logged = record_of("r4", "Mine", 1);
        logged["beside"] = beside.clone();
        logged
    };
    // What is made here, the other device's, the correction, the answer, and
    // the record then.
    for (made, theirs, correction, answer, left) in [
        (&mine, &theirs, r3("Second", 1), &mine, &mine),
        (&mine, &theirs, r3("Mine", 2), &theirs, &theirs),
        (&mine, &dated, r3("Second", 1), &mine, &mine),
        (&logged(&mine), &mine, r3("Mine", 2), &logged(&mine), &mine),
    ] {
        let two = Two::new();
        two.save(None, made);
        two.save(None, &correction);
        two.theirs(theirs);
        let first = questioned(&two, &Shared).remove(0);
        let put = two.answer(None, &first, answer);
        let asked = one(put.in_question);
        assert_eq!([one(two.send()), one(two.send())], [asked.clone(), asked]);
        let (_, there) = read(&two.store().files(), "r3").unwrap();
        assert_eq!(&there, left);
    }

    // Answered twice, with what the other device did before each: it made the
    // record before one of the answers, or made it and deleted it between.
    let second = r3("Second", 1);
    let gone = deletion("r3");
    for (before_first, before_second, asks) in [
        (vec![], vec![&theirs], true),
        (vec![&theirs], vec![&gone], true),
        (vec![], vec![&theirs, &gone], false),
    ] {
        let two = Two::new();
        two.save(None, &mine);
        two.save(None, &second);
        let mut asked = Vec::new();
        for saves in [before_first, before_second] {
            saves.into_iter().for_each(|save| two.theirs(save));
            let first = questioned(&two, &Shared).remove(0);
            asked = two.answer(None, &first, &mine).in_question;
        }
        assert_eq!([asked.len(), two.send().len()], [usize::from(asks); 2]);
        let (_, there) = read(&two.store().files(), "r3").unwrap();
        assert_eq!(&there, if asks { &mine } else { &second });
    }
}

/// A commit gone from the copy.
fn lose(two: &Two, commit: &str) {
    let copy = two.here.path().join("copy");
    let packs = copy.join("objects/pack");
    let aside = tempdir().unwrap();
    for pack in std::fs::read_dir(&packs).unwrap().flatten() {
        std::fs::rename(pack.path(), aside.path().join(pack.file_name())).unwrap();
    }
    for pack in std::fs::read_dir(aside.path()).unwrap().flatten() {
        if pack.path().extension().is_some_and(|kind| kind == "pack") {
            let pack = std::fs::read(pack.path()).unwrap();
            feed_git(&copy, &["unpack-objects", "-q"], &pack);
        }
    }
    let (directory, file) = commit.split_at(2);
    std::fs::remove_file(copy.join("objects").join(directory).join(file)).unwrap();
}

/// The first commit of the copy's history gone from it.
fn lose_the_oldest(two: &Two) {
    let copy = two.here.path().join("copy");
    lose(two, &git(&copy, &["rev-list", "--max-parents=0", "HEAD"]));
}

/// A commit far back in the copy's history that is not there: an answer is
/// taken all the same, and a correction read over the save is carried out, and
/// one that was not is asked about.
#[test]
fn an_answer_is_taken_where_an_old_commit_is_missing() {
    let two = Two::new();
    let logged = record_of("r3", "Mine", 1);
    let corrected = record_of("r3", "Second", 1);
    let asked = in_question(&two, &[logged.clone(), corrected.clone()]);
    lose_the_oldest(&two);
    let put = two.answer(None, &asked[0], &logged);
    assert!(put.in_question.is_empty(), "{put:?}");
    let there = read(&two.store().files(), "r3");
    assert_eq!(there.unwrap().1, corrected);

    let two = Two::new();
    two.save(None, &record("Second", 1));
    two.theirs(&deletion("r1"));
    let correction = one(two.send());
    two.save(None, &record("As logged", 1));
    let waiting = cautioned_again(&two);
    lose_the_oldest(&two);
    let put = two.answer(None, &waiting[1], &record("As logged", 1));
    asked_about_the_notes(&put.in_question, &correction, "Second", "As logged");
}

/// Answered twice, and the first answer's commit is not in the copy any more:
/// what it changed, or was given over, can't be told, so the correction is
/// asked about, as it is where that commit is there.
#[test]
fn a_correction_is_asked_about_where_an_earlier_answer_cant_be_read() {
    let r3 = |notes| record_of("r3", notes, 1);
    let mine = r3("Mine");
    // The first answer changed the notes, and the second changed them back; or
    // it was given over another device's record, since deleted there.
    for (first, theirs) in [(r3("New"), false), (mine.clone(), true)] {
        let two = Two::new();
        two.save(None, &mine);
        two.save(None, &r3("Second"));
        if theirs {
            two.theirs(&r3("Theirs"));
        }
        let asked = questioned(&two, &Shared).remove(0);
        two.answer(None, &asked, &first);
        if theirs {
            two.theirs(&deletion("r3"));
        }
        let asked = questioned(&two, &Shared);
        two.edit(|saves| lose(&two, saves[0]["commits"][0].as_str().unwrap()));
        let put = two.answer(None, &asked[0], &mine);
        assert_eq!(one(put.in_question), asked[1]);
        assert_eq!(one(two.send()), asked[1]);
        assert_eq!(read(&two.store().files(), "r3").unwrap().1, mine);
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

/// A save waiting that would change the answer, saved again in its place, is
/// kept at once over it: the person was asked about that save, by the store
/// for the answer's sake, which its question says, or by the application for a
/// reason of its own (a caution), which doesn't (known, and left).
#[test]
fn a_save_confirmed_in_place_of_one_waiting_is_kept_over_the_answer_at_once() {
    let (third, mine) = (record("Third", 1), record("Mine", 1));
    for caution in [false, true] {
        let two = Two::new();
        two.save(None, &mine);
        two.save(None, &third);
        if caution {
            caution_the_last(&two);
        }
        two.theirs(&record("Theirs", 1));
        let first = two.send().remove(0).save;
        let put = two.answer(Some(MAY_WRITE), &first, &mine);
        let second = one(put.in_question.clone());
        if caution {
            let question = &put.in_question[0].question;
            assert_eq!(question.kind, QuestionKind::Cautions);
        } else {
            asked_about_the_notes(&put.in_question, &second, "Third", "Mine");
        }

        let put = two.answer(Some(MAY_WRITE), &second, &third);
        assert!(matches!(put.saved, Saved::Kept { .. }), "{put:?}");
        assert!(two.send().is_empty());
        assert_eq!((two.on_the_server(), two.waiting()), (third.clone(), 0));
    }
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

/// The same application, but for what it answers where the base is not known.
struct Baseless(Replayed);

impl Replay for Baseless {
    fn replay(&self, intent: &str, was: Option<&Files>, now: &Files) -> Replayed {
        match was {
            Some(_) => App.replay(intent, was, now),
            None => self.0.clone(),
        }
    }
}

/// Where the application has no question for the held save, or one about
/// another record, the store asks its own, naming the record's file and no
/// fields.
#[test]
fn the_store_asks_where_the_application_does_not() {
    let other = Some("logs/2025-03-01--r2.json".to_string());
    let another = asked_of(QuestionKind::Clash, other, Vec::new());
    for baseless in [Replayed::Nothing, another] {
        let (two, first, held) = Two::theirs_held();
        let (shown, mine) = (two.shown(), record("Mine", 1));
        let intent = |_: &str| mine.to_string();
        let app = Baseless(baseless);
        let put = two
            .store()
            .in_place_of(None, &first, Some(&shown), intent, &app);
        let asked = put.unwrap().in_question.remove(0);
        let question = asked.question;
        assert_eq!((asked.save, question.kind), (held, QuestionKind::Clash));
        assert_eq!(question.path.as_deref(), Some("logs/2025-03-01--r1.json"));
        assert_eq!(question.read_at, Some(two.shown()));
        assert!(question.fields.is_empty());
    }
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
                save.retain(|field, _| field != "answers");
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
    move_all(&work, "a.json", "z.json");
    let like = r#"{"id":2,"x":1,"y":{"p":2,"q":1}}"#;
    let taken = Server::change(&work, &[("a.json", like)]);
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
        let undone = undoes(&repo, &[&answer], &changeset, None, tip).unwrap();
        undone.into_iter().next()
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
    let like = ("b.json", like);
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

    // Another record at the path the answer's was in, which has moved: the
    // ids tell them apart, and not the paths.
    let taken = commit_id(&taken).unwrap();
    let another = r#"{"id":2,"x":1,"y":{"p":3,"q":1}}"#;
    let found = |files: &[_]| found_at(taken, &answer, files, &[]);
    assert_eq!(
        (
            found(&[("z.json", same_field)]),
            found(&[("a.json", another)])
        ),
        (Some("z.json".to_string()), None)
    );
}

/// The same, of a record that the save answered made, by a save read over it:
/// one in a file with no `id`, and a list and a file that is not JSON, each
/// one value. One made with no `id` as another went may be that one moved, so
/// it counts as there before.
#[test]
fn a_record_the_save_answered_made_is_told_by_its_file_where_it_has_no_id() {
    let server = Server::start();
    let (store, root) = crate::testing::fetched(&server.url());
    let work = server.repo();
    let made = [
        ("n.json", r#"{"x":1,"l":[1],"y":1}"#),
        ("one.txt", "one"),
        ("two.txt", "two"),
    ];
    // An answer is given with the save it answers no longer on the branch.
    Server::move_on(&work);
    let first = Server::change(&work, &made);
    crate::testing::refresh(&store).unwrap();
    git(&work, &["update-ref", "refs/heads/main", "main~1"]);
    let changed = [
        ("n.json", r#"{"x":2,"l":[1],"y":1}"#),
        ("one.txt", "one"),
        ("two.txt", "2"),
    ];
    let answer = Server::change(&work, &changed);
    move_all(&work, "n.json", "m.json");
    let moved = git(&work, &["rev-parse", "main"]);
    crate::testing::refresh(&store).unwrap();
    git(&work, &["update-ref", "refs/heads/main", "main~1"]);
    Server::move_on(&work);
    move_all(&work, "n.json", "m.json");
    let again = git(&work, &["rev-parse", "main"]);
    crate::testing::refresh(&store).unwrap();
    let mut copy = std::fs::read_dir(root.path()).unwrap();
    let copy = copy.find_map(|entry| {
        let path = entry.unwrap().path();
        path.join("HEAD").exists().then_some(path)
    });
    let repo = Repository::open(&copy.unwrap()).unwrap();
    let found = |[wrote, at]: [&String; 2], file: (&str, &str)| {
        let answer = Answer {
            wrote: vec![wrote.clone(), at.clone()],
            at: at.clone(),
            after: Vec::new(),
        };
        let (read_at, tip) = (commit_id(wrote), commit_id(at).unwrap());
        let undone = undoes(&repo, &[&answer], &writes(&[file]), read_at, tip).unwrap();
        !undone.is_empty()
    };
    let left = [&first, &answer];
    assert!(!found(left, ("n.json", r#"{"x":2,"l":[1,2],"y":1}"#)));
    assert!(!found(left, ("one.txt", "1")));
    assert!(found(left, ("n.json", r#"{"x":3,"l":[1],"y":1}"#)));
    assert!(found(left, ("two.txt", "3")));
    assert!(found(
        [&moved, &again],
        ("m.json", r#"{"x":4,"l":[1],"y":1}"#)
    ));
}

/// The copy a store has fetched, kept under `root`.
fn copy_in(root: &TempDir) -> Repository {
    let mut copy = std::fs::read_dir(root.path()).unwrap();
    let copy = copy.find_map(|entry| {
        let path = entry.unwrap().path();
        path.join("HEAD").exists().then_some(path)
    });
    Repository::open(&copy.unwrap()).unwrap()
}

/// Two saves that arrived, noted together, with the record put back as it was
/// by another device between them: moved to another file, with an `id` or none
/// to tell it by, or removed and made again. The first still stands over a save
/// that would change what it wrote, and not over one of another field.
#[test]
fn a_save_that_arrived_stands_though_its_record_moved_or_was_made_again() {
    let [with_id, with_none] = [r#"{"id":1,"x":1,"l":[1]}"#, r#"{"x":1,"l":[1]}"#];
    for (record, to) in [
        (with_id, "m.json"),
        (with_none, "m.json"),
        (with_id, "n.json"),
        (with_none, "n.json"),
    ] {
        let server = Server::start();
        let (store, root) = crate::testing::fetched(&server.url());
        let work = server.repo();
        Server::change(&work, &[("n.json", record)]);
        let with = |list: &str| record.replace("[1]", list);
        let first = Server::change(&work, &[("n.json", &with("[1,2]"))]);
        move_all(&work, "n.json", "gone.json");
        move_all(&work, "gone.json", to);
        Server::change(&work, &[(to, record)]);
        let second = Server::change(&work, &[("other.json", "{}")]);
        crate::testing::refresh(&store).unwrap();
        let repo = copy_in(&root);
        let answer = Answer {
            wrote: vec![second.clone(), first],
            at: second.clone(),
            after: Vec::new(),
        };
        let tip = commit_id(&second).unwrap();
        let found = |text: &str| {
            let changeset = writes(&[(to, text)]);
            undoes(&repo, &[&answer], &changeset, None, tip).unwrap()
        };
        assert_eq!(found(&with("[1,3]")), [to], "{record}");
        assert!(found(&with("[1,2,3]")).is_empty(), "{record}");
        let other_field = record.replace(r#""x":1"#, r#""x":2"#);
        assert!(found(&other_field).is_empty(), "{record}");
    }
}

/// A later save noted by each commit that carried it is not read as an answer
/// to a save that made the record, whether or not it still names a save to
/// come after (`after`): a deletion of the record it made is asked about, and
/// so is any change where one of its commits is not here.
#[test]
fn a_later_save_noted_by_each_of_its_commits_is_not_read_as_an_answer() {
    let server = Server::start();
    let (store, root) = crate::testing::fetched(&server.url());
    let work = server.repo();
    let made = [("n.json", r#"{"id":1,"x":1}"#), ("o.json", r#"{"id":2}"#)];
    Server::move_on(&work);
    let first = Server::change(&work, &made[..1]);
    crate::testing::refresh(&store).unwrap();
    git(&work, &["update-ref", "refs/heads/main", "main~1"]);
    Server::change(&work, &made[1..]);
    let again = Server::change(&work, &made[..1]);
    crate::testing::refresh(&store).unwrap();
    let repo = copy_in(&root);
    let tip = commit_id(&again).unwrap();
    for after in [vec!["later".to_string()], Vec::new()] {
        let undone = |oldest: &str, path: &str| {
            let answer = Answer {
                wrote: vec![again.clone(), oldest.to_string()],
                at: again.clone(),
                after: after.clone(),
            };
            let changeset = Changeset {
                deletes: vec![path.to_string()],
                ..Changeset::default()
            };
            undoes(&repo, &[&answer], &changeset, Some(tip), tip).unwrap()
        };
        assert!(!undone(&first, "n.json").is_empty(), "{after:?}");
        assert!(undone(&first, "o.json").is_empty(), "{after:?}");
        assert_eq!(undone(&"0".repeat(40), "o.json"), ["o.json"], "{after:?}");
    }
}

/// A save kept beside one put in question is noted on it by each commit that
/// carried it, newest first, as saves that arrive are.
#[test]
fn a_later_save_is_noted_by_each_of_its_commits_newest_first() {
    let two = Two::new();
    two.save(None, &record("Mine", 1));
    two.save(None, &record("Mine", 5));
    two.theirs(&record("Theirs", 1));
    let mut carried = json!(null);
    two.edit(|saves| carried = saves[1]["commits"].clone());
    one(two.send());
    // Sent, it waits no more, but its note stays.
    two.edit(|saves| {
        let [noted] = &saves[0]["answers"].as_array().unwrap()[..] else {
            panic!("{saves:?}");
        };
        let wrote = noted["wrote"].as_array().unwrap();
        assert_eq!((wrote.len(), &wrote[1]), (2, &carried[0]));
        assert_eq!(noted["at"], wrote[0]);
    });
}

/// Two corrections of the notes, both in question, as another device changed
/// them: then the notes corrected with a save of its own, to what the second
/// was read at (git-data-store#89). The newest stands, and the second is still
/// in question; it is then answered, which its question lets through at once.
#[test]
fn a_save_made_stands_over_one_in_question_before_it() {
    let two = Two::new();
    two.save(None, &record("Mine", 1));
    two.save(None, &record("Third", 1));
    two.theirs(&record("Theirs", 1));
    let [_, second] = &two.send()[..] else {
        panic!("not both in question");
    };
    let kept = two.save(None, &record("Mine", 1));
    assert!(matches!(kept, Saved::Kept { .. }), "{kept:?}");
    for _ in 0..3 {
        two.send();
        assert_eq!(two.on_the_server(), record("Mine", 1));
    }
    asked_about_the_notes(&two.send(), &second.save, "Third", "Mine");
    let put = two.answer(Some(MAY_WRITE), &second.save, &record("Third", 1));
    assert!(matches!(put.saved, Saved::Kept { .. }), "{put:?}");
    assert!(two.send().is_empty());
    assert_eq!(two.on_the_server(), record("Third", 1));
}

/// A save made of another field, or of another record, does not hold back the
/// one in question: it is carried out once it fits, with nothing more asked.
#[test]
fn a_save_made_of_something_else_leaves_one_in_question_as_it_was() {
    for later in [record("Theirs", 5), record_of("r2", "Other", 1)] {
        let two = Two::new();
        two.save(None, &record("Mine", 1));
        two.theirs(&record("Theirs", 1));
        one(two.send());
        assert!(matches!(two.save(None, &later), Saved::Kept { .. }));
        assert_eq!(two.send().len(), 1);
        let landings = two.on_the_server()["landings"].as_u64().unwrap();
        two.theirs(&record("As logged", landings));
        assert!(two.send().is_empty());
        assert_eq!(two.on_the_server(), record("Mine", landings));
    }
}

/// Saves that arrive one after another are one note on a save in question,
/// which grows by an id for each; and one of them dropped leaves the others'
/// part of it, so that they still stand.
#[test]
fn saves_that_arrive_are_noted_together_and_dropped_alone() {
    let two = Two::new();
    two.save(None, &record("Mine", 1));
    two.theirs(&record("Theirs", 1));
    let first = one(two.send());
    two.save(None, &record("As logged", 1));
    two.save(None, &record_of("r2", "Mine", 1));
    let its = |saves: &[Value]| saves[0]["answers"].as_array().unwrap().clone();
    two.edit(|saves| {
        let [noted] = &its(saves)[..] else {
            panic!("{saves:?}");
        };
        let commits = [&saves[2]["commit"], &saves[1]["commit"]];
        assert_eq!(noted["wrote"], json!(commits));
        assert_eq!(noted["at"], saves[2]["commit"]);
    });
    two.theirs(&record_of("r2", "Theirs", 1));
    let in_question = two.send();
    assert_eq!(in_question.len(), 2, "{in_question:?}");
    two.store().drop_save(&in_question[1].save).unwrap();
    two.edit(|saves| assert_eq!(its(saves)[0]["wrote"].as_array().unwrap().len(), 1));
    assert_eq!(one(two.send()), first);
    assert_eq!(two.on_the_server(), record("As logged", 1));
}

/// A list keeps what was changed in it only where that can be told: not where
/// an `id` is there twice, or is null, nor where what was put in since is moved.
#[test]
fn a_list_keeps_what_was_changed_in_it_only_where_that_can_be_told() {
    let one = |id: Value, x: u32| json!({ "id": id, "x": x });
    let keeps = |was: &[Value], now: &[Value], asked: &[Value]| {
        let [was, now, asked] = [was, now, asked].map(|list| Value::Array(list.to_vec()));
        keeps(Some(&was), Some(&now), Some(&asked))
    };
    for id in [json!("a"), Value::Null] {
        let (first, second) = (one(id.clone(), 1), one(id, 2));
        let both = [first.clone(), second.clone()];
        let turned = [second.clone(), first.clone()];
        assert!(!keeps(&both, &[second], &[first]));
        assert!(!keeps(&both, &turned, &both));
    }
    let [a, b, c, d] = ["a", "b", "c", "d"].map(|id| one(json!(id), 1));
    let a2 = one(json!("a"), 2);
    let was = [a.clone(), b.clone()];
    let put = [a.clone(), c.clone(), b.clone()];
    assert!(!keeps(&was, &put, &[a.clone(), b.clone(), c.clone()]));
    assert!(keeps(&was, &put, &[a2.clone(), c.clone(), b.clone()]));
    let put = [a.clone(), b.clone(), c.clone(), d.clone()];
    assert!(!keeps(&was, &put, &[a.clone(), b.clone(), d, c]));
    // Nothing was put in or moved: the order may be anew.
    assert!(keeps(&was, &[a2.clone(), b.clone()], &[b, a2]));
}
