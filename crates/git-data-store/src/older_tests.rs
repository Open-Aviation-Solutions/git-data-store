// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! An older value of a person's never replaces a newer one unless they were
//! asked about it (git-data-store#89), where one save is of two
//! files, or of a list: made-up records, over a git server the test starts,
//! with the store opened anew for every call.

use serde_json::{json, Value};
use tempfile::{tempdir, TempDir};

use crate::testing::{git, writes, Server, MAY_WRITE};
use crate::{
    three_way, Base, Compared, Files, GitStore, InQuestion, Question, QuestionKind, Replay,
    Replayed, Saved, REPLAY_ROUNDS,
};

const ENTRY: &str = "entries/e.json";
const FLIGHT: &str = "flights/f.json";

/// What the person sees as one record, its notes and its landings, is stored
/// in two files, and compared three ways as one, by names that the files do
/// not have. A question names the entry's file, whichever the field is in, as
/// pilot-logbook's does. An intent is both values.
struct Joined;

fn seen(files: &Files) -> Value {
    let read = |path: &str| -> Value {
        let file = files.read(path).unwrap().remove(0);
        serde_json::from_str(&file.text).unwrap()
    };
    json!({
        "entry": { "text": read(ENTRY)["notes"] },
        "flight": { "count": read(FLIGHT)["landings"] },
    })
}

fn asks(notes: u32, landings: u32) -> Value {
    json!({ "entry": { "text": notes }, "flight": { "count": landings } })
}

fn stored(seen: &Value) -> [(&'static str, String); 2] {
    let entry = json!({ "id": "e", "notes": seen["entry"]["text"] });
    let flight = json!({ "id": "f", "landings": seen["flight"]["count"] });
    [(ENTRY, entry.to_string()), (FLIGHT, flight.to_string())]
}

impl Replay for Joined {
    fn replay(&self, intent: &str, was: Option<&Files>, now: &Files) -> Replayed {
        let asked: Value = serde_json::from_str(intent).unwrap();
        let was = was.map_or(Base::Unknown, |was| Base::Present(seen(was)));
        let now = seen(now);
        let (compared, comparison) = three_way(&was, Some(&asked), Some(&now));
        let record = match compared {
            Compared::AlreadyThere => return Replayed::Nothing,
            Compared::Unchanged => asked,
            Compared::Merged(record) => record,
            Compared::Clash(fields) => {
                return Replayed::Ask(Question {
                    kind: QuestionKind::Clash,
                    why: "changed since".to_string(),
                    path: Some(ENTRY.to_string()),
                    fields,
                    read_at: None,
                    depends_on: None,
                })
            }
        };
        let (made, there) = (stored(&record), stored(&now));
        let changed = made.iter().filter(|file| !there.contains(file));
        let changed: Vec<_> = changed.map(|(path, text)| (*path, text.as_str())).collect();
        Replayed::Keep {
            changeset: writes(&changed),
            message: "Save".to_string(),
            compared: Some(comparison),
        }
    }
}

const LIST: &str = "lists/l.json";

/// A record that is a list, compared element by element by their ids, as
/// checklist's items are. An intent is each element's value, by its id, and with
/// them the record's notes, if it has any, which are no part of the list.
struct List;

fn list_of(items: &Value) -> String {
    let notes = items.get("notes");
    let items = items.as_object().unwrap().iter();
    let items = items.filter(|(id, _)| *id != "notes");
    let items: Vec<_> = items.map(|(id, x)| json!({ "id": id, "x": x })).collect();
    json!({ "id": "l", "list": items, "notes": notes }).to_string()
}

impl Replay for List {
    fn replay(&self, intent: &str, was: Option<&Files>, now: &Files) -> Replayed {
        let seen = |files: &Files| {
            let text = files.read(LIST).unwrap().remove(0).text;
            let record: Value = serde_json::from_str(&text).unwrap();
            let items = record["list"].as_array().unwrap().iter();
            let items = items.map(|it| (it["id"].as_str().unwrap().to_string(), it["x"].clone()));
            let notes = Some(&record["notes"]).filter(|notes| !notes.is_null());
            let notes = notes.map(|notes| ("notes".to_string(), notes.clone()));
            Value::Object(items.chain(notes).collect())
        };
        let asked: Value = serde_json::from_str(intent).unwrap();
        let was = was.map_or(Base::Unknown, |was| Base::Present(seen(was)));
        let (compared, comparison) = three_way(&was, Some(&asked), Some(&seen(now)));
        let list = match compared {
            Compared::AlreadyThere => return Replayed::Nothing,
            Compared::Unchanged => asked,
            Compared::Merged(list) => list,
            Compared::Clash(fields) => {
                return Replayed::Ask(Question {
                    kind: QuestionKind::Clash,
                    why: "changed since".to_string(),
                    path: Some(LIST.to_string()),
                    fields,
                    read_at: None,
                    depends_on: None,
                })
            }
        };
        Replayed::Keep {
            changeset: writes(&[(LIST, &list_of(&list))]),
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
        let device = Device {
            server: Server::start(),
            here: tempdir().unwrap(),
        };
        device.theirs(1, 1);
        crate::testing::refresh(&device.store()).unwrap();
        device
    }

    fn store(&self) -> GitStore {
        crate::testing::store(self.here.path(), &self.server.url())
    }

    fn shown(&self) -> String {
        self.store().commit().unwrap()
    }

    fn theirs(&self, notes: u32, landings: u32) {
        let files = stored(&asks(notes, landings));
        let files: Vec<_> = files.iter().map(|(path, text)| (*path, &**text)).collect();
        Server::change(&self.server.repo(), &files);
    }

    /// Both values as the server has them.
    fn on_the_server(&self) -> (Value, Value) {
        let read = |path: &str| -> Value {
            let text = git(&self.server.repo(), &["show", &format!("main:{path}")]);
            serde_json::from_str(&text).unwrap()
        };
        let (entry, flight) = (read(ENTRY), read(FLIGHT));
        (entry["notes"].clone(), flight["landings"].clone())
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
/// is. So too where they put in another with a second save.
#[test]
fn a_save_in_question_that_keeps_what_was_put_in_a_list_is_carried_out() {
    for (later, again, carried_out) in [
        (json!({ "a": 3, "c": 1 }), false, true),
        (json!({ "a": 3, "c": 1 }), true, true),
        (json!({ "a": 1, "c": 1 }), false, false),
    ] {
        let device = Device::new();
        let theirs = |list: Value| {
            Server::change(&device.server.repo(), &[(LIST, &list_of(&list))]);
        };
        theirs(json!({ "a": 1 }));
        crate::testing::refresh(&device.store()).unwrap();
        device.save_by(&List, None, &json!({ "a": 2, "d": 1 }));
        theirs(json!({ "a": 3 }));
        assert_eq!(device.send_by(&List).len(), 1);
        let kept = device.save_by(&List, None, &later);
        assert!(matches!(kept, Saved::Kept { .. }), "{kept:?}");
        let mut list = json!({ "a": 1, "c": 1 });
        if again {
            device.save_by(&List, None, &json!({ "a": 3, "c": 1, "e": 1 }));
            list["e"] = json!(1);
        }
        device.send_by(&List);
        theirs(list.clone());
        let in_question = device.send_by(&List);
        assert_eq!(in_question.is_empty(), carried_out, "{in_question:?}");
        if carried_out {
            list["a"] = json!(2);
            list["d"] = json!(1);
        }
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
    let list = |a: u32, c: u32, notes: u32| json!({ "a": a, "c": c, "notes": notes });
    for asked in [true, false] {
        let device = Device::new();
        let theirs = |list: &Value| {
            Server::change(&device.server.repo(), &[(LIST, &list_of(list))]);
        };
        theirs(&list(1, 1, 1));
        crate::testing::refresh(&device.store()).unwrap();
        let first = match asked {
            true => json!({ "a": 2, "notes": 1 }),
            false => list(2, 1, 1),
        };
        device.save_by(&List, None, &first);
        theirs(&list(3, 1, 1));
        assert_eq!(device.send_by(&List).len(), 1);
        device.save_by(&List, None, &list(3, 1, 2));
        theirs(&list(3, 1, 3));
        let in_question = device.send_by(&List);
        assert_eq!(in_question.len(), 2, "{in_question:?}");
        device.save_by(&List, None, &list(3, 5, 3));
        let mut answer = list(3, if asked { 5 } else { 6 }, 2);
        answer["d"] = json!(1);
        let (shown, intent) = (device.shown(), |_: &str| answer.to_string());
        let second = &in_question[1].save;
        let store = device.store();
        let put = store.in_place_of(None, second, Some(&shown), intent, &List);
        let saved = put.unwrap().saved;
        assert!(matches!(saved, Saved::Kept { .. }), "{saved:?}");
        assert_eq!(device.send_by(&List).len(), 1);
        answer["a"] = json!(1);
        if asked {
            answer["c"] = json!(1);
        }
        theirs(&answer);
        assert_eq!(device.send_by(&List).len(), usize::from(asked), "{first}");
    }
}

/// Two saves in question that ask for the same change to a list, each with a
/// note of its own (git-data-store#108). The person answers the first, and
/// takes the change back, or lets it stand; and may then answer a third, of
/// another note, putting an element in the list. The second is asked about
/// where it would make the change they took back, though the list is then as it
/// was before the first save, and is carried out where they let it stand.
#[test]
fn a_change_to_a_list_that_an_answer_took_back_is_asked_about() {
    let list =
        |a: u32, x: u32, y: u32, z: u32| json!({ "a": a, "notes": { "x": x, "y": y, "z": z } });
    // The first answer's own note: another value, or the one that is there, so
    // that with the change taken back it makes no commit.
    for (a, x) in [(1, 6), (1, 9), (2, 6)] {
        for between in [false, true] {
            let device = Device::new();
            let theirs = |list: &Value| {
                Server::change(&device.server.repo(), &[(LIST, &list_of(list))]);
            };
            let answer = |save: &str, answer: &Value| {
                let (shown, intent) = (device.shown(), |_: &str| answer.to_string());
                let store = device.store();
                let put = store.in_place_of(None, save, Some(&shown), intent, &List);
                put.unwrap();
            };
            theirs(&list(1, 1, 1, 1));
            crate::testing::refresh(&device.store()).unwrap();
            let open = device.shown();
            device.save_by(&List, None, &list(2, 5, 1, 1));
            let mut second = list(2, 1, 7, 1);
            second["d"] = json!(1);
            device.save_by(&List, Some(&open), &second);
            device.save_by(&List, Some(&open), &list(1, 1, 1, 5));
            theirs(&list(1, 9, 8, 8));
            let in_question = device.send_by(&List);
            assert_eq!(in_question.len(), 3, "{in_question:?}");

            let mut there = list(a, x, 8, 8);
            answer(&in_question[0].save, &there);
            if between {
                there["c"] = json!(1);
                there["notes"]["z"] = json!(6);
                answer(&in_question[2].save, &there);
            }
            device.send_by(&List);
            there["notes"]["y"] = json!(1);
            theirs(&there);
            let asked = device.send_by(&List);
            let asked = asked.iter().any(|it| it.save == in_question[1].save);
            assert_eq!(asked, a == 1, "{there}");
            if !asked {
                there["d"] = json!(1);
                there["notes"]["y"] = json!(7);
            }
            let on_the_server = git(&device.server.repo(), &["show", &format!("main:{LIST}")]);
            assert_eq!(on_the_server.trim(), list_of(&there));
        }
    }
}

/// The copy lost and fetched again, and then a save made of something else
/// (git-data-store#108). An earlier one, sent by another commit than the one it
/// arrived as, still stands over the save in question, though the commit noted
/// is not here to say what it wrote. Where each noted is here, one that changes
/// something else is carried out.
#[test]
fn a_save_made_before_the_copy_was_fetched_again_stands_over_one_in_question() {
    for sent_by_another in [true, false] {
        let device = Device::new();
        device.save(None, &asks(5, 1));
        device.theirs(9, 1);
        assert_eq!(device.send().len(), 1);
        if sent_by_another {
            device.save(None, &asks(1, 1));
            device.theirs(9, 2);
        } else {
            device.save(None, &asks(9, 2));
        }
        assert_eq!(device.send().len(), 1);
        std::fs::write(device.here.path().join("copy/HEAD"), "").unwrap();
        crate::testing::refresh(&device.store()).unwrap();
        let notes = if sent_by_another { 1 } else { 9 };
        let kept = device.save(None, &asks(notes, 4));
        assert!(matches!(kept, Saved::Kept { .. }), "{kept:?}");
        if !sent_by_another {
            device.send();
            device.theirs(1, 4);
        }
        for _ in 0..2 {
            assert_eq!(device.send().len(), usize::from(sent_by_another));
            let notes = if sent_by_another { 1 } else { 5 };
            assert_eq!(device.on_the_server(), (json!(notes), json!(4)));
        }
    }
}
