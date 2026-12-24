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

use std::collections::hash_map::RandomState;
use std::fs::{self, File};
use std::hash::BuildHasher;
use std::io::{self, Write};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::repository::sync;
use crate::undoes::field_of;
use crate::{Error, FieldClash, Question, QuestionKind, Result};

/// The version of the file this writes. One with a later version, written by a
/// later store, is refused and never written over; an earlier one is read
/// through its migrations here (`from_version_1`, `from_version_2`), and
/// written as this.
const VERSION: u32 = 3;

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

/// Which write a journal entry is of, and so how it is put right: `keep` (a
/// save put on the tip, and an answer) and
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
    /// A copy started on the device made the repository's once its history
    /// was sent (`GitStore::connect`): its address, then the server's ref.
    Connect,
    /// A repository's copy made one started on the device again
    /// (`GitStore::disconnect`): the server's refs, then its address, then
    /// this file, are removed. Finished only by `disconnect`.
    Disconnect,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Entry {
    /// The store's for it, made when it is first kept (`new_id`) and tied to
    /// no commit, so that it stays the same however often the save is
    /// committed again. A save kept by version 2 keeps the id it had there,
    /// its first commit's (`from_version_2`).
    pub id: String,
    /// When it was first saved, as the commit's author date.
    pub saved: Saved,
    /// Its commit here, or none while it is in question or to be tried.
    pub commit: Option<String>,
    /// Every commit that has carried it, oldest first: its first, then each a
    /// replay or an answer in another's place made of it again. Kept where the
    /// commit is no longer on the branch, or not here at all (after a
    /// `replace`). A save kept by version 2 has its first commit and the one
    /// it has now (`from_version_2`). Came in version 3.
    pub commits: Vec<String>,
    /// For a save kept in place of one in question (an answer), the commits
    /// that carried that one, oldest first: its own `answered`, then its
    /// `commits`. Apart from `commits`, so that the first of those is still
    /// the save's own. None for any other, and for a save kept by version 2,
    /// which did not note them. Came in version 3.
    pub answered: Vec<String>,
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
    /// Whether the commits that carried it, or those of a save it answered,
    /// may not all be noted in `commits` and `answered`: it, or a save it was
    /// kept in place of, was kept by version 2 (`from_version_2`), which did
    /// not note a replay's commits. Which save was read over it then can't be
    /// told, so it holds every save that came to nothing while it is in
    /// question (git-data-store#29). An answer takes it from the save it
    /// answers. False where it is not there.
    #[serde(default)]
    pub not_all_noted: bool,
    /// The answers given while it waited, oldest first: what they wrote, it
    /// is not to change unasked (`undoes`, git-data-store#69). So too a save
    /// that arrived while it waited with no commit, or was made after it and
    /// kept as it was put in question (git-data-store#89). None noted by 0.9.0.
    #[serde(default)]
    pub answers: Vec<Answer>,
    /// For a save in question, each value there that its question showed the
    /// person, as last worked out; and each that a question about an answer to
    /// it did. An answer replaces one of those unasked (`unseen`,
    /// git-data-store#80). Left out of the file where there are none, as by
    /// every version before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asked: Vec<AskedField>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asked_of_answers: Vec<AskedField>,
    /// The commit that the branch was at as a question about an answer last
    /// said that what was changed since isn't known (`unseen::NOT_KNOWN`).
    /// Left out as those are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_known_at: Option<String>,
}

/// A value that a question showed the person as there now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct AskedField {
    /// The record that the question was about (`undoes::record_at`), as its
    /// file may be named by a value of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record: Option<String>,
    /// The field, by the question's name for it.
    pub field: Vec<String>,
    /// What was there: none where nothing was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub now: Option<Value>,
}

impl AskedField {
    pub fn new(record: Option<String>, clash: &FieldClash) -> AskedField {
        AskedField {
            record,
            field: clash.field.clone(),
            now: clash.now.clone(),
        }
    }

    /// Whether it is this field, or a part of it, or has it as a part.
    pub fn is_within(&self, field: &[String]) -> bool {
        self.field.starts_with(field) || field.starts_with(&self.field)
    }

    /// What a question shows: each field it names, or, of a record that is
    /// gone, that it is. One of neither (a caution) shows nothing.
    pub fn of(question: &Question, record: Option<String>) -> Vec<AskedField> {
        if question.fields.is_empty() && question.kind == QuestionKind::Gone {
            return vec![AskedField {
                record,
                field: Vec::new(),
                now: None,
            }];
        }
        let fields = question.fields.iter();
        let shown = fields.map(|clash| AskedField::new(record.clone(), clash));
        shown.collect()
    }
}

/// An answer given in another's place while a save waited, or the saves that
/// arrived then, as noted on that save: those with no answer between them are
/// one note, their commits newest first (`Entry::note_arrival`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Answer {
    /// The commits whose changes the answer settled: those that carried the
    /// save it answered, oldest first, as what it asks may be there already,
    /// and its own, if it made one.
    pub wrote: Vec<String>,
    /// The commit the branch was at once it was given: the answer's own, if
    /// it made one.
    pub at: String,
    /// For a save that was on the branch when it was given, the saves that
    /// put there after it what the answer settled, by their ids: the answer
    /// itself among them, if it made a commit. While all of those are still to
    /// be tried after the save, it comes before the answer, which was given
    /// over it.
    pub after: Vec<String>,
}

impl Answer {
    /// Whether it is of saves that arrived. An answer that took the place of a
    /// save with a commit has that one first, and is at its own; one of a
    /// single commit is alike either way.
    fn is_of_arrivals(&self) -> bool {
        self.after.is_empty() && self.wrote.first() == Some(&self.at)
    }

    /// The commits that it made itself, and not those of the save answered.
    pub fn own(&self) -> &[String] {
        let first = match (self.is_of_arrivals(), self.wrote.last() == Some(&self.at)) {
            (true, _) => 0,
            (_, true) => self.wrote.len() - 1,
            _ => self.wrote.len(),
        };
        &self.wrote[first..]
    }
}

impl Entry {
    /// Every commit that has carried it, or the save it answered, oldest
    /// first.
    pub fn carried(&self) -> Vec<String> {
        [self.answered.as_slice(), &self.commits].concat()
    }

    /// The answers that would be written over by this save where it is tried
    /// before the saves `to_come`.
    pub fn standing(&self, to_come: &[String]) -> Vec<&Answer> {
        let before = |answer: &Answer| {
            !answer.after.is_empty() && answer.after.iter().all(|save| to_come.contains(save))
        };
        let answers = self.answers.iter();
        answers.filter(|answer| !before(answer)).collect()
    }

    /// It is in question no more: kept, or come to nothing.
    pub fn not_in_question(&mut self) {
        (self.in_question, self.depends_on) = (false, None);
        (self.asked, self.asked_of_answers) = (Vec::new(), Vec::new());
        self.not_known_at = None;
    }

    /// Note what a question about an answer to it showed, in place of what an
    /// earlier did of the same fields.
    pub fn note_asked_of_answer(&mut self, shown: Vec<AskedField>) {
        let is_one = |noted: &AskedField| {
            let mut shown = shown.iter();
            shown.any(|one| one.record == noted.record && one.field == noted.field)
        };
        self.asked_of_answers.retain(|noted| !is_one(noted));
        self.asked_of_answers.extend(shown);
    }

    /// Whether a question about it, or about an answer to it, showed anything.
    pub fn was_asked(&self) -> bool {
        !(self.asked.is_empty() && self.asked_of_answers.is_empty())
    }

    /// Whether a question about it, or about an answer to it, showed what is
    /// there now of this field, itself or as a part of another.
    pub fn was_shown(&self, record: Option<&str>, clash: &FieldClash) -> bool {
        // As the file gives it back: null as none, and a number as it is read.
        let kept = |value: Option<&Value>| {
            let value = value.filter(|value| !value.is_null())?.to_string();
            serde_json::from_str::<Value>(&value).ok()
        };
        let now = kept(clash.now.as_ref());
        let mut noted = self.asked.iter().chain(&self.asked_of_answers);
        noted.any(|noted| {
            let within = clash.field.strip_prefix(noted.field.as_slice());
            // That nothing was there showed no part of what is.
            let is_there = |within: &[String]| within.is_empty() || noted.now.is_some();
            let is_now = |within: &[String]| kept(field_of(&noted.now, within)) == now;
            noted.record.as_deref() == record
                && within.is_some_and(|within| is_there(within) && is_now(within))
        })
    }

    /// Note a save that arrived, kept as `commit`: with those that arrived
    /// just before it, if it is so, so that the file grows by no more than an
    /// id for each.
    pub fn note_arrival(&mut self, commit: &str) {
        match self.answers.last_mut() {
            Some(noted) if noted.is_of_arrivals() => {
                noted.wrote.insert(0, commit.to_string());
                noted.at = commit.to_string();
            }
            _ => self.answers.push(Answer {
                wrote: vec![commit.to_string()],
                at: commit.to_string(),
                after: Vec::new(),
            }),
        }
    }

    /// Take out the answers that one of these commits carried, or the save
    /// answered: dropped, or answered again. Of saves that arrived, those
    /// alone.
    pub fn forget(&mut self, commits: &[String]) {
        self.answers.retain_mut(|answer| {
            if !answer.is_of_arrivals() {
                return !answer.wrote.iter().any(|commit| commits.contains(commit));
            }
            answer.wrote.retain(|commit| !commits.contains(commit));
            answer.at = answer.wrote.first().cloned().unwrap_or_default();
            !answer.wrote.is_empty()
        });
    }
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
        if version < 3 {
            from_version_2(&mut record);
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

    /// The repository a `connect` stopped part-way was making the copy's,
    /// from the file at `path`, read whoever's it is: None where there is no
    /// such journal, or the file can't be read.
    pub fn connecting(path: &Path) -> Option<String> {
        Record::stopped(path, Writer::Connect)
    }

    /// The same, of a `disconnect` stopped part-way: the repository it was
    /// taking the copy from.
    pub fn disconnecting(path: &Path) -> Option<String> {
        Record::stopped(path, Writer::Disconnect)
    }

    fn stopped(path: &Path, writer: Writer) -> Option<String> {
        #[derive(Deserialize)]
        struct Written {
            repository: String,
            journal: Option<Journaled>,
        }
        #[derive(Deserialize)]
        struct Journaled {
            #[serde(rename = "write")]
            writer: Writer,
        }
        let written: Written = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
        let journal = written.journal?;
        (journal.writer == writer).then_some(written.repository)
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
            Writer::Send
            | Writer::StartAgain
            | Writer::Refresh
            | Writer::Replay
            | Writer::Connect
            | Writer::Disconnect => return Some(journal),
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
/// has no `read_at`.
fn from_version_1(record: &mut serde_json::Value) {
    each_save(record, &mut |save| {
        if let Some(act) = save.remove("act") {
            save.insert("intent".to_string(), act);
        }
    });
}

/// Version 2's file as version 3: each save keeps its id, which was its
/// first commit's, and the commits that have carried it are that one and the
/// one it has now, if it has another. Those a replay made between the two,
/// and those of a save it was kept in place of (`answered`), were not noted,
/// so it is marked so (`not_all_noted`).
fn from_version_2(record: &mut serde_json::Value) {
    each_save(record, &mut |save| {
        let mut commits: Vec<serde_json::Value> = Vec::new();
        for field in ["id", "commit"] {
            match save.get(field) {
                Some(commit) if commit.is_string() && !commits.contains(commit) => {
                    commits.push(commit.clone())
                }
                _ => {}
            }
        }
        save.insert("commits".to_string(), commits.into());
        save.insert(
            "answered".to_string(),
            Vec::<serde_json::Value>::new().into(),
        );
        save.insert("not_all_noted".to_string(), true.into());
    });
}

/// Do `migrate` to each save of the file: those waiting, those a journal
/// would put back (`undo`), and those of the journal it `carried`.
fn each_save(
    record: &mut serde_json::Value,
    migrate: &mut impl FnMut(&mut serde_json::Map<String, serde_json::Value>),
) {
    fn saves(
        saves: Option<&mut serde_json::Value>,
        migrate: &mut impl FnMut(&mut serde_json::Map<String, serde_json::Value>),
    ) {
        let saves = saves.and_then(serde_json::Value::as_array_mut);
        for save in saves.into_iter().flatten() {
            if let Some(save) = save.as_object_mut() {
                migrate(save);
            }
        }
    }
    saves(record.get_mut("saves"), migrate);
    let mut journal = record.get_mut("journal");
    while let Some(entry) = journal {
        saves(entry.get_mut("undo"), migrate);
        journal = entry.get_mut("carried");
    }
}

/// An id for a new save, none of `saves` has: tied to no commit, and in a
/// shape no commit's id has (32 hexadecimal digits, where a commit's has 40),
/// so that it is not taken for one. The time it is made, then digits that
/// differ from one call to the next.
pub(crate) fn new_id(saves: &[Entry]) -> String {
    loop {
        let since = SystemTime::now().duration_since(UNIX_EPOCH);
        let nanos = since.map_or(0, |since| since.as_nanos() as u64);
        let other = RandomState::new().hash_one(nanos);
        let id = format!("{nanos:016x}{other:016x}");
        if !saves.iter().any(|save| save.id == id) {
            return id;
        }
    }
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
        assert_eq!(record.version, 3);
        let journal = record.journal.unwrap();
        let carried = journal.carried.unwrap();
        let saves = [record.saves, journal.undo.unwrap(), carried.undo.unwrap()].concat();
        let found: Vec<_> = saves.iter().map(|s| (&*s.intent, &s.read_at)).collect();
        assert_eq!(
            found,
            [("waiting", &None), ("undone", &None), ("carried", &None)]
        );
    }

    /// Every save of version 2 keeps its id, and has its first commit (the
    /// id) and the one it has now as the commits that carried it: those
    /// waiting, and those a journal, or the journal it carried, would put
    /// back.
    #[test]
    fn each_save_of_version_2_keeps_its_id_and_its_commits() {
        let save = |id: &str, commit: Option<&str>| {
            serde_json::json!({
                "id": id, "saved": { "seconds": 1, "offset": 0 }, "commit": commit,
                "read_at": null, "intent": id, "in_question": commit.is_none(),
                "depends_on": null
            })
        };
        let file = serde_json::json!({
            "version": 2, "repository": "https://example.com/data",
            "fetched": null, "backed_up": null,
            "saves": [save("on", Some("on")), save("replayed", Some("again"))],
            "journal": {
                "write": "replace", "branch": "b", "origin": "o",
                "undo": [save("in_question", None)],
                "carried": { "write": "keep", "branch": "b", "origin": "o",
                             "undo": [save("carried", Some("carried"))] }
            }
        });
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("waiting.json");
        std::fs::write(&path, file.to_string()).unwrap();
        let record = Record::read(&path, "https://example.com/data").unwrap();
        assert_eq!(record.version, 3);
        let journal = record.journal.unwrap();
        let carried = journal.carried.unwrap();
        let saves = [record.saves, journal.undo.unwrap(), carried.undo.unwrap()].concat();
        assert!(saves
            .iter()
            .all(|s| s.answered.is_empty() && s.not_all_noted));
        let found: Vec<_> = saves.iter().map(|s| (&*s.id, s.commits.clone())).collect();
        let commits = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect::<Vec<_>>();
        assert_eq!(
            found,
            [
                ("on", commits(&["on"])),
                ("replayed", commits(&["replayed", "again"])),
                ("in_question", commits(&["in_question"])),
                ("carried", commits(&["carried"])),
            ]
        );
    }

    /// A new save's id is none another has, and is not shaped as a commit's.
    #[test]
    fn a_new_id_is_its_own() {
        let ids: Vec<_> = (0..100).map(|_| super::new_id(&[])).collect();
        let distinct: std::collections::BTreeSet<_> = ids.iter().collect();
        assert_eq!(distinct.len(), ids.len());
        assert!(ids
            .iter()
            .all(|id| id.len() == 32 && crate::commit_id(id).is_none()));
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
