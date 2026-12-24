// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! An older value of a person's never replaces a newer one unless they were
//! asked about it (git-data-store#89), where one save is of two
//! files: made-up records, over a git server the test starts, with the store
//! opened anew for every call.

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
        let put = self.store().put(None, &asked.to_string(), read_at, &Joined);
        put.unwrap().saved
    }

    fn send(&self) -> Vec<InQuestion> {
        let replayed = self.store().replay_apart(MAY_WRITE, REPLAY_ROUNDS, &Joined);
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
