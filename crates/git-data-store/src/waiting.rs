// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The saves kept here and not yet on the server, and when the server was last
//! reached: a file of the store's own beside the copy, `waiting.json`. What
//! each save did is the application's, as text that is kept and not read.
//!
//! It is replaced whole (written beside, synced, renamed, and its directory
//! synced), so a kill leaves the old or the new. A change to it and to the
//! copy's refs is first written here as a journal entry, which
//! `GitStore::saves` finishes or undoes at the next use.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::repository::sync;
use crate::{Error, Result};

/// The version of the file this writes. One with a later version, written by a
/// later store, is refused and never written over; an earlier one is read
/// through its migration here (`from_version_1`), and written as this.
const VERSION: u32 = 2;

/// The file, as it is kept.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Record {
    pub version: u32,
    /// Whose repository's saves these are: the settings' address. A file of
    /// another's is read as none.
    pub repository: String,
    /// When the server's branch was last fetched, in seconds since 1970.
    pub fetched: Option<i64>,
    /// When the server last held every save made here, as far as is known.
    pub backed_up: Option<i64>,
    /// In the order they are replayed (`Waiting::saves`).
    pub saves: Vec<Entry>,
    /// A push that a send made, or may have made, and nothing has yet said
    /// what became of: until something does, `start_again` could hand back
    /// saves the server has, or will have. Left out when there is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unconfirmed: Option<Unconfirmed>,
    /// A write of the file and the copy's refs under way: the saves above
    /// are as it leaves them. Left out when there is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub journal: Option<Journal>,
}

/// A push not known to have been taken or not: the server's branch is moved
/// from `base` to `tip`, and from `base` alone, as it is never forced. So it
/// may land while the server's branch is at `base`, and never once it is
/// elsewhere: at `tip` or past it, it landed, and anywhere else, it never
/// will.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Unconfirmed {
    pub base: String,
    pub tip: String,
}

impl Unconfirmed {
    /// Whether the server's branch, found at `there`, says what became of it.
    pub fn settled_by(&self, there: &str) -> bool {
        there != self.base
    }
}

/// What a write of more than one step is about to do, written with the saves
/// as it leaves them, before it moves anything else.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Journal {
    #[serde(rename = "write")]
    pub writer: Writer,
    /// The commits the branch and `refs/remotes/origin/<branch>` are to be at.
    pub branch: String,
    pub origin: String,
    /// The saves as they were, for a write that is undone if it was not
    /// finished (`keep`, `replace`). Left out for the others.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undo: Option<Vec<Entry>>,
    /// For `replace`: the journal of the copy being replaced, which it was
    /// written over unfinished. Undone, it is the copy's journal again, to be
    /// put right on that copy, which is still in place. Left out when there
    /// is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub carried: Option<Box<Journal>>,
}

/// Which write a journal entry is of, and so how it is put right: `keep` and
/// `replace` are finished if the copy is where they were taking it and undone
/// if not, and the others are finished.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Writer {
    Keep,
    Send,
    StartAgain,
    Refresh,
    Replace,
    /// The saves replayed apart, and the branch moved once to them
    /// (`GitStore::replay_apart`).
    Replay,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Entry {
    /// The store's for it, kept when it is planned again: its first commit's.
    pub id: String,
    /// When it was first saved, as the commit's author date.
    pub saved: Saved,
    /// Its commit here, or none while it is in question or to be tried (to be
    /// planned again, for `GitStore::replay`).
    pub commit: Option<String>,
    /// The commit it was read at: the one the person was shown when they made
    /// it. None for a save kept by version 1, which did not note it: its base
    /// is unknown, and none is worked out for it (decided on git-data-store#10).
    pub read_at: Option<String>,
    /// What it asked: the application's, as it gave it.
    pub intent: String,
    /// Whether it is in question: replayed, it was asked about, so it has no
    /// commit and is not shown. Why is not kept: it is what the application
    /// answers for it when it is replayed again.
    #[serde(default)]
    pub in_question: bool,
    /// For a save in question, the earlier save in question whose first
    /// commit wrote the record it is asked about, by its id, if there is one.
    #[serde(default)]
    pub depends_on: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub(crate) struct Saved {
    pub seconds: i64,
    /// From UTC, in seconds, as git keeps it.
    pub offset: i32,
}

impl From<gix_date::Time> for Saved {
    fn from(time: gix_date::Time) -> Self {
        Saved {
            seconds: time.seconds,
            offset: time.offset,
        }
    }
}

impl From<Saved> for gix_date::Time {
    fn from(saved: Saved) -> Self {
        gix_date::Time::new(saved.seconds, saved.offset)
    }
}

impl Record {
    fn none(repository: &str) -> Record {
        Record {
            version: VERSION,
            repository: repository.to_string(),
            fetched: None,
            backed_up: None,
            saves: Vec::new(),
            unconfirmed: None,
            journal: None,
        }
    }

    /// The file at `path`, as far as it is of this repository. None there,
    /// as with a copy made before the store kept saves, is none waiting. One
    /// of another repository is read as none if nothing waits in it, and
    /// refused if anything does, so that it is never written over.
    pub fn read(path: &Path, repository: &str) -> Result<Record> {
        let text = match fs::read(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Record::none(repository))
            }
            read => read?,
        };
        #[derive(Deserialize)]
        struct Versioned {
            version: u32,
        }
        let unread = |error: serde_json::Error| {
            Error::Other(format!("the saves waiting here can't be read: {error}"))
        };
        let Versioned { version } = serde_json::from_slice(&text).map_err(unread)?;
        if version > VERSION {
            return Err(Error::Other(
                "the saves waiting here were kept by a later version of the app".to_string(),
            ));
        }
        let mut record: serde_json::Value = serde_json::from_slice(&text).map_err(unread)?;
        if version < 2 {
            from_version_1(&mut record);
        }
        let record: Record = serde_json::from_value(record).map_err(unread)?;
        if same_repository(&record.repository, repository) {
            return Ok(Record {
                version: VERSION,
                repository: repository.to_string(),
                ..record
            });
        }
        match record.saves.is_empty() && record.journal.is_none() {
            true => Ok(Record::none(repository)),
            false => Err(Error::Other(format!(
                "saves kept here for another repository, {}, are waiting: name that \
                 repository again to send them (signing out would drop them)",
                record.repository
            ))),
        }
    }

    /// Put right, in the saves, a write that its journal names and a kill or
    /// an error stopped, given the commits the copy's branch and the server's
    /// ref are at (None: not known), and take the journal out. `keep` and
    /// `replace` are finished where they took both, and undone if not: their
    /// saves as they were come back (a `keep` with the branch not known is
    /// taken as finished, so that the save is not lost). The others are
    /// finished, and answered, for the refs they name to be moved. A
    /// `replace` undone puts back the journal it carried, which is then put
    /// right in turn, as the copy is the one that journal was of.
    pub fn settle(&mut self, branch: Option<&str>, origin: Option<&str>) -> Option<Journal> {
        let mut journal = self.journal.take()?;
        let at = |to: &str, at: Option<&str>| at == Some(to);
        let finished = match journal.writer {
            Writer::Keep => branch.is_none() || at(&journal.branch, branch),
            Writer::Replace => at(&journal.branch, branch) && at(&journal.origin, origin),
            Writer::Send | Writer::StartAgain | Writer::Refresh | Writer::Replay => {
                return Some(journal)
            }
        };
        if finished {
            return None;
        }
        self.saves = journal.undo.unwrap_or_default();
        self.journal = journal.carried.take().map(|carried| *carried);
        self.settle(branch, origin)
    }

    /// Replace the file with this, whole, and have the disk hold it.
    pub fn write(&self, path: &Path) -> Result<()> {
        let text =
            serde_json::to_vec_pretty(self).map_err(|error| Error::Other(error.to_string()))?;
        let new = beside(path);
        let mut file = File::create(&new)?;
        file.write_all(&text)?;
        file.sync_all()?;
        fs::rename(&new, path)?;
        match path.parent() {
            Some(directory) => sync(directory),
            None => Ok(()),
        }
    }
}

/// Version 1's file as version 2: each save's `act` is its `intent`, and it
/// has no `read_at`. Each save is migrated, those a journal would put back
/// (`undo`) too, and those of the journal it `carried`.
fn from_version_1(record: &mut serde_json::Value) {
    fn saves(saves: Option<&mut serde_json::Value>) {
        let saves = saves.and_then(serde_json::Value::as_array_mut);
        for save in saves.into_iter().flatten() {
            if let Some(save) = save.as_object_mut() {
                if let Some(act) = save.remove("act") {
                    save.insert("intent".to_string(), act);
                }
            }
        }
    }
    fn journal(entry: Option<&mut serde_json::Value>) {
        if let Some(entry) = entry {
            saves(entry.get_mut("undo"));
            journal(entry.get_mut("carried"));
        }
    }
    saves(record.get_mut("saves"));
    journal(record.get_mut("journal"));
}

/// Whether two addresses are of one repository: the same but for the case of
/// the scheme and the host, a `/` at the end, and `.git` at the end, as GitHub,
/// GitLab and Gitea serve either. The path's case is kept: servers differ.
pub(crate) fn same_repository(one: &str, other: &str) -> bool {
    fn plain(url: &str) -> String {
        let url = url.trim_end_matches('/');
        let url = url.strip_suffix(".git").unwrap_or(url);
        let path = url.find("://").map_or(0, |scheme| {
            let after = scheme + 3;
            url[after..]
                .find('/')
                .map_or(url.len(), |path| after + path)
        });
        format!("{}{}", url[..path].to_ascii_lowercase(), &url[path..])
    }
    plain(one) == plain(other)
}

/// Where the file is written before it takes the place of the one there.
pub(crate) fn beside(path: &Path) -> std::path::PathBuf {
    path.with_extension("json.new")
}

/// Now, in seconds since 1970.
pub(crate) fn now() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |since| since.as_secs() as i64)
}

#[cfg(test)]
mod tests {
    use super::{same_repository, Record};

    /// Every save of version 1 is migrated: those waiting, and those a
    /// journal, or the journal it carried, would put back.
    #[test]
    fn each_save_of_version_1_is_migrated() {
        let save = |act: &str| {
            serde_json::json!({
                "id": act, "saved": { "seconds": 1, "offset": 0 }, "commit": null, "act": act
            })
        };
        let file = serde_json::json!({
            "version": 1, "repository": "https://example.com/data",
            "fetched": null, "backed_up": null, "saves": [save("waiting")],
            "journal": {
                "write": "replace", "branch": "b", "origin": "o", "undo": [save("undone")],
                "carried": { "write": "keep", "branch": "b", "origin": "o",
                             "undo": [save("carried")] }
            }
        });
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("waiting.json");
        std::fs::write(&path, file.to_string()).unwrap();
        let record = Record::read(&path, "https://example.com/data").unwrap();
        assert_eq!(record.version, 2);
        let journal = record.journal.unwrap();
        let carried = journal.carried.unwrap();
        let saves = [record.saves, journal.undo.unwrap(), carried.undo.unwrap()].concat();
        let found: Vec<_> = saves.iter().map(|s| (&*s.intent, &s.read_at)).collect();
        assert_eq!(
            found,
            [("waiting", &None), ("undone", &None), ("carried", &None)]
        );
    }

    #[test]
    fn an_address_with_git_or_a_slash_at_the_end_is_the_same() {
        let url = "https://github.com/Owner/data";
        for same in [
            "https://github.com/Owner/data.git",
            "https://github.com/Owner/data/",
            "HTTPS://GitHub.com/Owner/data.git/",
        ] {
            assert!(same_repository(url, same), "{same}");
        }
        for other in [
            "https://github.com/owner/data",
            "https://github.com/Owner/database",
            "https://gitlab.com/Owner/data",
        ] {
            assert!(!same_repository(url, other), "{other}");
        }
    }
}
