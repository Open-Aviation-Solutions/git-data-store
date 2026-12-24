// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use gix_hash::ObjectId;
use gix_object::tree::EntryMode;
use gix_object::Kind;

use crate::repository::Repository;
use crate::{pattern_matches, pattern_prefix, Changeset, Error, Result, StoredFile};

/// The stored files of one copy, to be read and not changed: those of the
/// commit its branch is at, or of one commit (`GitStore::files_at`), straight
/// from git's storage.
pub struct Files {
    copy: PathBuf,
    /// The commit read, or none for the one the branch is at.
    commit: Option<ObjectId>,
    /// What a changeset would write over them, by path, or none where it would
    /// delete the file (`with`).
    over: BTreeMap<String, Option<String>>,
}

impl Files {
    pub(crate) fn new(copy: &Path) -> Files {
        Files {
            copy: copy.to_path_buf(),
            commit: None,
            over: BTreeMap::new(),
        }
    }

    /// The same copy's files at one commit, known to be here.
    pub(crate) fn at(&self, commit: ObjectId) -> Files {
        Files {
            copy: self.copy.clone(),
            commit: Some(commit),
            over: BTreeMap::new(),
        }
    }

    /// These as a changeset would leave them, which is written nowhere.
    pub(crate) fn with(&self, changeset: &Changeset) -> Files {
        let writes = changeset.writes.iter();
        let writes = writes.map(|file| (file.path.clone(), Some(file.text.clone())));
        let deletes = changeset.deletes.iter().map(|path| (path.clone(), None));
        Files {
            copy: self.copy.clone(),
            commit: self.commit,
            over: writes.chain(deletes).collect(),
        }
    }

    /// The files matching a pattern, with their text, by path. None where there
    /// is no copy.
    pub fn read(&self, pattern: &str) -> Result<Vec<StoredFile>> {
        match self.open()? {
            Some((repo, commit)) => {
                let mut found = read(&repo, commit, pattern)?;
                found.retain(|file| !self.over.contains_key(&file.path));
                found.extend(self.written(pattern));
                found.sort_by(|one, other| one.path.cmp(&other.path));
                Ok(found)
            }
            None => Ok(Vec::new()),
        }
    }

    /// The files matching a pattern that are written over these.
    fn written<'a>(&'a self, pattern: &'a str) -> impl Iterator<Item = StoredFile> + 'a {
        let written = self.over.iter().filter_map(|(path, text)| {
            let (path, text) = (path.clone(), text.clone()?);
            Some(StoredFile { path, text })
        });
        written.filter(move |file| pattern_matches(pattern, &file.path))
    }

    /// The paths matching a pattern, in order; no file is read.
    pub fn list(&self, pattern: &str) -> Result<Vec<String>> {
        let Some((repo, commit)) = self.open()? else {
            return Ok(Vec::new());
        };
        let found = find(&repo, commit, pattern)?.into_iter();
        let found = found.map(|(path, _)| path);
        let mut found: Vec<_> = found.filter(|it| !self.over.contains_key(it)).collect();
        found.extend(self.written(pattern).map(|file| file.path));
        found.sort();
        Ok(found)
    }

    /// Which version of the files these are, for display: the last commit's
    /// short id and subject.
    pub fn version(&self) -> Result<String> {
        let (repo, commit) = self
            .open()?
            .ok_or_else(|| Error::Other("there is no copy here".to_string()))?;
        let (_, _, message) = repo.commit(commit)?;
        let subject = message.lines().next().unwrap_or_default();
        Ok(format!("commit {:.7}: {subject}", commit.to_string()))
    }

    /// The full id of the commit these are. For the branch's files, it is
    /// worked out when asked, as each read is, so it can be newer than an
    /// earlier read. For `GitStore::files_at`'s `Files` it is always the
    /// commit they are fixed to, which is what to read a save from.
    pub fn commit(&self) -> Result<String> {
        let (_, commit) = self
            .open()?
            .ok_or_else(|| Error::Other("there is no copy here".to_string()))?;
        Ok(commit.to_string())
    }

    /// Whether this is a usable copy: one on a branch with a commit that can
    /// be read.
    pub(crate) fn exists(&self) -> bool {
        self.usable().unwrap_or(false)
    }

    /// The same, but an error where the system fails to say (`Error::Disk`):
    /// not where there is no copy, its branch is at none, or it is damaged
    /// (`Error::Damaged`).
    pub(crate) fn usable(&self) -> Result<bool> {
        Ok(self.reading()? == Reading::Usable)
    }

    /// Whether this copy can be read, is at no commit, or is damaged; an error
    /// where the system fails to say (`Error::Disk`).
    pub(crate) fn reading(&self) -> Result<Reading> {
        let read = self.open().and_then(|opened| {
            let Some((repo, commit)) = opened else {
                return Ok(Reading::AtNone);
            };
            let (tree, ..) = repo.commit(commit)?;
            repo.tree(tree).map(|_| Reading::Usable)
        });
        match read {
            Err(Error::Damaged(_)) => Ok(Reading::Damaged),
            read => read,
        }
    }

    /// The copy and the commit read, if there is one: the one named, or the
    /// one its branch is at.
    fn open(&self) -> Result<Option<(Repository, ObjectId)>> {
        if !self.copy.try_exists()? {
            return Ok(None);
        }
        let repo = Repository::open(&self.copy)?;
        let commit = match self.commit {
            Some(commit) => Some(commit),
            None => repo.at(&repo.branch()?)?,
        };
        Ok(commit.map(|commit| (repo, commit)))
    }
}

/// What a read of a copy's branch finds (`Files::reading`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reading {
    /// On a branch at a commit whose files can be read.
    Usable,
    /// No copy, or its branch at no commit: none there, or `HEAD` on a branch
    /// that is not there.
    AtNone,
    /// Damaged: `HEAD` on no branch, or the commit or its files can't be read.
    Damaged,
}

/// A commit's files matching a pattern, with their text, by path.
pub(crate) fn read(repo: &Repository, commit: ObjectId, pattern: &str) -> Result<Vec<StoredFile>> {
    let mut data = Vec::new();
    find(repo, commit, pattern)?
        .into_iter()
        .map(|(path, id)| {
            let text = repo.read(id, Kind::Blob, &mut data)?;
            let text = String::from_utf8_lossy(text).into_owned();
            Ok(StoredFile { path, text })
        })
        .collect()
}

/// The id of what a commit holds at one path, if it holds a stored file
/// there: two commits with the same file at a path hold the same id.
pub(crate) fn file_at(repo: &Repository, commit: ObjectId, path: &str) -> Result<Option<ObjectId>> {
    let (mut tree, ..) = repo.commit(commit)?;
    let mut parts = path.split('/').peekable();
    while let Some(part) = parts.next() {
        let Some(entry) = repo.tree(tree)?.find(|entry| entry.filename == part) else {
            return Ok(None);
        };
        if parts.peek().is_none() {
            return Ok(is_file(entry.mode).then_some(entry.oid));
        }
        if !entry.mode.is_tree() {
            return Ok(None);
        }
        tree = entry.oid;
    }
    Ok(None)
}

/// Whether it is an ordinary file. The repository can also hold links and
/// other repositories (submodules), which are no stored files.
pub(crate) fn is_file(mode: EntryMode) -> bool {
    mode.is_blob()
}

fn find(repo: &Repository, commit: ObjectId, pattern: &str) -> Result<Vec<(String, ObjectId)>> {
    let mut found = Vec::new();
    let (tree, ..) = repo.commit(commit)?;
    walk(repo, tree, "", pattern, &mut found)?;
    found.sort();
    Ok(found)
}

fn walk(
    repo: &Repository,
    tree: ObjectId,
    directory: &str,
    pattern: &str,
    found: &mut Vec<(String, ObjectId)>,
) -> Result<()> {
    let prefix = pattern_prefix(pattern);
    for entry in repo.tree(tree)? {
        let name = String::from_utf8_lossy(&entry.filename);
        let path = format!("{directory}{name}");
        if is_file(entry.mode) {
            if pattern_matches(pattern, &path) {
                found.push((path, entry.oid));
            }
        } else if entry.mode.is_tree()
            // Towards the pattern's directory, or within it.
            && (prefix.starts_with(&path) || path.starts_with(&prefix))
        {
            walk(repo, entry.oid, &format!("{path}/"), pattern, found)?;
        }
    }
    Ok(())
}
