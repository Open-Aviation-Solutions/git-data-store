// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What a save adds to git's storage: the files it writes, the directories that
//! change, and a commit of them, on no branch.

use std::collections::btree_map::Entry;
use std::collections::BTreeMap;

use gix_hash::ObjectId;
use gix_object::tree::{self, EntryKind};
use gix_object::{Commit, Kind, Tree, WriteTo};
use gix_validate::path::component;

use crate::files::is_file;
use crate::pack::Made;
use crate::repository::Repository;
use crate::{Changeset, Error, Result, Settings, StoredFile};

/// What becomes of one name in a directory.
enum Change<'a> {
    Write(&'a str),
    Delete,
    Within(Changes<'a>),
}

type Changes<'a> = BTreeMap<&'a str, Change<'a>>;

/// Why a commit was not made: what it was asked to hold is refused, or the
/// copy or the disk failed. Only the first is the save's own, for a person to
/// be asked about (git-data-store#13).
pub(crate) enum Failed {
    Refused(String),
    Error(Error),
}

impl From<Error> for Failed {
    fn from(error: Error) -> Self {
        Failed::Error(error)
    }
}

type Refusable<T> = std::result::Result<T, Failed>;

fn refused(path: &str, why: &str) -> Failed {
    Failed::Refused(format!("{path:?} {why}"))
}

/// The changeset by directory, each path known to be one a file can have.
fn by_directory(changeset: &Changeset) -> Refusable<Changes<'_>> {
    let mut changes = Changes::new();
    let writes = changeset.writes.iter();
    let writes = writes.map(|StoredFile { path, text }| (path, Change::Write(text)));
    let deletes = changeset.deletes.iter().map(|path| (path, Change::Delete));
    for (path, change) in writes.chain(deletes) {
        let mut directory = &mut changes;
        let (above, name) = path.rsplit_once('/').unwrap_or(("", path));
        for part in above.split('/').filter(|_| !above.is_empty()) {
            is_a_name(path, part)?;
            let within = directory
                .entry(part)
                .or_insert_with(|| Change::Within(Changes::new()));
            let Change::Within(within) = within else {
                return Err(refused(path, "is beneath a file"));
            };
            directory = within;
        }
        is_a_name(path, name)?;
        match directory.entry(name) {
            Entry::Occupied(there) if matches!(there.get(), Change::Within(_)) => {
                return Err(refused(path, "is a directory"));
            }
            // The last that is said of it holds.
            Entry::Occupied(mut there) => {
                there.insert(change);
            }
            Entry::Vacant(there) => {
                there.insert(change);
            }
        }
    }
    Ok(changes)
}

/// Not `..`, git's own directory by any of its names, nor nothing. A name that
/// Windows would not take is one: there are no plain files here, and a record
/// made elsewhere can have it.
fn is_a_name(path: &str, part: &str) -> Refusable<()> {
    let options = component::Options {
        protect_windows: false,
        ..Default::default()
    };
    match component(part.into(), None, options) {
        Ok(_) => Ok(()),
        Err(_) => Err(refused(path, "is not a stored file's path")),
    }
}

/// A save in the making: what it has put in git's storage so far.
struct Save<'a> {
    repo: &'a Repository,
    made: Vec<Made>,
}

impl Save<'_> {
    fn make(
        &mut self,
        kind: Kind,
        data: Vec<u8>,
        replaces: Option<(ObjectId, Vec<u8>)>,
    ) -> Result<ObjectId> {
        let id = self.repo.write(kind, &data)?;
        self.send(id, kind, data, replaces);
        Ok(id)
    }

    /// Have an object that is here sent.
    fn send(
        &mut self,
        id: ObjectId,
        kind: Kind,
        data: Vec<u8>,
        replaces: Option<(ObjectId, Vec<u8>)>,
    ) {
        // Two files can hold the same, and it is sent once.
        if !self.made.iter().any(|made| made.id == id) {
            self.made.push(Made {
                id,
                kind,
                data,
                replaces,
            });
        }
    }

    /// An object that is here, for how another differs from it.
    fn old(&self, id: ObjectId, kind: Kind) -> Result<(ObjectId, Vec<u8>)> {
        let mut data = Vec::new();
        self.repo.read(id, kind, &mut data)?;
        Ok((id, data))
    }

    /// Make a directory as it is once changed. None if nothing is left in it,
    /// as git holds no empty directories.
    fn directory(
        &mut self,
        at: &str,
        old: Option<ObjectId>,
        changes: Changes,
    ) -> Refusable<Option<ObjectId>> {
        let mut entries: Vec<tree::Entry> = match old {
            Some(old) => self.repo.tree(old)?.collect(),
            None => Vec::new(),
        };
        for (name, change) in changes {
            let path = format!("{at}{name}");
            let place = entries.iter().position(|entry| entry.filename == name);
            let there = place.map(|place| (entries[place].mode, entries[place].oid));
            let now = match (change, there) {
                (Change::Write(_), Some((mode, _))) if !mode.is_blob_or_symlink() => {
                    return Err(refused(&path, "is a directory"));
                }
                (Change::Write(text), there) => {
                    let old = there.filter(|(mode, _)| is_file(*mode));
                    let old = old.map(|(_, id)| self.old(id, Kind::Blob)).transpose()?;
                    let text = text.as_bytes().to_vec();
                    Some((EntryKind::Blob, self.make(Kind::Blob, text, old)?))
                }
                (Change::Delete, Some((mode, _))) if is_file(mode) => None,
                (Change::Delete, _) => return Err(refused(&path, "is not a stored file")),
                (Change::Within(_), Some((mode, _))) if !mode.is_tree() => {
                    return Err(refused(&path, "is not a directory"));
                }
                (Change::Within(changes), there) => self
                    .directory(&format!("{path}/"), there.map(|(_, id)| id), changes)?
                    .map(|id| (EntryKind::Tree, id)),
            };
            if let Some(place) = place {
                entries.remove(place);
            }
            if let Some((kind, oid)) = now {
                entries.push(tree::Entry {
                    mode: kind.into(),
                    filename: name.into(),
                    oid,
                });
            }
        }
        if entries.is_empty() && !at.is_empty() {
            return Ok(None);
        }
        entries.sort();
        let old = old.map(|old| self.old(old, Kind::Tree)).transpose()?;
        let data = written(&Tree { entries })?;
        Ok(self.make(Kind::Tree, data, old).map(Some)?)
    }
}

fn written(object: &impl WriteTo) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    object.write_to(&mut data)?;
    Ok(data)
}

/// Make the commit in git's storage, where nothing shows it, and have the disk
/// hold it all. Answers its id, and what was made for it. `times` are when it
/// is authored, which for a save replayed is when it was first saved, and
/// when it is committed. With no `base`, it is the first commit of a copy
/// started on the device.
pub(crate) fn commit(
    repo: &Repository,
    base: Option<ObjectId>,
    changeset: &Changeset,
    message: &str,
    settings: &Settings,
    times: (gix_date::Time, gix_date::Time),
) -> Result<(ObjectId, Vec<Made>)> {
    match commit_or_refused(repo, base, changeset, message, settings, times)? {
        Ok(made) => Ok(made),
        Err(why) => Err(Error::Other(why)),
    }
}

/// The same, with why it was refused apart from a failure of the copy or the
/// disk, which is the error.
pub(crate) fn commit_or_refused(
    repo: &Repository,
    base: Option<ObjectId>,
    changeset: &Changeset,
    message: &str,
    settings: &Settings,
    times: (gix_date::Time, gix_date::Time),
) -> Result<std::result::Result<(ObjectId, Vec<Made>), String>> {
    match make_commit(repo, base, changeset, message, settings, times) {
        Ok(made) => Ok(Ok(made)),
        Err(Failed::Refused(why)) => Ok(Err(why)),
        Err(Failed::Error(error)) => Err(error),
    }
}

fn make_commit(
    repo: &Repository,
    base: Option<ObjectId>,
    changeset: &Changeset,
    message: &str,
    settings: &Settings,
    times: (gix_date::Time, gix_date::Time),
) -> Refusable<(ObjectId, Vec<Made>)> {
    let committer = author(settings, times.1)?;
    let author = author(settings, times.0)?;
    if message.contains('\0') {
        return Err(Failed::Refused(
            "the commit's message holds a NUL".to_string(),
        ));
    }
    let tree = match base {
        Some(base) => {
            let (tree, behind, _) = repo.commit(base)?;
            // Nothing here needs what is behind the last commit. But a copy
            // that lacks it is damaged, and the server may yet send what
            // changes it.
            for commit in behind {
                repo.commit(commit)?;
            }
            Some(tree)
        }
        None => None,
    };
    let mut save = Save {
        repo,
        made: Vec::new(),
    };
    let tree = save.directory("", tree, by_directory(changeset)?)?;
    let commit = written(&Commit {
        tree: tree.expect("the top directory, which is kept when empty"),
        parents: base.into_iter().collect(),
        author,
        committer,
        encoding: None,
        message: tidied(message).into(),
        extra_headers: Vec::new(),
    })?;
    let unwritten = |error: Error| {
        log::warn!("the save's commit could not be written: {error}");
        let why = "the save could not be written here".to_string();
        match error {
            Error::Disk(_) => Error::Disk(why),
            _ => Error::Other(why),
        }
    };
    let id = save.make(Kind::Commit, commit, None).map_err(unwritten)?;
    repo.sync(save.made.iter().map(|made| made.id))?;
    Ok((id, save.made))
}

/// What a server lacks of commits made here, each on the one before and the
/// first on one it has: each commit, and every directory and file that it
/// changed, with what each takes the place of, for a thin pack.
pub(crate) fn sent_with(repo: &Repository, commits: &[ObjectId]) -> Result<Vec<Made>> {
    let mut save = Save {
        repo,
        made: Vec::new(),
    };
    for &id in commits {
        let (tree, parents, _) = repo.commit(id)?;
        let before = parents.first().map(|parent| repo.commit(*parent));
        let before = before.transpose()?.map(|(tree, ..)| tree);
        save.changed(tree, before)?;
        let mut data = Vec::new();
        repo.read(id, Kind::Commit, &mut data)?;
        save.send(id, Kind::Commit, data, None);
    }
    Ok(save.made)
}

impl Save<'_> {
    /// A directory that a commit has, and what in it differs from the one in
    /// the commit before.
    fn changed(&mut self, tree: ObjectId, before: Option<ObjectId>) -> Result<()> {
        if Some(tree) == before {
            return Ok(());
        }
        let old: Vec<tree::Entry> = match before {
            Some(before) => self.repo.tree(before)?.collect(),
            None => Vec::new(),
        };
        for entry in self.repo.tree(tree)? {
            let there = old.iter().find(|old| old.filename == entry.filename);
            if there.is_some_and(|there| there.oid == entry.oid) {
                continue;
            }
            let there = there.map(|there| (there.mode, there.oid));
            if entry.mode.is_tree() {
                let there = there.filter(|(mode, _)| mode.is_tree());
                self.changed(entry.oid, there.map(|(_, id)| id))?;
            } else if entry.mode.is_blob_or_symlink() {
                let there = there.filter(|(mode, _)| mode.is_blob_or_symlink());
                let old = there.map(|(_, id)| self.old(id, Kind::Blob)).transpose()?;
                let mut data = Vec::new();
                self.repo.read(entry.oid, Kind::Blob, &mut data)?;
                self.send(entry.oid, Kind::Blob, data, old);
            }
        }
        let old = before
            .map(|before| self.old(before, Kind::Tree))
            .transpose()?;
        let mut data = Vec::new();
        self.repo.read(tree, Kind::Tree, &mut data)?;
        self.send(tree, Kind::Tree, data, old);
        Ok(())
    }
}

fn author(settings: &Settings, time: gix_date::Time) -> Refusable<gix_actor::Signature> {
    let part = |what: &str, text: &str| match text.trim() {
        "" => Err(Failed::Refused(format!(
            "the commits' author has no {what}"
        ))),
        text if text.contains(['<', '>', '\n', '\0']) => Err(Failed::Refused(format!(
            "the commits' author has a {what} that git can't hold"
        ))),
        text => Ok(text.into()),
    };
    Ok(gix_actor::Signature {
        name: part("name", &settings.author_name)?,
        email: part("address", &settings.author_email)?,
        time,
    })
}

/// A message as git keeps one: no space at the end of a line, no more than one
/// empty line together, none at either end, and an end to the last line.
fn tidied(message: &str) -> String {
    let mut tidied = String::new();
    let mut gap = false;
    for line in message.lines().map(str::trim_end) {
        if line.is_empty() {
            gap = !tidied.is_empty();
            continue;
        }
        if std::mem::take(&mut gap) {
            tidied.push('\n');
        }
        tidied.push_str(line);
        tidied.push('\n');
    }
    tidied
}
