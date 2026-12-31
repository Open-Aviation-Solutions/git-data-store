// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The rule for what is kept of a copy that is replaced (`copies.rs`), held to a
//! second statement of it, over every short run of calls, with each rename and
//! removal failing, or the app killed at it, with one directory held for good, and
//! with `kept-damaged` of no use:
//!
//! - **Two copies are never lost, but to a sign-out: the one in use, and of all
//!   the damaged ones that another took the place of, the last.** Each is whole.
//! - Any other goes, and is only ever here while something is in the way of that.
//! - A replacing is told as made just where it was, and one directory that is
//!   held refuses it only where it is in the way today: the copy, the one fetched,
//!   or one still being replaced. Never one that is kept.
//!   Nor is it refused for a `kept-damaged` that can't be made, listed or written
//!   into. Only there may the last damaged one go before the next is set aside.
//! - The saves waiting are never dropped while the copy they wait in is here.
//! - A sign-out that is killed leaves the copy in use, or no copy at all.
//!
//! The copies are made up: each is a number.

use std::collections::BTreeSet;
use std::fs::{self, Permissions};
use std::os::unix::fs::{symlink, PermissionsExt};

use tempfile::{tempdir, TempDir};

use crate::copies::Place;
use crate::testing::{hold, on_a_disk, Disk};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Call {
    /// Another copy takes the place of the one here, which is damaged or not; or
    /// is the first.
    Replace { damaged: bool },
    /// The next use, which clears up.
    Use,
    /// Signing out.
    Forget,
}

const DAMAGED: Call = Call::Replace { damaged: true };
const WHOLE: Call = Call::Replace { damaged: false };
const CALLS: [Call; 4] = [DAMAGED, WHOLE, Call::Use, Call::Forget];

/// What a call came to.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Came {
    Done,
    Failed,
    Killed,
}

/// Every directory that one can hold, but `packing`.
const HELD: [&str; 6] = [
    "copy",
    "candidate",
    "replaced",
    "replaced-damaged",
    "kept-damaged/1",
    "kept-damaged/2",
];

/// Why `kept-damaged` is of no use.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Spoilt {
    /// It can't be made: a link that leads nowhere is there.
    LeadsNowhere,
    /// It can't be listed: a file is there.
    IsAFile,
    /// It can't be written into (but by root).
    ReadOnly,
}

struct World {
    root: TempDir,
    place: Place,
    /// How many copies were made: each has the next number.
    made: u32,
    /// The copy in use, and the last damaged one that another took the place of.
    in_use: Option<u32>,
    last: Option<u32>,
    /// Those that a sign-out didn't get to the end of removing.
    in_part: BTreeSet<u32>,
    held: Option<&'static str>,
    spoilt: Option<Spoilt>,
}

/// A copy found on the disk.
#[derive(Debug)]
struct Found {
    at: String,
    number: u32,
    is_whole: bool,
}

impl World {
    /// With a copy in use, after these calls.
    fn after(calls: &[Call]) -> World {
        let root = tempdir().unwrap();
        let mut world = World {
            place: Place::new(root.path()),
            root,
            made: 0,
            in_use: None,
            last: None,
            in_part: BTreeSet::new(),
            held: None,
            spoilt: None,
        };
        for call in [WHOLE].iter().chain(calls) {
            let came = world.make(*call);
            assert_eq!(came, Came::Done);
            world.check(*call, came, &format!("{calls:?}"));
        }
        world
    }

    fn holds(&mut self, held: Option<&'static str>) {
        self.held = held;
        hold(held.map(|held| self.root.path().join(held)));
    }

    /// Have `kept-damaged`, which is not there yet, be of no use for this reason.
    fn spoil(&mut self, spoilt: Spoilt) {
        self.spoilt = Some(spoilt);
        let kept = self.root.path().join("kept-damaged");
        match spoilt {
            Spoilt::LeadsNowhere => symlink(self.root.path().join("nowhere"), kept).unwrap(),
            Spoilt::IsAFile => fs::write(kept, "").unwrap(),
            Spoilt::ReadOnly => {
                fs::create_dir(&kept).unwrap();
                fs::set_permissions(kept, Permissions::from_mode(0o555)).unwrap();
            }
        }
    }

    /// And of use again, if a sign-out has not removed what was in the way.
    fn mend(&mut self) {
        let kept = self.root.path().join("kept-damaged");
        if self.spoilt.take().is_some() && kept.symlink_metadata().is_ok() {
            match kept.is_dir() {
                true => fs::set_permissions(kept, Permissions::from_mode(0o755)).unwrap(),
                false => fs::remove_file(kept).unwrap(),
            }
        }
    }

    fn make(&mut self, call: Call) -> Came {
        let _held = self.place.enter();
        let done = match call {
            Call::Replace { damaged } => {
                // As each call that fetches does first (`what_is_here`).
                if self.place.set_aside().unwrap() {
                    return Came::Failed;
                }
                self.made += 1;
                fs::create_dir_all(&self.place.apart).unwrap();
                for file in ["HEAD", "number"] {
                    fs::write(self.place.apart.join(file), self.made.to_string()).unwrap();
                }
                fs::write(&self.place.waiting, "").unwrap();
                let told = self.place.replace(damaged);
                if let Ok(told) = told {
                    assert_eq!(told, damaged && self.in_use.is_some());
                }
                told.is_ok()
            }
            Call::Use => true,
            Call::Forget => self.place.forget().is_ok(),
        };
        match done {
            true => Came::Done,
            false => Came::Failed,
        }
    }

    /// The same, on a disk that does this after so many renames and removals:
    /// and whether it came to that.
    fn make_on(&mut self, call: Call, does: Disk, after: usize) -> (Came, bool) {
        let (came, reached) = on_a_disk(does, after, || self.make(call));
        (came.unwrap_or(Came::Killed), reached)
    }

    /// The copy in use and the last damaged one, once this call is done.
    fn once_done(&self, call: Call) -> (Option<u32>, Option<u32>) {
        match call {
            Call::Replace { damaged } => {
                let last = self.in_use.filter(|_| damaged).or(self.last);
                (Some(self.made), last)
            }
            Call::Use => (self.in_use, self.last),
            Call::Forget => (None, None),
        }
    }

    fn found(&self) -> Vec<Found> {
        let mut found = Vec::new();
        let mut look = vec![self.root.path().to_path_buf()];
        while let Some(directory) = look.pop() {
            for entry in fs::read_dir(directory).unwrap() {
                let path = entry.unwrap().path();
                if path.join("number").exists() {
                    let number = fs::read_to_string(path.join("number")).unwrap();
                    let at = path.strip_prefix(self.root.path()).unwrap();
                    found.push(Found {
                        at: at.to_str().unwrap().to_string(),
                        number: number.parse().unwrap(),
                        is_whole: path.join("HEAD").exists(),
                    });
                } else if path.is_dir() {
                    look.push(path);
                }
            }
        }
        found
    }

    /// That what is here is by the rule, whatever the call came to, once the next
    /// use has cleared up; and note what is here.
    fn check(&mut self, call: Call, came: Came, named: &str) {
        drop(self.place.enter());
        let found = self.found();
        let named = format!("{named}: {came:?}, {found:?}");
        let (undone, done) = ((self.in_use, self.last), self.once_done(call));
        let is_here = |number: Option<u32>| {
            number.is_none_or(|number| {
                let is_it = |one: &Found| {
                    let is_whole = one.is_whole || self.in_part.contains(&number);
                    one.number == number && is_whole && one.at != "candidate"
                };
                found.iter().any(is_it)
            })
        };
        let in_its_place = found.iter().find(|one| one.at == "copy");
        let is_waiting = self.place.waiting.exists();

        if call == Call::Forget {
            // Each is gone, or was here before.
            let copy = in_its_place.map(|one| one.number);
            let copy = copy.or(undone.0.filter(|_| self.place.set_aside().unwrap()));
            assert!(copy.is_none() || copy == undone.0, "{named}");
            assert!(is_here(copy), "{named}");
            assert!(copy.is_none() || is_waiting, "{named}");
            let kept = found.iter().filter(|one| Some(one.number) != copy);
            let kept = kept.filter(|one| one.at.contains("damaged"));
            let kept: Vec<u32> = kept.map(|one| one.number).collect();
            if came == Came::Killed && undone.0.is_some() && self.spoilt.is_none() {
                assert!(copy.is_some() || found.is_empty(), "{named}");
            }
            if came == Came::Done {
                assert!(found.is_empty() && !is_waiting, "{named}");
                assert!(!self.place.keeps_one().unwrap(), "{named}");
            }
            (self.in_use, self.last) = (copy, kept.iter().max().copied());
            self.in_part.extend(kept);
            return;
        }

        let mut is = match came {
            Came::Done => done,
            Came::Failed => undone,
            // One or the other: done, if the copy in use is another.
            Came::Killed => match in_its_place.map(|one| one.number) {
                now if now != undone.0 && now == done.0 => done,
                _ => undone,
            },
        };
        if self.spoilt.is_some() && call == DAMAGED && came != Came::Done && !is_here(is.1) {
            is.1 = None;
        }
        assert!(is_here(is.0) && is_here(is.1), "{named}");
        match in_its_place {
            Some(one) => assert_eq!(Some(one.number), is.0, "{named}"),
            // Said not to be there, where it can't be put back.
            None => assert_eq!(self.place.set_aside().unwrap(), is.0.is_some(), "{named}"),
        }
        assert!(is.0.is_none() || is_waiting, "{named}");
        // One that can't be listed is an error.
        let keeps_one = match self.spoilt {
            Some(_) => self.place.keeps_one().unwrap_or(is.1.is_some()),
            None => self.place.keeps_one().unwrap(),
        };
        assert!(is.1.is_none() || keeps_one, "{named}");
        if self.held.is_none() {
            let here = found.iter().map(|one| one.number).collect::<Vec<_>>();
            let both = [is.0, is.1].into_iter().flatten();
            assert_eq!(BTreeSet::from_iter(here), both.collect(), "{named}");
            assert_eq!(keeps_one, is.1.is_some(), "{named}");
        }
        if let (Call::Replace { .. }, Some(held), Came::Failed) = (call, self.held, came) {
            assert!(!held.starts_with("kept-damaged"), "{named}");
        }
        (self.in_use, self.last) = is;
    }

    /// And that a use, a damaged copy replaced and a sign-out are then by the rule,
    /// with nothing in the way.
    fn goes_on(&mut self, named: &str) {
        self.holds(None);
        self.mend();
        for call in [Call::Use, DAMAGED, Call::Forget] {
            let came = self.make(call);
            assert_eq!(came, Came::Done, "{named}, then {call:?}");
            self.check(call, came, &format!("{named}, then {call:?}"));
        }
    }
}

/// Every run of up to so many calls.
fn runs(length: usize) -> Vec<Vec<Call>> {
    let mut runs = vec![Vec::new()];
    let mut from = 0;
    for _ in 0..length {
        let to = runs.len();
        for run in from..to {
            for call in CALLS {
                runs.push([runs[run].clone(), vec![call]].concat());
            }
        }
        from = to;
    }
    runs
}

/// Have `then` done for each point that the call comes to a fault at.
fn at_each_fault(mut then: impl FnMut(Disk, usize) -> bool) {
    for does in [Disk::Killed, Disk::Fails, Disk::FailsFromThen] {
        let mut after = 0;
        while then(does, after) {
            after += 1;
        }
    }
}

#[test]
fn over_every_short_run_the_copy_in_use_and_the_last_damaged_one_are_never_lost() {
    let mut count = 0;
    for run in runs(2) {
        for call in CALLS {
            at_each_fault(|does, point| {
                let named = format!("{run:?}, {call:?}, {does:?} after {point}");
                let mut world = World::after(&run);
                let (came, reached) = world.make_on(call, does, point);
                world.check(call, came, &named);
                world.goes_on(&named);
                count += 1;
                reached
            });
        }
    }
    assert!(count > 1000, "{count}");
}

/// And where the disk went on failing from some point of a replacing, so that
/// what is left of it is not cleared up, and then fails in the call after it, or
/// has one directory held in it.
#[test]
fn nor_where_the_disk_fails_in_one_call_after_another() {
    let mut count = 0;
    for run in runs(1) {
        for first in [DAMAGED, WHOLE] {
            let mut point = 0;
            // What came of the first is noted, and nothing cleared up.
            let begun = |point| {
                let mut world = World::after(&run);
                let (came, reached) = world.make_on(first, Disk::FailsFromThen, point);
                if came == Came::Done {
                    (world.in_use, world.last) = world.once_done(first);
                }
                (world, reached)
            };
            while begun(point).1 {
                for call in CALLS {
                    at_each_fault(|does, after| {
                        let named =
                            format!("{run:?}, {first:?} {point}, {call:?}, {does:?} after {after}");
                        let mut world = begun(point).0;
                        let (came, reached) = world.make_on(call, does, after);
                        world.check(call, came, &named);
                        world.goes_on(&named);
                        count += 1;
                        reached
                    });
                    for held in HELD {
                        let named = format!("{run:?}, {first:?} {point}, {held} held, {call:?}");
                        let mut world = begun(point).0;
                        world.holds(Some(held));
                        let came = world.make(call);
                        world.check(call, came, &named);
                        world.goes_on(&named);
                        count += 1;
                    }
                }
                point += 1;
            }
        }
    }
    assert!(count > 1000, "{count}");
}

/// And with one directory held for good, from any point of a run.
#[test]
fn nor_where_one_directory_is_held_for_good() {
    for held in HELD {
        for run in runs(3) {
            for from in 0..run.len() {
                let mut world = World::after(&run[..from]);
                world.holds(Some(held));
                for call in &run[from..] {
                    let came = world.make(*call);
                    let named = format!("{run:?}, {held} held from {from}, {call:?}");
                    world.check(*call, came, &named);
                }
                world.goes_on(&format!("{run:?}, {held} held from {from}, let go"));
            }
        }
    }
}

/// And with `kept-damaged` of no use: each copy is replaced all the same, unless
/// something else fails too.
#[test]
fn nor_where_kept_damaged_is_of_no_use() {
    for spoilt in [Spoilt::LeadsNowhere, Spoilt::IsAFile, Spoilt::ReadOnly] {
        let after = |run: &[Call]| {
            let mut world = World::after(&[]);
            world.spoil(spoilt);
            for call in run {
                let named = format!("{spoilt:?}, {run:?}, {call:?}");
                let came = world.make(*call);
                assert!(came == Came::Done || *call == Call::Forget, "{named}");
                world.check(*call, came, &named);
            }
            world
        };
        for run in runs(3) {
            after(&run).goes_on(&format!("{spoilt:?}, {run:?}, of use again"));
        }
        for run in runs(2) {
            for call in CALLS {
                at_each_fault(|does, point| {
                    let named = format!("{spoilt:?}, {run:?}, {call:?}, {does:?} after {point}");
                    let mut world = after(&run);
                    let (came, reached) = world.make_on(call, does, point);
                    world.check(call, came, &named);
                    world.goes_on(&named);
                    reached
                });
            }
        }
    }
}

/// One told as kept that is still to be put where it is kept, as that failed:
/// it stays the last though the copy was set aside after it, which is put back;
/// and that it fails once more refuses no later one.
#[test]
fn one_still_to_be_put_by_is_neither_taken_for_the_copy_nor_in_the_way() {
    let still_to_be = |in_use_at: &str| {
        let world = World::after(&[DAMAGED]);
        let at = |name: &str| world.root.path().join(name);
        fs::rename(at("kept-damaged/1"), at("replaced-damaged")).unwrap();
        fs::rename(at("copy"), at(in_use_at)).unwrap();
        world
    };
    let mut world = still_to_be("replaced");
    let came = world.make(Call::Use);
    world.check(Call::Use, came, "both set aside");
    for after in 0..2 {
        let mut world = still_to_be("copy");
        let (came, reached) = world.make_on(DAMAGED, Disk::Fails, after);
        assert_eq!((came, reached), (Came::Done, true), "{after}");
        world.check(DAMAGED, came, "fails once more");
    }
}
