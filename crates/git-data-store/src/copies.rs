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
//! **One damaged copy is kept, the first; it gives way to the next only once the
//! copy in use has each file in it too, or where it is another repository's.**
//!
//! - **What counts as damaged**: a copy that a fetch into it failed at, and any
//!   other that is not known to be whole (`GitStore::is_whole`). What can't be
//!   told is taken for damage. A whole copy that is replaced is removed: what it
//!   held is on its server, or the person chose to have it replaced.
//! - **Which stays, when there are two** (`earlier_stays`): the earlier, while it
//!   holds a file, of any commit, that the new copy doesn't, or may; the later is
//!   then removed. Otherwise the later, and the earlier is removed. An earlier
//!   one whose address is another repository's than the new copy's is always the
//!   one removed, or it would outrank every one of this repository's for good.
//!   One with no address, or none that can be read, is taken for this
//!   repository's: that is mostly what was damaged in it, and it may be all that
//!   holds a save, or records that were only ever on this device.
//! - Files count, and neither commits nor directories: a save sent over another
//!   device's change is another commit, of other directories, with the same
//!   files. So one that only deletes or moves files counts for nothing here.
//! - **What the caller is told** (`replace`): whether the damaged one is kept, as
//!   was decided once, before anything was moved. From then on its name says it,
//!   and nothing decides again: `replaced-damaged` is to be kept (`put_by`), and
//!   `replaced` to be removed.
//! - `forget` removes it. Nothing else does.
//!
//! `kept_rule_tests.rs` holds this to a second statement of it.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::{fs, io};

use crate::{disk_fails, repository, step};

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
    /// Being replaced, and removed once the new one is in place: a whole one, or
    /// a damaged one that gives way to the one kept.
    aside: PathBuf,
    /// Being replaced as it is damaged, and kept once the new one is in place.
    /// The name is all that says so, as nothing is written in the copy.
    damaged_aside: PathBuf,
    /// The damaged copy that was replaced and is kept, one at a time.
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
        // First, as `put_by` leaves one to be removed in `aside`.
        let damaged = (|| match (self.damaged_aside.try_exists()?, self.copy.try_exists()?) {
            (true, true) => self.put_by(),
            // With both here, the copy is the one in `aside`, set aside later:
            // this one was told as kept, and is still to be put by.
            (true, false) if self.aside.try_exists()? => Ok(()),
            (true, false) => rename(&self.damaged_aside, &self.copy),
            (false, _) => Ok(()),
        })();
        let aside = (|| match (self.aside.try_exists()?, self.copy.try_exists()?) {
            (true, true) => remove(&self.aside),
            (true, false) => rename(&self.aside, &self.copy),
            (false, _) => Ok(()),
        })();
        let apart = remove(&self.apart).and(remove(&self.packing));
        let locks = clear_locks(&self.copy);
        let waiting = remove_file(&crate::waiting::beside(&self.waiting));
        damaged.and(aside).and(apart).and(locks).and(waiting)
    }

    /// Put the copy fetched apart in the place of the one here, if any. That
    /// one is removed, or, where it is `damaged`, kept by the rule above: answers
    /// whether it is, and None where nothing damaged was replaced. Only renames
    /// keep it, which need no room.
    pub fn replace(&self, damaged: bool) -> io::Result<Option<bool>> {
        let had = self.copy.exists();
        let damaged = had && damaged;
        let keeps = damaged && !self.earlier_stays()?;
        let aside = match keeps {
            true => &self.damaged_aside,
            false => &self.aside,
        };
        if had {
            remove(&self.aside)?;
            // Never over one told as kept and not yet put by: that fails.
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
        let old = match keeps {
            true => self.put_by(),
            false => remove(&self.aside),
        };
        if let Err(error) = old {
            log::warn!("could not clear up after a copy was replaced; the next use will: {error}");
        }
        Ok(damaged.then_some(keeps))
    }

    /// Whether the damaged copy kept earlier stays, and the one about to be
    /// replaced by the copy fetched apart is not kept: the rule above.
    fn earlier_stays(&self) -> io::Result<bool> {
        Ok(self.kept.try_exists()?
            && !repository::is_of_another(&self.kept, &self.apart)
            && repository::holds_more(&self.kept, &self.apart))
    }

    /// Put the damaged copy that is to be kept where it is kept, in the place of
    /// an earlier one. That is renamed before it is removed, so that one part
    /// removed is never taken for the one kept.
    fn put_by(&self) -> io::Result<()> {
        remove(&self.aside)?;
        if self.kept.try_exists()? {
            rename(&self.kept, &self.aside)?;
            step("keep: earlier one set aside");
        }
        rename(&self.damaged_aside, &self.kept)?;
        step("keep: one to go");
        remove(&self.aside)
    }

    /// Remove the copy, with the saves waiting in it, and the damaged one kept.
    /// Each is tried, whatever became of the one before, and the first error is
    /// answered. Stopped part-way, it is to be made again: the one kept may be
    /// left in part.
    pub fn forget(&self) -> io::Result<()> {
        let kept = remove(&self.kept);
        let [aside, damaged_aside] = [&self.aside, &self.damaged_aside].map(|one| {
            remove(one).inspect_err(|_| {
                // Left there with no copy, it would be put back as the copy.
                let _ = rename(one, &self.kept);
            })
        });
        let copy = remove(&self.apart).and_then(|()| self.forget_the_copy());
        kept.and(aside).and(damaged_aside).and(copy)
    }

    /// The copy and the saves waiting in it go together, or neither does: they
    /// are not dropped where the copy can't be, nor left to be taken for the
    /// next copy's. (Killed between the two, or where the copy can't be put back
    /// either, they are left, and the next `forget` drops them.) The copy is
    /// renamed first, so that one only part removed is never taken for the copy.
    fn forget_the_copy(&self) -> io::Result<()> {
        let had = self.copy.try_exists()?;
        if had {
            rename(&self.copy, &self.apart)?;
        }
        if let Err(error) = remove_file(&self.waiting) {
            if had {
                rename(&self.apart, &self.copy)?;
            }
            return Err(error);
        }
        remove(&self.apart)
    }
}

/// Rename a directory, whole or not at all.
fn rename(from: &Path, to: &Path) -> io::Result<()> {
    disk_fails(None)?;
    fs::rename(from, to)
}

/// Remove a file, if it is there.
fn remove_file(file: &Path) -> io::Result<()> {
    disk_fails(None)?;
    match fs::remove_file(file) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Remove a directory and all under it, if it is there.
pub(crate) fn remove(directory: &Path) -> io::Result<()> {
    disk_fails(Some(directory))?;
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
