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
//! (`waiting.rs`) before a copy is replaced. A damaged one that is replaced is
//! kept beside the new one (`Place::replace`, git-data-store#59). A copy started
//! on the device, which has no server, is synced by `GitStore::start` itself.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::{fs, io};

use crate::{repository, step};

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
/// is damaged, `damaged_aside`. Beside them, a damaged one that was replaced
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
    /// The damaged copy that was replaced and is kept, one at a time (`keep`).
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
        let aside = self.aside.try_exists()? || self.damaged_aside.try_exists()?;
        Ok(aside && !self.copy.try_exists()?)
    }

    /// Whether a damaged copy that was replaced is here.
    pub fn keeps_one(&self) -> io::Result<bool> {
        Ok(self.kept.try_exists()? || self.damaged_aside.try_exists()?)
    }

    /// Every step is tried, whatever became of the one before. Where the disk
    /// won't say whether a copy is there, nothing is moved or removed.
    fn tidy(&self) -> io::Result<()> {
        // First, as `keep` leaves one to be removed in `aside`.
        let damaged = (|| match (self.damaged_aside.try_exists()?, self.copy.try_exists()?) {
            (true, true) => self.keep().map(drop),
            (true, false) => fs::rename(&self.damaged_aside, &self.copy),
            (false, _) => Ok(()),
        })();
        let aside = (|| match (self.aside.try_exists()?, self.copy.try_exists()?) {
            (true, true) => remove(&self.aside),
            (true, false) => fs::rename(&self.aside, &self.copy),
            (false, _) => Ok(()),
        })();
        let apart = remove(&self.apart).and(remove(&self.packing));
        let locks = clear_locks(&self.copy);
        let waiting = match fs::remove_file(crate::waiting::beside(&self.waiting)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        };
        damaged.and(aside).and(apart).and(locks).and(waiting)
    }

    /// Put the copy fetched apart in the place of the one here, if any. That
    /// one is removed, or, where it is `damaged`, kept: answers whether it was,
    /// and None where nothing damaged was replaced. Only renames keep it, which
    /// need no room.
    pub fn replace(&self, damaged: bool) -> io::Result<Option<bool>> {
        let had = self.copy.exists();
        let aside = match damaged {
            true => &self.damaged_aside,
            false => &self.aside,
        };
        if had {
            remove(&self.aside)?;
            // Never over a damaged one still there: a rename over it fails.
            fs::rename(&self.copy, aside)?;
            step("replace: set aside");
        }
        if let Err(error) = fs::rename(&self.apart, &self.copy) {
            if had {
                fs::rename(aside, &self.copy)?;
            }
            return Err(error);
        }
        step("replace: renamed");
        // The new one is in place, whatever becomes of the old.
        if had && damaged {
            return Ok(Some(self.keep().unwrap_or_else(|error| {
                log::warn!("could not put the damaged copy by; the next use will: {error}");
                true
            })));
        }
        if let Err(error) = remove(&self.aside) {
            log::warn!("could not remove the copy that was replaced: {error}");
        }
        Ok(None)
    }

    /// Keep the damaged copy that the new one, in place, was put in the place
    /// of, and answer whether it is. One is kept at a time: an earlier one stays
    /// while it holds anything that the new copy doesn't, or may
    /// (`holds_more`), and the later one is then removed. The earlier is what
    /// the person was told is kept, and what only the later held is mostly the
    /// saves waiting, which are kept apart from both.
    ///
    /// The one to go is renamed before it is removed, so that one part removed
    /// is never taken for the one kept.
    fn keep(&self) -> io::Result<bool> {
        remove(&self.aside)?;
        let earlier_stays =
            self.kept.try_exists()? && repository::holds_more(&self.kept, &self.copy);
        if earlier_stays {
            fs::rename(&self.damaged_aside, &self.aside)?;
        } else {
            if self.kept.try_exists()? {
                fs::rename(&self.kept, &self.aside)?;
                step("keep: earlier one set aside");
            }
            fs::rename(&self.damaged_aside, &self.kept)?;
        }
        step("keep: one to go");
        if let Err(error) = remove(&self.aside) {
            log::warn!("could not remove a damaged copy; the next use will: {error}");
        }
        Ok(!earlier_stays)
    }

    /// Remove the copy, and the saves waiting in it first, so that none is
    /// ever taken for one of the next copy's. The copy is renamed first, so
    /// that one only part removed is never taken for the copy. The damaged one
    /// kept goes before it, so that none is left once there is no copy.
    pub fn forget(&self) -> io::Result<()> {
        match fs::remove_file(&self.waiting) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        for other in [&self.aside, &self.damaged_aside, &self.kept, &self.apart] {
            remove(other)?;
        }
        if self.copy.exists() {
            fs::rename(&self.copy, &self.apart)?;
        }
        remove(&self.apart)
    }
}

/// Remove a directory and all under it, if it is there.
pub(crate) fn remove(directory: &Path) -> io::Result<()> {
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
