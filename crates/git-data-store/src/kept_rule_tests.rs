// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The rule for what is kept of a copy that is replaced (`copies.rs`), held to a
//! second statement of it: over every short run of what can happen, with each
//! rename and removal failing, or the app killed at it, nothing that only one
//! copy held is gone but as the rule says, and what was told is so.
//!
//! The copies are made up, of a few objects each, and there is no server: what
//! it holds is a set of files.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gix_object::Kind;
use tempfile::{tempdir, TempDir};

use crate::copies::Place;
use crate::repository::Repository;
use crate::testing::{on_a_disk, Disk};

type Files = BTreeSet<u32>;

/// A copy that was made, by its number, which is in it (`number`).
#[derive(Clone, Debug)]
struct Made {
    of: usize,
    /// Its configuration says whose it is.
    has_address: bool,
    files: Files,
}

struct World {
    root: TempDir,
    place: Rc<Place>,
    /// Each copy ever made, and how many files.
    made: Vec<Made>,
    count: u32,
    /// The files on each of two repositories' servers.
    servers: [Files; 2],
    /// What is to be here, as the calls told it: the copy, and the one kept.
    copy: Option<usize>,
    kept: Option<usize>,
}

/// What a call came to.
#[derive(Debug)]
enum Came {
    Told(Option<bool>),
    Failed,
    /// On a disk on which each rename and removal went on failing.
    FailedForGood,
    Killed,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Call {
    /// A new copy takes the place of the one here: damaged, or not; of the same
    /// repository, or of the other.
    Replace {
        damaged: bool,
        other: bool,
    },
    /// The next use, which clears up.
    Use,
    Forget,
}

const CALLS: [Call; 5] = [
    Call::Replace {
        damaged: true,
        other: false,
    },
    Call::Replace {
        damaged: true,
        other: true,
    },
    Call::Replace {
        damaged: false,
        other: true,
    },
    Call::Use,
    Call::Forget,
];

const DAMAGED: Call = CALLS[0];

#[derive(Clone, Copy, Debug)]
enum Event {
    Saved,
    /// By commits of its own, as over another device's change.
    Sent,
    AddressLost,
    Called(Call),
}

const EVENTS: [Event; 6] = [
    Event::Saved,
    Event::Sent,
    Event::AddressLost,
    Event::Called(CALLS[0]),
    Event::Called(CALLS[1]),
    Event::Called(CALLS[2]),
];

type Stored = (PathBuf, Vec<u8>);

thread_local! {
    /// What each object written is in git's storage: its path there, and bytes.
    static STORED: RefCell<BTreeMap<(Kind, u32), Stored>> = RefCell::default();
}

/// Put an object of one number in a copy's storage: written once, as that is
/// most of what this takes, and copied after that.
fn write(copy: &Path, kind: Kind, number: u32) {
    STORED.with(|stored| {
        let mut stored = stored.borrow_mut();
        let (path, bytes) = stored.entry((kind, number)).or_insert_with(|| {
            let repo = Repository::open(copy).unwrap();
            let id = repo.write(kind, &number.to_le_bytes()).unwrap();
            let path = repo.loose().object_path(&id);
            let bytes = fs::read(&path).unwrap();
            (path.strip_prefix(copy).unwrap().to_path_buf(), bytes)
        });
        let path = copy.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        if !path.exists() {
            fs::write(path, bytes).unwrap();
        }
    });
}

impl World {
    fn new() -> World {
        let root = tempdir().unwrap();
        let mut world = World {
            place: Rc::new(Place::new(root.path())),
            root,
            made: Vec::new(),
            count: 1,
            servers: [Files::from([0]), Files::from([1])],
            copy: None,
            kept: None,
        };
        world.fetch(0);
        world.place.replace(false).unwrap();
        fs::write(&world.place.waiting, "").unwrap();
        world.copy = Some(0);
        world
    }

    /// Fetch a repository's copy apart: its files, and a commit and a directory
    /// that no other copy has.
    fn fetch(&mut self, of: usize) {
        let url = format!("https://made-up.invalid/{of}.git");
        let apart = &self.place.apart;
        Repository::init(apart, Some(&url)).unwrap();
        let files = self.servers[of].clone();
        for file in &files {
            write(apart, Kind::Blob, *file);
        }
        let number = self.made.len();
        for kind in [Kind::Commit, Kind::Tree] {
            write(apart, kind, number as u32);
        }
        fs::write(apart.join("number"), number.to_string()).unwrap();
        self.made.push(Made {
            of,
            has_address: true,
            files,
        });
    }

    fn here(&self) -> &Made {
        &self.made[self.copy.unwrap()]
    }

    /// All that the rule can go by: of the copy here and the one kept, whether it
    /// says whose it is, and whether that is the same; and which of these two, and
    /// of the servers, hold some file together that the others don't.
    fn state(&self) -> (Vec<(bool, bool)>, BTreeSet<Vec<bool>>) {
        let of = self.here().of;
        let copies = || [self.copy, self.kept].into_iter().flatten();
        let whose = copies().map(|copy| &self.made[copy]);
        let whose = whose.map(|made| (made.has_address, made.of == of));
        let files = 0..=self.count;
        let held = files.map(|file| {
            let copies = copies().map(|copy| &self.made[copy].files);
            let servers = [&self.servers[of], &self.servers[1 - of]];
            let held = copies.chain(servers).map(|held| held.contains(&file));
            held.collect()
        });
        (whose.collect(), held.collect())
    }

    fn happens(&mut self, event: Event) {
        let copy = self.copy.unwrap();
        match event {
            Event::Saved => {
                self.count += 1;
                write(&self.place.copy, Kind::Blob, self.count);
                self.made[copy].files.insert(self.count);
            }
            Event::Sent => {
                let Made { of, files, .. } = self.here().clone();
                self.servers[of].extend(files);
            }
            Event::AddressLost => {
                fs::write(self.place.copy.join("config"), "").unwrap();
                self.made[copy].has_address = false;
            }
            Event::Called(call) => {
                let came = self.make(call);
                self.check(call, came, &format!("{event:?}"));
            }
        }
    }

    fn make(&mut self, call: Call) -> Came {
        let place = self.place.clone();
        let answer = match call {
            Call::Replace { damaged, other } => {
                let of = self.here().of;
                let _held = place.enter();
                // As each call that fetches does first (`what_is_here`).
                if place.set_aside().unwrap() {
                    return Came::Failed;
                }
                self.fetch(if other { 1 - of } else { of });
                self.place.replace(damaged)
            }
            Call::Use => {
                drop(self.place.enter());
                Ok(None)
            }
            Call::Forget => {
                let _held = place.enter();
                self.place.forget().map(|()| None)
            }
        };
        answer.map_or(Came::Failed, Came::Told)
    }

    /// The same, on a disk that does this after so many renames and removals:
    /// and whether it came to that.
    fn make_on(&mut self, call: Call, does: Disk, after: usize) -> (Came, bool) {
        let (came, reached) = on_a_disk(does, after, || self.make(call));
        let came = match came {
            Some(Came::Failed) if does == Disk::FailsFromThen => Came::FailedForGood,
            came => came.unwrap_or(Came::Killed),
        };
        (came, reached)
    }

    /// The rule, said again: whether the copy here is kept, once the last one
    /// made takes its place.
    fn is_kept(&self) -> bool {
        let new = self.made.last().unwrap();
        self.kept.is_none_or(|earlier| {
            let earlier = &self.made[earlier];
            let is_anothers = earlier.has_address && earlier.of != new.of;
            is_anothers || earlier.files.is_subset(&new.files)
        })
    }

    /// That what is here is what the call told, or where it failed or was
    /// killed, what may be; and so that nothing is lost but by the rule.
    fn check(&mut self, call: Call, came: Came, named: &str) {
        let (before, kept_before) = (self.copy, self.kept);
        // What is told is told before anything is cleared up.
        if let (Call::Replace { damaged, .. }, Came::Told(told)) = (call, &came) {
            assert_eq!(*told, damaged.then(|| self.is_kept()), "{named}");
        }
        drop(self.place.enter());
        let there = self.there(call == Call::Forget, named);
        let is_waiting = self.place.waiting.exists();
        let [copy, kept] = ["copy", "kept-damaged"].map(|name| there.get(name).copied());
        assert_eq!(there.len(), copy.iter().len() + kept.iter().len());

        match call {
            Call::Forget => {
                assert!(copy.is_none() || copy == before, "{named}");
                match came {
                    Came::Told(_) => assert!(there.is_empty() && !is_waiting, "{named}"),
                    Came::Failed => assert_eq!(copy.is_some(), is_waiting, "{named}"),
                    // What waits is never dropped while the copy is here.
                    _ => assert!(copy.is_none() || is_waiting, "{named}"),
                }
                self.copy = copy;
                self.kept = kept;
                return;
            }
            Call::Use => assert_eq!((copy, kept), (before, kept_before), "{named}"),
            Call::Replace { damaged, .. } => {
                let new = Some(self.made.len() - 1);
                let done = match damaged && self.is_kept() {
                    true => (new, before),
                    false => (new, kept_before),
                };
                let undone = (before, kept_before);
                let is = (copy, kept);
                match came {
                    Came::Told(_) => assert_eq!(is, done, "{named}"),
                    Came::Failed | Came::FailedForGood => assert_eq!(is, undone, "{named}"),
                    Came::Killed => assert!(is == done || is == undone, "{named}: {is:?}"),
                }
                self.loses_nothing_else(damaged, is, undone, named);
            }
        }
        assert!(is_waiting, "{named}");
        (self.copy, self.kept) = (copy, kept);
    }

    /// Of the files that were here and are nowhere now, each was in a whole copy
    /// that was replaced; in the later of two damaged ones, where the earlier is
    /// of this repository, or doesn't say, and is here with a file that the new
    /// copy lacks; or in the earlier, where that was another repository's.
    fn loses_nothing_else(
        &self,
        damaged: bool,
        (copy, kept): (Option<usize>, Option<usize>),
        (was, earlier): (Option<usize>, Option<usize>),
        named: &str,
    ) {
        let holds = |copy: Option<usize>| copy.map(|copy| &self.made[copy].files);
        let new = &self.made[copy.unwrap()];
        for gone in [was, earlier].into_iter().flatten() {
            if [copy, kept].contains(&Some(gone)) {
                continue;
            }
            let lost = self.made[gone].files.iter().any(|file| {
                let is_here = [holds(copy), holds(kept)];
                !is_here
                    .into_iter()
                    .flatten()
                    .any(|held| held.contains(file))
            });
            if !lost || (Some(gone) == was && !damaged) {
                continue;
            }
            if Some(gone) == was {
                let earlier = &self.made[earlier.unwrap()];
                assert!(!earlier.has_address || earlier.of == new.of, "{named}");
                assert!(!earlier.files.is_subset(&new.files), "{named}");
                assert_eq!(holds(kept), Some(&earlier.files), "{named}");
            } else {
                let gone = &self.made[gone];
                assert!(gone.has_address && gone.of != new.of, "{named}");
            }
        }
    }

    /// The copy in each directory, each whole; but one kept that was being
    /// `forgotten` may be there in part.
    fn there(&self, forgotten: bool, named: &str) -> BTreeMap<String, usize> {
        let mut there = BTreeMap::new();
        for entry in fs::read_dir(self.root.path()).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_file() {
                continue;
            }
            let name = entry.file_name().into_string().unwrap();
            let is_whole = entry.path().join("HEAD").exists();
            let may_be_part = forgotten && name == "kept-damaged";
            assert!(is_whole || may_be_part, "{named}: {name}");
            let number = fs::read_to_string(entry.path().join("number")).unwrap();
            there.insert(name, number.parse().unwrap());
        }
        there
    }
}

/// Every run of up to so many events, but those after which things are as they
/// are after an earlier one.
fn runs(length: usize) -> Vec<Vec<Event>> {
    let mut runs = vec![Vec::new()];
    let mut seen = BTreeSet::from([World::new().state()]);
    let mut from = 0;
    for _ in 0..length {
        let to = runs.len();
        for run in from..to {
            for event in EVENTS {
                let mut longer: Vec<Event> = runs[run].clone();
                longer.push(event);
                if seen.insert(after(&longer).state()) {
                    runs.push(longer);
                }
            }
        }
        from = to;
    }
    runs
}

fn after(run: &[Event]) -> World {
    let mut world = World::new();
    run.iter().for_each(|event| world.happens(*event));
    world
}

const FAULTS: [Disk; 3] = [Disk::Killed, Disk::Fails, Disk::FailsFromThen];

/// Have `then` done for each point that the call comes to a fault at.
fn at_each_fault(mut then: impl FnMut(Disk, usize) -> bool) {
    for does in FAULTS {
        let mut after = 0;
        while then(does, after) {
            after += 1;
        }
    }
}

/// And that one more copy that is damaged is then replaced by the rule.
fn goes_on(world: &mut World, call: Call, named: &str) {
    if world.copy.is_some() && call != Call::Forget {
        let came = world.make(DAMAGED);
        assert!(matches!(came, Came::Told(Some(_))), "{named}: {came:?}");
        world.check(DAMAGED, came, &format!("{named}, then replaced"));
    }
}

#[test]
fn over_every_short_run_only_what_the_rule_says_is_lost_and_what_is_told_is_so() {
    let mut count = 0;
    for run in runs(3) {
        for call in CALLS {
            at_each_fault(|does, point| {
                let named = format!("{run:?}, {call:?}, {does:?} after {point}");
                let mut world = after(&run);
                let (came, reached) = world.make_on(call, does, point);
                world.check(call, came, &named);
                goes_on(&mut world, call, &named);
                count += 1;
                reached
            });
        }
    }
    assert!(count > 1000);
}

/// And where the disk went on failing from some point of one replacing, so that
/// what is left of it is not cleared up, and then fails in the call after it.
#[test]
fn nor_is_more_lost_where_the_disk_fails_in_one_call_after_another() {
    let mut count = 0;
    let runs = [
        vec![],
        vec![Event::Called(DAMAGED)],
        vec![Event::Saved, Event::Called(DAMAGED)],
    ];
    for run in runs {
        let mut first = 0;
        while on_a_failing_disk(&mut after(&run), first) {
            for call in [DAMAGED, Call::Forget] {
                at_each_fault(|does, point| {
                    let named = format!("{run:?}, {first}, {call:?}, {does:?} after {point}");
                    let mut world = after(&run);
                    on_a_failing_disk(&mut world, first);
                    // A copy that could not be put back, and then is only part
                    // forgotten, is put back in part: known, and left.
                    if call == Call::Forget && world.place.set_aside().unwrap() {
                        return false;
                    }
                    let (came, reached) = world.make_on(call, does, point);
                    world.check(call, came, &named);
                    goes_on(&mut world, call, &named);
                    count += 1;
                    reached
                });
            }
            first += 1;
        }
    }
    assert!(count > 500);
}

/// One told as kept that could not be put by yet, and the copy set aside after it
/// and not put back: the copy comes back, and the other is kept.
#[test]
fn a_copy_set_aside_beside_one_still_to_be_put_by_is_put_back() {
    let mut world = after(&[Event::Saved, Event::Called(DAMAGED)]);
    for (from, to) in [("kept-damaged", "replaced-damaged"), ("copy", "replaced")] {
        fs::rename(world.root.path().join(from), world.root.path().join(to)).unwrap();
    }
    drop(world.place.enter());
    world.check(Call::Use, Came::Told(None), "both set aside");
}

/// A damaged copy is replaced, on a disk that fails from some point on, and
/// what was told is noted, with nothing cleared up: whether it came to that.
fn on_a_failing_disk(world: &mut World, point: usize) -> bool {
    let (came, reached) = world.make_on(DAMAGED, Disk::FailsFromThen, point);
    if let Came::Told(Some(is_kept)) = came {
        let new = Some(world.made.len() - 1);
        let old = std::mem::replace(&mut world.copy, new);
        if is_kept {
            world.kept = old;
        }
    }
    reached
}
