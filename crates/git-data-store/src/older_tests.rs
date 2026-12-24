// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What was changed since a save in question was read is replaced by it, or by
//! an answer to it, only once a person was asked about it (git-data-store#89,
//! git-data-store#80), where one save is of two files, or of a list: made-up
//! records, over a git server the test starts, with the store opened anew for
//! every call.

use std::cell::RefCell;
use std::collections::BTreeSet;

use serde_json::{json, Value};
use tempfile::{tempdir, TempDir};

use crate::testing::{feed_git, git, writes, Server, MAY_WRITE};
use crate::{
    three_way, Base, Changeset, Compared, Error, FieldClash, Files, GitStore, InQuestion, Question,
    QuestionKind, Replay, Replayed, Saved, REPLAY_ROUNDS,
};

const ENTRY: &str = "entries/e.json";

/// What the person sees as one record, its notes, and its landings, how many
/// were at night, and their day, is stored in two files, the flight's named by
/// its day, and compared three ways as one, by names that the files do not
/// have. A question names the entry's file, whichever the field is in, as
/// pilot-logbook's does. An intent is all the values, or null, its deletion.
///
/// No more landings are at night than there are: a save that would have it so
/// is refused, by a question that names the night's alone. A flight that is
/// gone is asked about by the file it was read in, with no field.
struct Joined;

fn seen(files: &Files) -> Option<Value> {
    let read = |pattern: &str| -> Option<Value> {
        let file = files.read(pattern).unwrap().pop()?;
        Some(serde_json::from_str(&file.text).unwrap())
    };
    let (entry, flight) = (read(ENTRY)?, read("flights/*.json")?);
    Some(json!({
        "entry": { "text": entry["notes"] },
        "flight": { "count": flight["landings"], "dark": flight["night"], "on": flight["day"] },
    }))
}

fn asks(notes: u32, landings: u32) -> Value {
    json!({ "entry": { "text": notes }, "flight": { "count": landings, "dark": 0, "on": 1 } })
}

/// The same, with this many landings at night, and on this day.
fn asks_on(notes: u32, landings: u32, night: u32, day: u32) -> Value {
    let mut asks = asks(notes, landings);
    (asks["flight"]["dark"], asks["flight"]["on"]) = (json!(night), json!(day));
    asks
}

fn stored(seen: &Value) -> [(String, String); 2] {
    let flight = &seen["flight"];
    let entry = json!({ "id": "e", "notes": seen["entry"]["text"] });
    let path = format!("flights/{}.json", flight["on"]);
    let flight = json!({
        "id": "f", "landings": flight["count"], "night": flight["dark"], "day": flight["on"],
    });
    [
        (ENTRY.to_string(), entry.to_string()),
        (path, flight.to_string()),
    ]
}

/// What makes `now` as `seen` has it.
fn made(seen: Option<&Value>, now: Option<&Value>) -> Changeset {
    let [to, there] = [seen, now].map(|seen| seen.map_or(Vec::new(), |it| stored(it).to_vec()));
    let changed = to.iter().filter(|file| !there.contains(file));
    let changed: Vec<_> = changed.map(|(path, text)| (&**path, &**text)).collect();
    let gone = there.iter().map(|(path, _)| path.clone());
    let gone = gone.filter(|path| !to.iter().any(|(at, _)| at == path));
    Changeset {
        deletes: gone.collect(),
        ..writes(&changed)
    }
}

fn question(kind: QuestionKind, path: Option<String>, fields: Vec<FieldClash>) -> Replayed {
    Replayed::Ask(Question {
        kind,
        why: format!("{kind:?}"),
        path,
        fields,
        read_at: None,
        depends_on: None,
    })
}

impl Replay for Joined {
    fn replay(&self, intent: &str, was: Option<&Files>, now: &Files) -> Replayed {
        let asked: Option<Value> = serde_json::from_str(intent).unwrap();
        let read = was.map(seen);
        let now = seen(now);
        if let (Some(_), None) = (&asked, &now) {
            let read = read
                .clone()
                .flatten()
                .map(|read| stored(&read)[1].0.clone());
            // Unless it was not there as it was read either.
            if read.is_some() || was.is_none() {
                return question(QuestionKind::Gone, read, Vec::new());
            }
        }
        let was = match read {
            None => Base::Unknown,
            Some(read) => read.map_or(Base::Absent, Base::Present),
        };
        let (compared, comparison) = three_way(&was, asked.as_ref(), now.as_ref());
        let record = match compared {
            Compared::AlreadyThere => return Replayed::Nothing,
            Compared::Unchanged => asked,
            Compared::Merged(record) => Some(record),
            Compared::Clash(fields) => {
                return question(QuestionKind::Clash, Some(ENTRY.to_string()), fields)
            }
        };
        let night = |of: &Value| of["flight"]["dark"].clone();
        if let (Some(asked), Some(now)) = (&record, &now) {
            if night(asked).as_u64() > asked["flight"]["count"].as_u64() {
                let clash = FieldClash {
                    field: vec!["flight".to_string(), "dark".to_string()],
                    was: Base::Unknown,
                    asked: Some(night(asked)),
                    now: Some(night(now)),
                };
                return question(QuestionKind::Refused, Some(ENTRY.to_string()), vec![clash]);
            }
        }
        Replayed::Keep {
            changeset: made(record.as_ref(), now.as_ref()),
            message: "Save".to_string(),
            compared: Some(comparison),
        }
    }
}

const LIST: &str = "lists/l.json";

/// A record that is a list, compared element by element by their ids, with
/// their order apart, as checklist's items are, or as one value. An intent is
/// the list, or `noted`, the list with the notes beside it.
#[derive(Clone, Copy, Debug)]
enum List {
    ById,
    Whole,
}

fn item(id: &str, x: u32) -> Value {
    json!({ "id": id, "x": x })
}

fn noted(list: Value, notes: u32) -> Value {
    json!({ "list": list, "notes": notes })
}

/// The list of an intent, and its notes, null where it has none.
fn parts(items: &Value) -> (&Value, &Value) {
    let list = items.get("list").unwrap_or(items);
    (list, items.get("notes").unwrap_or(&Value::Null))
}

fn list_of(items: &Value) -> String {
    let (list, notes) = parts(items);
    json!({ "id": "l", "list": list, "notes": notes }).to_string()
}

impl List {
    fn view(self, items: &Value) -> Value {
        let (items, notes) = parts(items);
        let List::ById = self else {
            return json!({ "list": items, "notes": notes });
        };
        let id = |item: &Value| item["id"].as_str().unwrap().to_string();
        let items = items.as_array().unwrap();
        let by_id = items.iter().map(|item| (id(item), json!([item])));
        let order: Vec<_> = items.iter().map(id).collect();
        json!({ "items": Value::Object(by_id.collect()), "order": order, "notes": notes })
    }

    /// What it was made of, with what the order lacks last.
    fn items(self, view: &Value) -> Value {
        let List::ById = self else {
            return view.clone();
        };
        let mut left = view["items"].as_object().unwrap().clone();
        let order = view["order"].as_array().unwrap().iter();
        let mut items: Vec<_> = order
            .filter_map(|id| left.remove(id.as_str().unwrap()))
            .collect();
        items.extend(left.into_iter().map(|(_, item)| item));
        let items: Value = items.iter().map(|item| item[0].clone()).collect();
        json!({ "list": items, "notes": view["notes"] })
    }
}

impl Replay for List {
    fn replay(&self, intent: &str, was: Option<&Files>, now: &Files) -> Replayed {
        let seen = |files: &Files| {
            let text = files.read(LIST).unwrap().remove(0).text;
            let record: Value = serde_json::from_str(&text).unwrap();
            self.view(&record)
        };
        let mut asked = self.view(&serde_json::from_str(intent).unwrap());
        let was = was.map(seen);
        let mut now = seen(now);
        // An order that only one side changed is that side's; otherwise the
        // one there is kept, as checklist merges it.
        if let Some(was) = was.as_ref().filter(|was| was["order"] != now["order"]) {
            if was["order"] != asked["order"] {
                asked["order"] = now["order"].clone();
            }
        }
        let was = was.map_or(Base::Unknown, Base::Present);
        let (compared, comparison) = three_way(&was, Some(&asked), Some(&now));
        let list = match compared {
            Compared::AlreadyThere => return Replayed::Nothing,
            Compared::Unchanged => asked,
            Compared::Merged(list) => list,
            Compared::Clash(fields) => {
                return question(QuestionKind::Clash, Some(LIST.to_string()), fields)
            }
        };
        now = self.items(&list);
        Replayed::Keep {
            changeset: writes(&[(LIST, &list_of(&now))]),
            message: "Save".to_string(),
            compared: Some(comparison),
        }
    }
}

/// A person's device, and the server that others save to.
struct Device {
    server: Server,
    here: TempDir,
}

impl Device {
    /// Both values 1.
    fn new() -> Device {
        let device = Device::with(&[]);
        device.theirs(1, 1);
        device.refresh();
        device
    }

    fn with(files: &[(&str, &str)]) -> Device {
        let device = Device {
            server: Server::start(),
            here: tempdir().unwrap(),
        };
        if !files.is_empty() {
            Server::change(&device.server.repo(), files);
            device.refresh();
        }
        device
    }

    fn refresh(&self) {
        crate::testing::refresh(&self.store()).unwrap();
    }

    fn store(&self) -> GitStore {
        crate::testing::store(self.here.path(), &self.server.url())
    }

    fn shown(&self) -> String {
        self.store().commit().unwrap()
    }

    fn theirs(&self, notes: u32, landings: u32) {
        self.theirs_are(&asks(notes, landings));
    }

    fn theirs_are(&self, seen: &Value) {
        let files = stored(seen);
        let files: Vec<_> = files
            .iter()
            .map(|(path, text)| (&**path, &**text))
            .collect();
        Server::change(&self.server.repo(), &files);
    }

    /// Both values as the server has them.
    fn on_the_server(&self) -> (Value, Value) {
        let read = |path: &str| -> Value {
            let text = git(&self.server.repo(), &["show", &format!("main:{path}")]);
            serde_json::from_str(&text).unwrap()
        };
        let (entry, flight) = (read(ENTRY), read("flights/1.json"));
        (entry["notes"].clone(), flight["landings"].clone())
    }

    /// What is here now.
    fn now(&self) -> Option<Value> {
        seen(&self.store().files())
    }

    /// The ordinary form saved, read at a commit (none: the one shown).
    fn save(&self, read_at: Option<&str>, asked: &Value) -> Saved {
        self.save_by(&Joined, read_at, asked)
    }

    fn save_by(&self, app: &impl Replay, read_at: Option<&str>, asked: &Value) -> Saved {
        let put = self.store().put(None, &asked.to_string(), read_at, app);
        put.unwrap().saved
    }

    fn send(&self) -> Vec<InQuestion> {
        self.send_by(&Joined)
    }

    fn send_by(&self, app: &impl Replay) -> Vec<InQuestion> {
        let replayed = self.store().replay_apart(MAY_WRITE, REPLAY_ROUNDS, app);
        let replayed = replayed.unwrap();
        assert!(replayed.not_sent.is_none(), "{replayed:?}");
        replayed.in_question
    }

    /// Saved again in place of the first save in question, over what is shown.
    fn answer(&self, app: &impl Replay, asked: &Value) -> Saved {
        let saves = self.store().waiting().unwrap().saves;
        let save = saves.into_iter().find(|save| save.in_question).unwrap();
        self.answer_to(&save.id, app, asked).unwrap()
    }

    fn answer_to(&self, save: &str, app: &impl Replay, asked: &Value) -> Result<Saved, Error> {
        let (shown, intent) = (self.shown(), |_: &str| asked.to_string());
        let store = self.store();
        let put = store.in_place_of(None, save, Some(&shown), intent, app)?;
        Ok(put.saved)
    }

    fn kept_at_once(&self, app: &impl Replay, asked: &Value) {
        let saved = self.answer(app, asked);
        assert!(matches!(saved, Saved::Kept { .. }), "{asked}: {saved:?}");
    }

    /// Asked about once, with exactly these fields and what each has now, and
    /// nothing changed; and then taken.
    fn asked_once(&self, app: &impl Replay, asked: &Value, fields: &[(&str, Value)]) {
        let shown = self.shown();
        let Saved::Asked(question) = self.answer(app, asked) else {
            panic!("{asked}: not asked about");
        };
        assert_eq!(self.shown(), shown);
        let fields = fields
            .iter()
            .map(|(field, now)| (field.to_string(), now.clone()));
        assert_eq!(named(&question), fields.collect::<Vec<_>>(), "{asked}");
        self.kept_at_once(app, asked);
    }
}

/// The fields of a question, and what it says that each has now.
fn named(question: &Question) -> Vec<(String, Value)> {
    let fields = question.fields.iter();
    let named = fields.map(|it| (it.field.join("/"), it.now.clone().unwrap_or_default()));
    named.collect()
}

/// A save that asks for more than its commit had to change, as the landings
/// were so already: the landings that the person then set with a save of
/// their own stand over it.
#[test]
fn a_save_made_stands_over_all_that_one_in_question_asks() {
    let device = Device::new();
    let open = device.shown();
    device.save(None, &asks(1, 2));
    device.save(Some(&open), &asks(5, 2));
    device.theirs(9, 1);
    assert_eq!(device.send().len(), 1);
    let kept = device.save(None, &asks(9, 1));
    assert!(matches!(kept, Saved::Kept { .. }), "{kept:?}");
    device.send();
    device.theirs(1, 1);
    for _ in 0..2 {
        assert_eq!(device.send().len(), 1);
        assert_eq!(device.on_the_server(), (json!(1), json!(1)));
    }
}

/// Two saves waiting as commits, the first then put in question and the second
/// kept: the second is the person's later word, as one that arrives is.
#[test]
fn a_save_kept_stands_over_an_earlier_one_put_in_question_beside_it() {
    let device = Device::new();
    device.save(None, &asks(5, 2));
    device.save(None, &asks(5, 1));
    device.theirs(9, 2);
    assert_eq!(device.send().len(), 1);
    assert_eq!(device.on_the_server(), (json!(9), json!(1)));
    device.theirs(1, 1);
    for _ in 0..2 {
        assert_eq!(device.send().len(), 1);
        assert_eq!(device.on_the_server(), (json!(1), json!(1)));
    }
}

/// An element that the person put in a list since is no reason to ask about a
/// save in question that keeps it, and changes another; one that they changed
/// is.
#[test]
fn a_save_in_question_that_keeps_what_was_put_in_a_list_is_carried_out() {
    let (a, c, d) = (|x| item("a", x), || item("c", 1), || item("d", 1));
    for (later, carried_out) in [(json!([a(3), c()]), true), (json!([a(1), c()]), false)] {
        let device = Device::with(&[(LIST, &list_of(&json!([a(1)])))]);
        let theirs = |list: Value| {
            Server::change(&device.server.repo(), &[(LIST, &list_of(&list))]);
        };
        let app = &List::ById;
        device.save_by(app, None, &json!([a(2), d()]));
        theirs(json!([a(3)]));
        assert_eq!(device.send_by(app).len(), 1);
        let kept = device.save_by(app, None, &later);
        assert!(matches!(kept, Saved::Kept { .. }), "{kept:?}");
        device.send_by(app);
        theirs(json!([a(1), c()]));
        let in_question = device.send_by(app);
        assert_eq!(in_question.is_empty(), carried_out, "{in_question:?}");
        let list = match carried_out {
            true => json!([a(2), c(), d()]),
            false => json!([a(1), c()]),
        };
        let there = git(&device.server.repo(), &["show", &format!("main:{LIST}")]);
        assert_eq!(there.trim(), list_of(&list));
    }
}

/// Two saves in question, of a list and of the notes beside it. The person
/// changes an element of the list, and then answers the second save, putting
/// one in, or changing the same element once more, as they do. The first save
/// keeps what the answer did to the list, but would take out the element that
/// they changed, which is asked about; one that leaves it as the answer has it
/// is carried out.
#[test]
fn a_save_that_keeps_what_an_answer_put_in_a_list_is_asked_about_an_earlier_change() {
    let app = &List::ById;
    let list = |a: u32, c: u32, notes: u32| noted(json!([item("a", a), item("c", c)]), notes);
    for asked in [true, false] {
        let device = Device::with(&[(LIST, &list_of(&list(1, 1, 1)))]);
        let theirs = |list: &Value| {
            Server::change(&device.server.repo(), &[(LIST, &list_of(list))]);
        };
        let first = match asked {
            true => noted(json!([item("a", 2)]), 1),
            false => list(2, 1, 1),
        };
        device.save_by(app, None, &first);
        theirs(&list(3, 1, 1));
        assert_eq!(device.send_by(app).len(), 1);
        device.save_by(app, None, &list(3, 1, 2));
        theirs(&list(3, 1, 3));
        let in_question = device.send_by(app);
        assert_eq!(in_question.len(), 2, "{in_question:?}");
        device.save_by(app, None, &list(3, 5, 3));
        let (c, d) = (if asked { 5 } else { 6 }, item("d", 1));
        let answer = |a, c| noted(json!([item("a", a), item("c", c), d]), 2);
        let give = || device.answer_to(&in_question[1].save, app, &answer(3, c));
        if !asked {
            let saved = give();
            assert!(matches!(saved, Ok(Saved::Asked(_))), "{saved:?}");
        }
        let saved = give();
        assert!(matches!(saved, Ok(Saved::Kept { .. })), "{saved:?}");
        assert_eq!(device.send_by(app).len(), 1);
        theirs(&answer(1, if asked { 1 } else { c }));
        assert_eq!(device.send_by(app).len(), usize::from(asked), "{first}");
    }
}

/// The ordinary clash: the person's own value, or a new one, for the field
/// that the question named, though it is stored in another file than the
/// question's; and a new value for one that nobody else changed.
#[test]
fn a_clash_settled_by_the_person_is_taken_at_once() {
    for answer in [asks(1, 2), asks(1, 7), asks(6, 2)] {
        let device = Device::new();
        device.save(None, &asks(1, 2));
        device.theirs(1, 3);
        let asked = device.send().remove(0).question;
        assert_eq!(asked.path.as_deref(), Some(ENTRY));
        device.kept_at_once(&Joined, &answer);
        assert!(device.send().is_empty());
        assert_eq!(device.now(), Some(answer));
    }
}

/// The notes clash, and the landings were changed too, which the question did
/// not name: whether the answer has them as they were, or anew, it is asked
/// about once, for the landings alone. With them as they are, it is taken.
#[test]
fn an_answer_that_replaces_what_the_question_did_not_name_is_asked_about_once() {
    for (landings, by_us) in [(1, true), (1, false), (7, true), (7, false)] {
        let device = Device::new();
        device.save(None, &asks(5, 1));
        if by_us {
            device.save(None, &asks(5, 3));
        }
        device.theirs(9, if by_us { 1 } else { 3 });
        let question = device.send().remove(0).question;
        assert_eq!(named(&question), [("entry/text".to_string(), json!(9))]);
        let count = ("flight/count", json!(3));
        device.asked_once(&Joined, &asks(5, landings), &[count]);
        assert!(device.send().is_empty());
        assert_eq!(device.on_the_server(), (json!(5), json!(landings)));
    }
    let device = Device::new();
    device.save(None, &asks(5, 1));
    device.theirs(9, 3);
    device.send();
    device.kept_at_once(&Joined, &asks(5, 3));
}

/// The same answer is taken though a send came between; unless what it would
/// replace was changed again, which is asked about once more.
#[test]
fn what_was_asked_is_not_asked_again_unless_it_changed() {
    for changed in [false, true] {
        let device = Device::new();
        device.save(None, &asks(5, 1));
        device.theirs(9, 3);
        device.send();
        let asked = device.answer(&Joined, &asks(5, 1));
        assert!(matches!(asked, Saved::Asked(_)), "{asked:?}");
        device.theirs(9, if changed { 4 } else { 3 });
        Server::move_on(&device.server.repo());
        assert_eq!(device.send().len(), 1);
        match changed {
            true => device.asked_once(&Joined, &asks(5, 1), &[("flight/count", json!(4))]),
            false => device.kept_at_once(&Joined, &asks(5, 1)),
        }
    }
}

/// The value that the question showed was changed again before the answer: by
/// the person, to another, or back to what the save was read at.
#[test]
fn a_value_changed_after_the_question_was_not_shown() {
    for landings in [3, 1] {
        let device = Device::new();
        device.save(None, &asks(1, 5));
        device.theirs(1, 2);
        device.send();
        device.save(None, &asks(1, landings));
        let count = ("flight/count", json!(landings));
        device.asked_once(&Joined, &asks(1, 5), &[count]);
    }
}

/// A refusal that names the night's landings alone: that they fit only with
/// more landings doesn't make it one that showed how many there are now.
#[test]
fn a_field_that_a_rule_ties_to_one_named_was_not_shown() {
    let device = Device::with(&[]);
    device.theirs_are(&asks_on(1, 5, 1, 1));
    device.refresh();
    device.save(None, &asks_on(1, 5, 4, 1));
    device.theirs_are(&asks_on(1, 3, 1, 1));
    let question = device.send().remove(0).question;
    assert_eq!(question.kind, QuestionKind::Refused);
    let older = asks_on(1, 5, 4, 1);
    device.asked_once(&Joined, &older, &[("flight/count", json!(3))]);
}

/// The record deleted since the question: an answer that puts it back is asked
/// about, whatever is in it. Of one that the question said was gone, it is
/// taken at once, though it is put in another file than it was read in.
#[test]
fn a_record_deleted_since_is_put_back_only_once_that_was_shown() {
    let device = Device::new();
    device.save(None, &asks(5, 1));
    device.theirs(9, 3);
    device.send();
    device.save(None, &Value::Null);
    let first = asks(5, 3);
    let Saved::Asked(question) = device.answer(&Joined, &first) else {
        panic!("not asked about");
    };
    assert!(question.fields.iter().all(|field| field.now.is_none()));
    device.kept_at_once(&Joined, &first);

    let device = Device::new();
    device.save(None, &asks_on(1, 1, 0, 2));
    let gone = "commit refs/heads/main\ncommitter E <e@example.invalid> 1765800000 +0000\n\
         data 4\nGone\nfrom refs/heads/main^0\nD flights/1.json\n";
    feed_git(
        &device.server.repo(),
        &["fast-import", "--quiet"],
        gone.as_bytes(),
    );
    assert_eq!(device.send().remove(0).question.kind, QuestionKind::Gone);
    let moved = asks_on(1, 1, 0, 2);
    device.kept_at_once(&Joined, &moved);
    assert_eq!(device.now(), Some(moved));
}

/// The flight moved to another file by the save that changed its landings.
#[test]
fn what_was_changed_as_its_record_moved_is_asked_about() {
    let device = Device::new();
    device.save(None, &asks(5, 1));
    device.theirs(9, 1);
    device.send();
    device.save(None, &asks_on(9, 3, 0, 2));
    let count = ("flight/count", json!(3));
    device.asked_once(&Joined, &asks_on(5, 1, 0, 2), &[count]);
}

/// A question about the record by the file it was read in, which is named by a
/// value that another device changed, as pilot-logbook's entries are by their
/// date: the answer's names the file that the record is in now.
#[test]
fn a_clash_over_the_name_of_a_file_is_taken_at_once() {
    struct Named;
    impl Replay for Named {
        fn replay(&self, intent: &str, was: Option<&Files>, now: &Files) -> Replayed {
            let mut came = Joined.replay(intent, was, now);
            if let Replayed::Ask(question) = &mut came {
                let read = seen(was.unwrap_or(now)).unwrap();
                question.path = Some(stored(&read)[1].0.clone());
            }
            came
        }
    }
    let device = Device::new();
    device.save_by(&Named, None, &asks_on(1, 1, 0, 2));
    device.theirs_are(&asks_on(1, 1, 0, 3));
    let question = device.send_by(&Named).remove(0).question;
    assert_eq!(question.path.as_deref(), Some("flights/1.json"));
    device.kept_at_once(&Named, &asks_on(1, 1, 0, 2));
}

/// Two saves in question, of the notes and of both: what the second asks is
/// not on the branch, so an answer to the first that has it as the first did
/// replaces nothing of it; and one that has the second's landings replaces the
/// other device's, which the first's question did not name.
#[test]
fn a_save_that_waits_too_has_changed_nothing() {
    for (answer, theirs, asked) in [(asks(5, 2), 1, false), (asks(5, 3), 9, true)] {
        let device = Device::new();
        device.save(None, &asks(5, if asked { 1 } else { 2 }));
        device.theirs(9, theirs);
        device.send();
        device.save(None, &asks(7, 3));
        device.theirs(8, theirs);
        let in_question = device.send();
        assert_eq!(in_question.len(), 2, "{in_question:?}");
        match asked {
            true => device.asked_once(&Joined, &answer, &[("flight/count", json!(9))]),
            false => device.kept_at_once(&Joined, &answer),
        }
    }
}

/// A list as one value, or by its elements' ids: the question names the first
/// element, or the list as it was then; and what was put in, taken out or
/// moved since is asked about where the answer undoes it, and only there.
#[test]
fn what_was_changed_in_a_list_is_asked_about_only_where_it_is_undone() {
    let (a, b, c) = (|x| item("a", x), |x| item("b", x), |x| item("c", x));
    let both = json!([a(3), b(1)]);
    for (since, answer, asked) in [
        (json!([a(3), b(5)]), json!([a(2), b(1)]), true),
        (json!([a(3), b(5)]), json!([a(2), b(5)]), false),
        (json!([a(3), b(1), c(5)]), json!([]), true),
        (json!([a(3), b(1), c(5)]), json!([a(2), b(1)]), true),
        (json!([a(3), b(1), c(5)]), json!([a(2), b(1), c(5)]), false),
        (json!([]), json!([a(7), b(1)]), true),
        (json!([a(3)]), json!([a(2), b(7)]), true),
        (json!([b(1), a(3)]), json!([a(2), b(1)]), true),
        (json!([b(1), a(3)]), json!([b(1), a(2), c(1)]), false),
    ] {
        for app in [List::ById, List::Whole] {
            let device = Device::with(&[(LIST, &list_of(&json!([a(1), b(1)])))]);
            device.save_by(&app, None, &json!([a(2), b(1)]));
            Server::change(&device.server.repo(), &[(LIST, &list_of(&both))]);
            assert_eq!(device.send_by(&app).len(), 1);
            device.save_by(&app, None, &since);
            // As one value, the list is not as the question showed it.
            let asked = asked || matches!(app, List::Whole);
            let case = format!("{app:?}: {answer} over {since}");
            let saved = device.answer(&app, &answer);
            assert_eq!(matches!(saved, Saved::Asked(_)), asked, "{case}: {saved:?}");
            if asked {
                device.kept_at_once(&app, &answer);
            }
        }
    }
}

/// A caution, and a deletion, confirmed over what others changed.
#[test]
fn what_is_confirmed_over_nothing_new_is_taken_at_once() {
    let device = Device::new();
    device.save(None, &Value::Null);
    device.theirs(1, 3);
    let question = device.send().remove(0).question;
    assert_eq!(question.fields.len(), 1);
    device.kept_at_once(&Joined, &Value::Null);
    assert_eq!(device.now(), None);
}

/// Where the store asks about a save, for the notes that the person saved
/// since, its question has every field where the two differ. The landings are
/// not among those that the save changed, so a page need not show them.
#[test]
fn a_field_that_the_save_asked_about_left_alone_was_not_shown() {
    let device = Device::new();
    device.save(None, &asks(5, 1));
    device.theirs(9, 1);
    device.send();
    device.save(None, &asks(1, 1));
    device.theirs(9, 9);
    device.send();
    device.theirs(1, 9);
    let question = device.send().remove(0).question;
    assert_eq!(named(&question).len(), 2, "{question:?}");
    device.asked_once(&Joined, &asks(5, 1), &[("flight/count", json!(9))]);
}

/// The commit that the save was read at isn't here, as after a damaged copy
/// was fetched again: whatever its question did not name is asked about.
#[test]
fn where_what_was_read_is_not_known_the_answer_is_asked_about() {
    let device = Device::new();
    device.save(None, &asks(5, 1));
    device.theirs(9, 3);
    let file = device.here.path().join("waiting.json");
    let mut kept: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    kept["saves"][0]["read_at"] = json!("0".repeat(39) + "1");
    std::fs::write(&file, kept.to_string()).unwrap();
    assert_eq!(named(&device.send().remove(0).question).len(), 2);
    device.kept_at_once(&Joined, &asks(5, 1));
}

/// The record changed while the person answered, so that the application asks
/// about the answer itself: what that names was shown.
#[test]
fn what_the_application_named_over_an_answer_was_shown() {
    let device = Device::new();
    device.save(None, &asks(1, 5));
    device.theirs(1, 2);
    let save = device.send().remove(0).save;
    let shown = device.shown();
    device.save(None, &asks(1, 3));
    let (store, intent) = (device.store(), |_: &str| asks(1, 5).to_string());
    let put = store.in_place_of(None, &save, Some(&shown), intent, &Joined);
    assert!(matches!(put.unwrap().saved, Saved::Asked(_)));
    device.kept_at_once(&Joined, &asks(1, 5));
}

/// An application that asks nothing with no base, and one that names no more
/// than a rule refuses.
struct Silent;

impl Replay for Silent {
    fn replay(&self, intent: &str, was: Option<&Files>, now: &Files) -> Replayed {
        match was {
            None => question(QuestionKind::Refused, None, Vec::new()),
            was => Joined.replay(intent, was, now),
        }
    }
}

/// The store then asks for itself, about all of it at once, by the names in
/// the files.
#[test]
fn the_store_names_what_the_application_does_not() {
    let device = Device::new();
    device.save(None, &asks(5, 1));
    device.theirs(9, 1);
    device.send_by(&Silent);
    device.save(None, &asks(8, 3));
    let fields = [("notes", json!(8)), ("landings", json!(3))];
    device.asked_once(&Silent, &asks(5, 1), &fields);
}

/// What was shown, as `waiting.json` has it; and the file as 0.9.0 to 0.13.0
/// write it again, without that: no save is lost, and the person is asked once
/// more.
#[test]
fn what_was_shown_is_noted_in_the_file_and_may_be_left_out() {
    let device = Device::new();
    device.save(None, &asks(5, 1));
    let file = device.here.path().join("waiting.json");
    let read = || -> Value { serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap() };
    let notes = ["asked", "asked_of_answers"];
    let noted = |name: [&str; 2], now: u32| json!([{ "record": "e", "field": name, "now": now }]);
    assert!(notes.iter().all(|it| read()["saves"][0].get(it).is_none()));
    device.theirs(9, 3);
    device.send();
    assert_eq!(read()["saves"][0]["asked"], noted(["entry", "text"], 9));
    device.answer(&Joined, &asks(5, 1));
    let mut kept = read();
    let save = kept["saves"][0].as_object_mut().unwrap();
    assert_eq!(save["asked_of_answers"], noted(["flight", "count"], 3));
    notes.iter().for_each(|it| drop(save.remove(*it)));
    std::fs::write(&file, kept.to_string()).unwrap();
    let both = [("entry/text", json!(9)), ("flight/count", json!(3))];
    device.asked_once(&Joined, &asks(5, 1), &both);
    assert!(notes.iter().all(|it| read()["saves"][0].get(it).is_none()));
}

/// Nothing is noted as shown where the question can't be answered: here what
/// an earlier save in question did can't be read.
#[test]
fn what_nobody_was_asked_was_not_shown() {
    let device = Device::new();
    device.save(None, &asks(5, 1));
    let file = device.here.path().join("waiting.json");
    let saves: Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
    device.theirs(9, 1);
    device.send();
    // Not made on the first, whose commit is thus not read for it.
    device.save(None, &asks(6, 1));
    device.theirs(7, 1);
    let second = device.send().remove(1).save;
    device.save(None, &asks(8, 1));
    let first = saves["saves"][0]["commit"].as_str().unwrap();
    let object = format!("copy/objects/{}/{}", &first[..2], &first[2..]);
    let object = device.here.path().join(object);
    let whole = std::fs::read(&object).unwrap();
    std::fs::remove_file(&object).unwrap();
    std::fs::write(&object, "damaged").unwrap();
    let failed = device.answer_to(&second, &Joined, &asks(6, 1));
    assert!(matches!(failed, Err(Error::Damaged(_))), "{failed:?}");
    std::fs::remove_file(&object).unwrap();
    std::fs::write(&object, whole).unwrap();
    for asked in [true, false] {
        let saved = device.answer_to(&second, &Joined, &asks(6, 1)).unwrap();
        assert_eq!(matches!(saved, Saved::Asked(_)), asked, "{saved:?}");
    }
}

/// An application that keeps what it was last asked, as pilot-logbook and
/// pilot-training do.
struct Keeping(RefCell<Vec<(bool, Option<Value>)>>);

impl Replay for Keeping {
    fn replay(&self, intent: &str, was: Option<&Files>, now: &Files) -> Replayed {
        self.0.borrow_mut().push((was.is_some(), seen(now)));
        Joined.replay(intent, was, now)
    }
}

/// However often it is asked, the last is of the answer over the files as they
/// are: with its base where it is taken, and then with none where the person
/// is asked.
#[test]
fn the_last_an_application_is_asked_is_what_comes_of_the_answer() {
    for taken in [true, false] {
        let device = Device::new();
        device.save(None, &asks(5, 1));
        device.theirs(9, if taken { 1 } else { 3 });
        device.send();
        let (app, now) = (Keeping(RefCell::default()), device.now());
        let saved = device.answer(&app, &asks(5, 1));
        assert_eq!(matches!(saved, Saved::Kept { .. }), taken, "{saved:?}");
        let mut asked = app.0.into_inner();
        if !taken {
            assert_eq!(asked.pop(), Some((false, now.clone())));
        }
        assert_eq!(asked.pop(), Some((true, now)));
    }
}

/// What is done, in the test below: a field set here, or elsewhere, to a
/// number never used before, or a send.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Did {
    Here(usize),
    There(usize),
    Send,
}

/// Every order of a save and two things more, with a send; then nothing, or
/// one more. And then every answer to each save in question, of values that
/// were there, that it had, and new. The rule is held to as it is written: an
/// answer is asked about where it replaces a value that is not the one the
/// save was read at, and that its question did not name; the question names
/// those, and no other; and the same answer is then taken.
#[test]
fn in_every_order_what_an_answer_replaces_was_shown() {
    use Did::*;
    let (mut taken, mut asked) = (0, 0);
    for second in [Here(0), Here(1), There(0), There(1), Send] {
        for third in [Here(0), Here(1), There(0), There(1)] {
            let both = [second, third];
            if !both.iter().any(|did| matches!(did, There(_))) {
                continue;
            }
            for more in [&[][..], &[Here(1)], &[There(0), Send]] {
                let did = [&[Here(0)], &both[..], &[Send], more].concat();
                for was_asked in answered_after(&did) {
                    *(if was_asked { &mut asked } else { &mut taken }) += 1;
                }
            }
        }
    }
    assert!(taken > 100 && asked > 100, "{taken} {asked}");
}

/// Whether each answer tried after these was asked about.
fn answered_after(did: &[Did]) -> Vec<bool> {
    let both = |seen: &Value| {
        [&seen["entry"]["text"], &seen["flight"]["count"]].map(|it| it.as_u64().unwrap() as u32)
    };
    let device = Device::new();
    let (mut last, mut there, mut questions) = (1, [1, 1], Vec::new());
    for did in did {
        last += 1;
        let mut now = both(&device.now().unwrap());
        match *did {
            Did::Here(n) => {
                now[n] = last;
                device.save(None, &asks(now[0], now[1]));
            }
            Did::There(n) => {
                there[n] = last;
                device.theirs(there[0], there[1]);
            }
            Did::Send => {
                questions = device.send();
                there = both(&device.now().unwrap());
            }
        }
    }
    let (store, now) = (device.store(), both(&device.now().unwrap()));
    let [file, copy] = ["waiting.json", "copy"].map(|it| device.here.path().join(it));
    let (waiting, tip) = (std::fs::read(&file).unwrap(), device.shown());
    let mut tried = Vec::new();
    for save in store.waiting().unwrap().saves {
        let Some(asked) = questions.iter().find(|it| it.save == save.id) else {
            continue;
        };
        let read = store.files_at(&save.read_at.unwrap()).unwrap().unwrap();
        let read = both(&seen(&read).unwrap());
        let its = both(&serde_json::from_str(&save.intent).unwrap());
        let named_at_first = named(&asked.question);
        let names = [("entry/text", 0), ("flight/count", 1)];
        let values = |n: usize| BTreeSet::from([its[n], read[n], now[n], last + 1]);
        for notes in values(0) {
            for landings in values(1) {
                let answer = [notes, landings];
                if answer == now {
                    continue;
                }
                let unseen = names.iter().filter(|(name, n)| {
                    let field = (name.to_string(), json!(now[*n]));
                    let shown = its[*n] != read[*n] && named_at_first.contains(&field);
                    answer[*n] != now[*n] && now[*n] != read[*n] && !shown
                });
                let unseen = unseen.map(|(name, n)| (name.to_string(), json!(now[*n])));
                let unseen: Vec<_> = unseen.collect();
                let case = format!("{did:?}: {answer:?} over {now:?}, read at {read:?}");
                let ask = asks(notes, landings);
                let mut saved = device.answer_to(&save.id, &Joined, &ask).unwrap();
                tried.push(!unseen.is_empty());
                if let Saved::Asked(question) = &saved {
                    assert_eq!(named(question), unseen, "{case}");
                    saved = device.answer_to(&save.id, &Joined, &ask).unwrap();
                } else {
                    assert!(unseen.is_empty(), "{case}: {unseen:?} not asked about");
                }
                assert!(matches!(saved, Saved::Kept { .. }), "{case}: {saved:?}");
                // As it was before, for the next.
                std::fs::write(&file, &waiting).unwrap();
                git(&copy, &["update-ref", "refs/heads/main", &tip]);
            }
        }
    }
    tried
}
