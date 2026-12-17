// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What saves leave loose in the copy, put in a pack now and then, so that the
//! copy stays small (pilot-logbook#412): each save leaves the directories it changed whole,
//! and a pack keeps each as how it differs from the one before it.
//!
//! Nothing is lost at any step: the pack is written apart and synced, put in
//! place, and only then are the loose objects it holds removed. Stopped
//! anywhere, every object is loose, packed, or both, and a pack left apart is
//! removed (`Place::enter`). So it needs no journal.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use gix_hash::ObjectId;
use gix_object::Kind;
use gix_pack::Bundle;
use gix_utils::progress::Discard;

use crate::pack::{self, Own};
use crate::repository::{sync, Repository, SHA1};
use crate::{step, Result};

/// How many loose objects there are before they are packed: about 30 saves
/// of one record each, as measured on pilot-logbook#412.
pub(crate) const LOOSE: usize = 256;

/// The most objects one is read through, as how each differs from the next:
/// git's own default.
const DEEPEST: usize = 50;

/// Pack the copy's loose objects, if there are `at_least` of them (`LOOSE`),
/// by way of `apart`, a directory beside the copy. One that can't be read is
/// left as it is, for what reads it to find.
pub(crate) fn pack_loose(repo: &Repository, apart: &Path, at_least: usize) -> Result<()> {
    let loose = repo.loose();
    let ids: Vec<ObjectId> = loose.iter().filter_map(|id| id.ok()).collect();
    if ids.is_empty() || ids.len() < at_least {
        return Ok(());
    }
    let mut objects = BTreeMap::new();
    for id in ids {
        let mut data = Vec::new();
        let found = loose.try_find(&id, &mut data).ok().flatten();
        let Some(found) = found.filter(|found| found.verify_checksum(&id).is_ok()) else {
            continue;
        };
        objects.insert(id, (found.kind, found.data.to_vec()));
    }

    let order = in_order(repo, &objects);
    let mut written: BTreeMap<ObjectId, (usize, usize)> = BTreeMap::new();
    let mut own = Vec::with_capacity(objects.len());
    for (id, base) in order {
        let (kind, data) = &objects[&id];
        // What one differs from gives it its kind.
        let base = base.filter(|base| objects.get(base).is_some_and(|(of, _)| of == kind));
        let base = base.and_then(|base| written.get(&base).copied());
        let base = base.filter(|(_, depth)| *depth < DEEPEST);
        let depth = base.map_or(0, |(_, depth)| depth + 1);
        written.insert(id, (own.len(), depth));
        own.push(Own {
            kind: *kind,
            data,
            base: base.map(|(at, _)| at),
        });
    }
    let mut bytes = Vec::new();
    pack::write_own(&own, &mut bytes)?;

    crate::copies::remove(apart)?;
    fs::create_dir_all(apart)?;
    let made = Bundle::write_to_directory(
        &mut bytes.as_slice(),
        Some(apart),
        &mut Discard,
        &AtomicBool::new(false),
        None::<gix_odb::Handle>,
        SHA1,
        Default::default(),
    )?;
    let (Some(data), Some(index)) = (made.data_path, made.index_path) else {
        return Err(crate::Error::Other("the pack was not written".to_string()));
    };
    if let Some(keep) = made.keep_path {
        fs::remove_file(keep)?;
    }
    for file in [&data, &index] {
        fs::File::open(file)?.sync_all()?;
    }
    step("pack: written");
    // The pack first: without its index, it is not read.
    for file in [&data, &index] {
        let name = file.file_name().unwrap_or_default();
        fs::rename(file, repo.packs().join(name))?;
    }
    sync(&repo.packs())?;
    step("pack: in place");
    crate::copies::remove(apart)?;
    for id in written.keys() {
        let path = loose.object_path(id);
        fs::remove_file(&path)?;
        step("pack: loose removed");
        // Its directory, once empty, as git does.
        if let Some(directory) = path.parent() {
            let _ = fs::remove_dir(directory);
        }
    }
    Ok(())
}

/// The objects in the order they are packed, each with the one it may be told
/// as how it differs from: in a commit's directories, what was at the same
/// path in the commit before. Commits come after those they were made on, so
/// that one is before it in the pack. Those of no commit come last.
fn in_order(
    repo: &Repository,
    objects: &BTreeMap<ObjectId, (Kind, Vec<u8>)>,
) -> Vec<(ObjectId, Option<ObjectId>)> {
    let commits: Vec<_> = objects
        .iter()
        .filter(|(_, (kind, _))| *kind == Kind::Commit)
        .map(|(id, _)| *id)
        .collect();
    let mut placed = BTreeSet::new();
    let mut order = Vec::new();
    let mut place = |id: ObjectId, base: Option<ObjectId>, order: &mut Vec<_>| {
        if objects.contains_key(&id) && placed.insert(id) {
            order.push((id, base));
        }
    };
    for commit in commits_in_order(repo, &commits) {
        let Ok((tree, parents, _)) = repo.commit(commit) else {
            continue;
        };
        let before = parents.first().and_then(|parent| repo.commit(*parent).ok());
        let before = before.map(|(tree, ..)| tree);
        let mut changed = Vec::new();
        directories(repo, tree, before, &mut changed);
        for (id, base) in changed {
            place(id, base, &mut order);
        }
        place(commit, None, &mut order);
    }
    for id in objects.keys() {
        place(*id, None, &mut order);
    }
    order
}

/// Loose commits, each after the loose ones it was made on.
fn commits_in_order(repo: &Repository, commits: &[ObjectId]) -> Vec<ObjectId> {
    let loose: BTreeSet<_> = commits.iter().copied().collect();
    let mut seen = BTreeSet::new();
    let mut order = Vec::new();
    for &commit in commits {
        // Down to the first not yet seen, then back up.
        let mut line = Vec::new();
        let mut at = Some(commit);
        while let Some(id) = at.filter(|id| loose.contains(id) && seen.insert(*id)) {
            line.push(id);
            at = repo
                .commit(id)
                .ok()
                .and_then(|(_, parents, _)| parents.first().copied());
        }
        order.extend(line.into_iter().rev());
    }
    order
}

/// What in a directory differs from the one before it at its path, within
/// it first, each with what was there before, if it was of the same kind.
fn directories(
    repo: &Repository,
    tree: ObjectId,
    before: Option<ObjectId>,
    changed: &mut Vec<(ObjectId, Option<ObjectId>)>,
) {
    if Some(tree) == before {
        return;
    }
    if let Ok(entries) = repo.tree(tree) {
        let old = before.and_then(|before| repo.tree(before).ok());
        let old: BTreeMap<_, _> = old
            .into_iter()
            .flatten()
            .map(|old| (old.filename, (old.mode.is_tree(), old.oid)))
            .collect();
        for entry in entries {
            let is_tree = entry.mode.is_tree();
            let there = old.get(&entry.filename);
            let there = there.filter(|(was_tree, _)| *was_tree == is_tree);
            let there = there.map(|(_, id)| *id);
            if there == Some(entry.oid) {
                continue;
            }
            match is_tree {
                true => directories(repo, entry.oid, there, changed),
                false => changed.push((entry.oid, there)),
            }
        }
    }
    changed.push((tree, before));
}
