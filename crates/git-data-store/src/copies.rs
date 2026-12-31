// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Where the copy is, and what an app killed part-way leaves beside it or in
//! it.
//!
//! A directory's rename is whole or not made, so the copy in use is always one
//! that was whole when it was put there. These moves are not synced to the
//! disk: a copy that a power cut damaged is fetched again (`GitStore::refresh`),
//! and what was saved here and not sent is in the synced file beside it
//! (`waiting.rs`) before a copy is replaced. A copy started on the device, which
//! has no server, is synced by `GitStore::start` itself.
//!
//! # The rule for what is kept of a copy that is replaced (git-data-store#59)
//!
//! **The latest damaged copy that was replaced is kept, and takes the place of
//! any kept before it.**
//!
//! - **What counts as damaged**: a copy that a fetch into it failed at, and any
//!   other that is not known to be whole (`GitStore::is_whole`). What can't be
//!   told is taken for damage. A whole copy that is replaced is removed: what it
//!   held is on its server, or the person chose to have it replaced.
//! - **What it can lose**: something that only the earlier kept copy held; and on
//!   a failing disk the later copy may hold less than the earlier.
//! - **How**: it is set aside as `replaced-damaged`, and once the new copy is in
//!   place, renamed into `kept-damaged` under a number, one more than the highest
//!   there. The highest is the one kept, and each use removes the others. So one
//!   that can't be moved or removed is in the way of nothing: it stays until it can.
//!   Where `kept-damaged` itself can't be used, the latest stays as
//!   `replaced-damaged`, until it can or another is set aside.
//! - `forget` removes all of them. Nothing else does.
//!
//! `kept_rule_tests.rs` holds this to a second statement of it.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::{fs, io};

use crate::{disk_fails, step};

thread_local! {
    /// The places this thread holds (`Place::enter`), by their lock's
    /// address: so that a call made from within another over the same place,
    /// on the same thread (a callback), can be told, where the lock itself
    /// would wait for ever.
    static HELD: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
}

/// A place held by this thread, until it is dropped.
pub(crate) struct Held<'a> {
    _guard: MutexGuard<'a, ()>,
    key: usize,
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        HELD.with(|held| {
            let mut held = held.borrow_mut();
            if let Some(at) = held.iter().rposition(|key| *key == self.key) {
                held.remove(at);
            }
        });
    }
}

/// A directory of the store's own, holding the copy in use and, for a while,
/// one other: `apart`, being fetched, or one being replaced, `aside` or, where it
/// is damaged, `damaged_aside`. Beside them, the damaged one that was replaced last
/// (`kept`), which nothing reads as the copy; the saves not yet sent
/// (`waiting`); and for a while a pack being written (`packing`).
pub(crate) struct Place {
    pub copy: PathBuf,
    pub apart: PathBuf,
    /// Being replaced, and removed once the new one is in place.
    aside: PathBuf,
    /// Being replaced as it is damaged, and kept once the new one is in place.
    /// The name is all that says so, as nothing is written in the copy.
    damaged_aside: PathBuf,
    /// Holds the damaged copy that is kept, by its number: the rule above.
    kept: PathBuf,
    /// A pack being written, before it is put in the copy (`packing.rs`).
    pub packing: PathBuf,
    pub waiting: PathBuf,
    /// The process's one lock for this directory, whichever store asks.
    lock: Arc<Mutex<()>>,
}

impl Place {
    pub fn new(root: &Path) -> Place {
        static LOCKS: Mutex<BTreeMap<PathBuf, Arc<Mutex<()>>>> = Mutex::new(BTreeMap::new());
        let root = std::path::absolute(root).unwrap_or_else(|_| root.to_path_buf());
        // Two paths can lead to one directory, which only one that is there
        // tells. Where it can't be made, nothing can be kept in it either.
        let _ = fs::create_dir_all(&root);
        let itself = root.canonicalize().unwrap_or_else(|_| root.clone());
        let mut locks = LOCKS.lock().unwrap_or_else(PoisonError::into_inner);
        Place {
            copy: root.join("copy"),
            apart: root.join("candidate"),
            aside: root.join("replaced"),
            damaged_aside: root.join("replaced-damaged"),
            kept: root.join("kept-damaged"),
            packing: root.join("packing"),
            waiting: root.join("waiting.json"),
            lock: locks.entry(itself).or_default().clone(),
        }
    }

    /// Wait for whatever else is using the copy, and have it alone until the
    /// answer is dropped. So what another use would have had open was left by
    /// one that was killed, and is cleared up first. What can't be is logged:
    /// whatever it is in the way of says so.
    pub fn enter(&self) -> Held<'_> {
        let guard = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
        let key = self.key();
        HELD.with(|held| held.borrow_mut().push(key));
        let held = Held { _guard: guard, key };
        if let Err(error) = self.tidy() {
            log::warn!("could not clear up what was left beside the copy: {error}");
        }
        held
    }

    /// Whether this thread holds the place already: a call made from within
    /// another over it, which `enter` would wait on for ever.
    pub fn held_here(&self) -> bool {
        let key = self.key();
        HELD.with(|held| held.borrow().contains(&key))
    }

    fn key(&self) -> usize {
        Arc::as_ptr(&self.lock) as usize
    }

    /// Whether the copy was set aside, to be replaced, and is not back in its
    /// place: `tidy` could not put it back. It is not to be taken for no copy.
    pub fn set_aside(&self) -> io::Result<bool> {
        Ok(self.whereabouts()?.is_some_and(|at| at != self.copy))
    }

    /// Where the copy is, if there is one: in its place, or set aside with none
    /// put there. With two set aside, it is the one in `aside`, as the other was
    /// replaced before it and is only to be put by.
    fn whereabouts(&self) -> io::Result<Option<&Path>> {
        for at in [&self.copy, &self.aside, &self.damaged_aside] {
            if at.try_exists()? {
                return Ok(Some(at));
            }
        }
        Ok(None)
    }

    /// Whether a damaged copy that was replaced is here.
    pub fn keeps_one(&self) -> io::Result<bool> {
        Ok(!self.numbers()?.is_empty() || self.damaged_aside.try_exists()?)
    }

    /// Every step is tried, whatever became of the one before. Where the disk
    /// won't say whether a copy is there, nothing is moved or removed.
    fn tidy(&self) -> io::Result<()> {
        let back = (|| match self.whereabouts()? {
            Some(at) if at != self.copy => rename(at, &self.copy),
            _ => Ok(()),
        })();
        let replaced = self.clear_replaced();
        let apart = remove(&self.apart).and(remove(&self.packing));
        let locks = clear_locks(&self.copy);
        let waiting = remove_file(&crate::waiting::beside(&self.waiting));
        back.and(replaced).and(apart).and(locks).and(waiting)
    }

    /// Put the copy fetched apart in the place of the one here, if any. That
    /// one is removed, or, where it is `damaged`, kept: answers whether it is.
    pub fn replace(&self, damaged: bool) -> io::Result<bool> {
        let had = self.copy.exists();
        let damaged = had && damaged;
        let aside = match damaged {
            true => &self.damaged_aside,
            false => &self.aside,
        };
        if had {
            remove(&self.aside)?;
            if damaged {
                self.make_way()?;
            }
            rename(&self.copy, aside)?;
            step("replace: set aside");
        }
        if let Err(error) = rename(&self.apart, &self.copy) {
            if had {
                rename(aside, &self.copy)?;
            }
            return Err(error);
        }
        step("replace: renamed");
        // The new one is in place, whatever becomes of the old.
        if let Err(error) = self.clear_replaced() {
            log::warn!("could not clear up after a copy was replaced; the next use will: {error}");
        }
        Ok(damaged)
    }

    /// Before the damaged copy in place is set aside, have none be where it goes.
    /// An earlier one there is put by, or, where it can't be, removed: with a copy in
    /// place, it is neither the copy nor to be put back as it, and the one in place is
    /// to be kept instead of it. An error where it can't be removed either.
    fn make_way(&self) -> io::Result<()> {
        let Err(error) = self.put_by() else {
            return Ok(());
        };
        log::warn!("a damaged copy can't be put by, and is to go for a later one: {error}");
        // Renamed first, so that one that is held stays whole.
        rename(&self.damaged_aside, &self.aside)?;
        remove(&self.aside)
    }

    /// With a copy in place, remove the one that it took the place of, or keep
    /// that one if it is damaged. And remove any kept but the latest.
    fn clear_replaced(&self) -> io::Result<()> {
        let mut cleared = match self.copy.try_exists()? {
            true => remove(&self.aside).and(self.put_by()),
            false => Ok(()),
        };
        for number in self.numbers()?.iter().rev().skip(1) {
            log::warn!("a damaged copy kept earlier is to go, as a later one is kept");
            cleared = cleared.and(remove(&self.kept.join(number.to_string())));
        }
        cleared
    }

    /// Put the damaged copy that was set aside, if one is, where it is kept.
    fn put_by(&self) -> io::Result<()> {
        if !self.damaged_aside.try_exists()? {
            return Ok(());
        }
        if !self.kept.try_exists()? {
            disk_fails(&self.kept, false)?;
            fs::create_dir(&self.kept)?;
        }
        let number = self.numbers()?.last().map_or(1, |last| last + 1);
        rename(&self.damaged_aside, &self.kept.join(number.to_string()))?;
        step("replace: put by");
        Ok(())
    }

    /// The numbers of the damaged copies in `kept`, the latest last.
    fn numbers(&self) -> io::Result<Vec<u32>> {
        let entries = match fs::read_dir(&self.kept) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            entries => entries?,
        };
        let mut numbers = Vec::new();
        for entry in entries {
            numbers.extend(
                entry?
                    .file_name()
                    .to_str()
                    .and_then(|name| name.parse::<u32>().ok()),
            );
        }
        numbers.sort_unstable();
        Ok(numbers)
    }

    /// Remove the copy, with the saves waiting in it, and every damaged one.
    /// Where one set aside can't be removed, nothing else is, as with no copy in
    /// place it would be put back as the copy. What is kept goes before the copy, so
    /// that a kill leaves none of it with no copy there to say that signing out is to
    /// be done again. One that can't be removed is in the way of nothing: the copy goes
    /// all the same, and the error is answered.
    pub fn forget(&self) -> io::Result<()> {
        remove(&self.apart)?;
        let at = self.whereabouts()?;
        for aside in [&self.aside, &self.damaged_aside] {
            if at != Some(aside) {
                remove(aside)?;
            }
        }
        let kept = remove(&self.kept);
        self.forget_the_copy(at).and(kept)
    }

    /// The copy, which is `at` this, and the saves waiting in it go together, or
    /// neither does: they are not dropped where the copy can't be, nor left to be
    /// taken for the next copy's. (Killed between the two, or where the copy can't
    /// be put back either, they are left, and the next `forget` drops them.) The
    /// copy is renamed first, so that one only part removed is never taken for it.
    fn forget_the_copy(&self, at: Option<&Path>) -> io::Result<()> {
        if let Some(at) = at {
            rename(at, &self.apart)?;
        }
        if let Err(error) = remove_file(&self.waiting) {
            if let Some(at) = at {
                rename(&self.apart, at)?;
            }
            return Err(error);
        }
        remove(&self.apart)
    }
}

/// Rename a directory, whole or not at all.
fn rename(from: &Path, to: &Path) -> io::Result<()> {
    disk_fails(from, false)?;
    fs::rename(from, to)
}

/// Remove a file, if it is there.
fn remove_file(file: &Path) -> io::Result<()> {
    disk_fails(file, false)?;
    match fs::remove_file(file) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Remove a directory and all under it, if it is there.
pub(crate) fn remove(directory: &Path) -> io::Result<()> {
    disk_fails(directory, true)?;
    match fs::remove_dir_all(directory) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Remove git's `.lock` files: with one there, git refuses to write what it is
/// the lock of. Its objects have none.
fn clear_locks(directory: &Path) -> io::Result<()> {
    if !directory.exists() {
        return Ok(());
    }
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            if entry.file_name() != "objects" {
                clear_locks(&path)?;
            }
        } else if path
            .extension()
            .is_some_and(|extension| extension == "lock")
        {
            fs::remove_file(&path)?;
        }
    }
    Ok(())
}
