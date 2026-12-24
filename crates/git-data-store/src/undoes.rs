// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Whether a save that waited when an answer was given would change what the
//! answer wrote (git-data-store#69): what the answer's commit changed, against
//! what the save would, field by field as `three_way` compares, in the stored
//! files. A file that is not JSON is one value, as a list is; but a list that
//! still has all that the answer put in it, in its place, and nothing that it took out,
//! changes nothing the answer wrote (`keeps`).
//!
//! Two records are one where they have one `id`, a field of their JSON,
//! whatever files they are in. A file's name may be shared by records in
//! directories of their own, and records that are not one may be alike in all
//! else (a renewal). Where there is no `id` to tell by, the file tells, and one
//! gone and one made are a deletion and a new record, each compared whole,
//! which asks more, and less only of a deletion of one so made (`made`).

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use crate::files::{file_at, is_file};
use crate::repository::Repository;
use crate::three_way::differences;
use crate::waiting::Answer;
use crate::{commit_id, Changeset, Result, StoredFile};

use gix_hash::ObjectId;
use gix_object::Kind;

/// A file changed: its path, and what it held and holds, none where it is not
/// there.
type File = (String, Option<Value>, Option<Value>);

/// A record a commit or a changeset changes: the file it is in, or, moved to
/// another, both, the one it was in first.
pub(crate) struct Change {
    pub paths: Vec<String>,
    pub was: Option<Value>,
    pub now: Option<Value>,
}

/// The file of each record that `changeset`, made on `tip`, would change from
/// what these answers wrote, oldest first, in a field as the last of them to
/// write it left it: moved to another file, both. Where an answer's commit is
/// not here, as after a `replace`, what it wrote can't be told, and each
/// record changed is one.
///
/// None in a record that the save answered was the one that made (`made`), as
/// what waits behind it is the person's own later change to their new record:
/// where it deletes it (git-data-store#29); and in each field that the answer
/// left as that save had it, where it was read, at `read_at`, over that save,
/// and it was not there already when an answer was given (`own`,
/// git-data-store#77). With no `read_at`, that can't be told, and it is not.
pub(crate) fn undoes(
    repo: &Repository,
    answers: &[&Answer],
    changeset: &Changeset,
    read_at: Option<ObjectId>,
    tip: ObjectId,
) -> Result<Vec<String>> {
    if answers.is_empty() {
        return Ok(Vec::new());
    }
    let asked = asked_of(repo, changeset, tip)?;
    let mut undone = Vec::new();
    // The fields of each change that a later answer wrote; and each list that
    // the change keeps what that answer did to, as the answer left it. What an
    // earlier one did to that is still to be kept.
    let mut settled: Vec<(usize, Vec<String>, Option<Value>)> = Vec::new();
    for answer in answers.iter().rev() {
        let left_at = match commit_id(&answer.at) {
            Some(id) if repo.has_commit(id)? => id,
            _ => {
                let changed = asked.iter().filter(|change| !change.fields().is_empty());
                undone.extend(changed.flat_map(|change| change.paths.clone()));
                return Ok(undone);
            }
        };
        let wrote = settled_by(repo, &answer.wrote)?;
        let made = made(repo, answer)?;
        let own = own(repo, answer, &made, &wrote);
        let since = match read_at {
            Some(read_at) if !own.is_empty() => since(repo, answer, read_at)?,
            _ => Vec::new(),
        };
        // One made with no `id` may be the one gone with none, moved.
        let nameless = |change: &Change| change.ids().is_empty();
        let moved = since.iter().any(|had| had.now.is_none() && nameless(had));
        let mut by_this = Vec::new();
        for (n, change) in asked.iter().enumerate() {
            if change.now.is_none() && made.iter().any(|made| made.is_of(change)) {
                continue;
            }
            for written in &wrote {
                if !same_record(repo, change, written, left_at, tip)? {
                    continue;
                }
                let left = left(repo, written, &wrote, left_at)?;
                let was_made =
                    own.iter().any(|made| made.is_of(written)) && !(moved && nameless(written));
                let since: Vec<_> = since.iter().filter(|had| had.is_of(written)).collect();
                let as_made = |field: &[String]| {
                    let mut had = since.iter().map(|had| &had.now);
                    was_made && !since.is_empty() && had.all(|had| alike_at(had, &left, field))
                };
                for field in overlap(change, written) {
                    // Left as it was, it is not one this answer settled: an
                    // earlier may have.
                    let mut later = settled.iter();
                    let later = later.find(|(m, by, _)| *m == n && field.starts_with(by));
                    if as_made(&field) || matches!(later, Some((.., None))) {
                        continue;
                    }
                    let [was, left_there, asked] =
                        [&written.was, &left, &change.now].map(|it| field_of(it, &field));
                    let left_there = later.map_or(left_there, |(.., list)| list.as_ref());
                    let is_kept = keeps(was, left_there, asked);
                    let is_there = change.now.is_some() == left.is_some();
                    if !(is_there && left_there == asked) && !is_kept {
                        undone.extend(change.paths.clone());
                    }
                    let list = left_there.filter(|_| is_kept).cloned();
                    by_this.push((n, field, list));
                }
            }
        }
        settled.extend(by_this);
    }
    Ok(undone)
}

/// What a changeset made on `tip` would change.
pub(crate) fn asked_of(
    repo: &Repository,
    changeset: &Changeset,
    tip: ObjectId,
) -> Result<Vec<Change>> {
    let mut files = Vec::new();
    for file in &changeset.writes {
        let now = Some(value(&file.text));
        files.push((file.path.clone(), at(repo, tip, &file.path)?, now));
    }
    for path in &changeset.deletes {
        files.push((path.clone(), at(repo, tip, path)?, None));
    }
    Ok(changes(files))
}

/// Whether a save's commit changed a field that one of the commits `wrote`
/// did.
pub(crate) fn settles(repo: &Repository, commit: &String, wrote: &[String]) -> Result<bool> {
    let commit = std::slice::from_ref(commit);
    let (one, other) = (settled_by(repo, commit)?, settled_by(repo, wrote)?);
    let mut pairs = one.iter().flat_map(|a| other.iter().map(move |b| (a, b)));
    Ok(pairs.any(|(a, b)| a.is_of(b) && !overlap(a, b).is_empty()))
}

/// The records that the save answered had made, by its first
/// commit, or that of the first save where answers were answered in turn.
/// None where that commit is not here.
fn made(repo: &Repository, answer: &Answer) -> Result<Vec<Change>> {
    let first = answer.wrote.first().filter(|first| **first != answer.at);
    let first = settled_by(repo, first.map_or(&[], std::slice::from_ref))?;
    let made = first.into_iter().filter(|change| change.was.is_none());
    Ok(made.collect())
}

/// Of the records that the save answered had `made`, those that were not there
/// already when an answer to it was given. As no commit that carried the save
/// is on the branch then, one there was made elsewhere, or afresh here, which
/// is not told apart. It is told by what an answer's commit changed (`wrote`),
/// or by its file, where the answer did not write it or made no commit. Where
/// that can't be read, it is taken to be there; and where one of the commits
/// after the save's first is not here, all are, as what was there then, and
/// what an answer changed, can't be told.
fn own<'a>(
    repo: &Repository,
    answer: &Answer,
    made: &'a [Change],
    wrote: &[Change],
) -> Vec<&'a Change> {
    let mut over = Vec::new();
    for commit in answer.wrote.iter().skip(1) {
        let Some(on) = commit_id(commit).and_then(|id| parent(repo, id)) else {
            return Vec::new();
        };
        over.push(on);
    }
    if answer.wrote.last() != Some(&answer.at) {
        over.extend(commit_id(&answer.at));
    }
    let is_there = |made: &Change| {
        let mut wrote = wrote.iter().filter(|change| change.was.is_some());
        let there = |at: &ObjectId| !matches!(file_at(repo, *at, made.left()), Ok(None));
        wrote.any(|change| change.is_of(made)) || over.iter().any(there)
    };
    made.iter().filter(|made| !is_there(made)).collect()
}

/// What was changed by the save answered, and by each answer to it in turn,
/// from the last of their commits that a save read at `read_at` was read over:
/// what it saw, and the answers given since. None where it was read over none,
/// or a commit on the way there can't be read.
fn since(repo: &Repository, answer: &Answer, read_at: ObjectId) -> Result<Vec<Change>> {
    match last_over(repo, answer, read_at)? {
        Some(last) => settled_by(repo, &answer.wrote[last..]),
        None => Ok(Vec::new()),
    }
}

/// The last of the commits of the save answered, and of each answer to it in
/// turn, that a save read at `read_at` was read over, by its place among them.
///
/// Those commits are a few behind `read_at`, if they are behind it at all. So
/// what is behind the first of them is walked in step with what is behind
/// `read_at`, and once the two meet there is none to find: the rest of the
/// history is not read.
pub(crate) fn last_over(
    repo: &Repository,
    answer: &Answer,
    read_at: ObjectId,
) -> Result<Option<usize>> {
    let wrote: Vec<_> = answer.wrote.iter().map(|id| commit_id(id)).collect();
    let mut behind = wrote.first().copied().flatten();
    let mut next = Some(read_at);
    let mut seen = BTreeSet::new();
    while let Some(at) = next {
        if let Some(last) = wrote.iter().rposition(|id| *id == Some(at)) {
            return Ok(Some(last));
        }
        behind = behind.and_then(|id| parent(repo, id));
        if !seen.insert(at) || behind.is_some_and(|id| !seen.insert(id)) {
            break;
        }
        next = parent(repo, at);
    }
    Ok(None)
}

/// The commit one was made on, its first where it was made on more. None where
/// it was made on none, or can't be read.
pub(crate) fn parent(repo: &Repository, commit: ObjectId) -> Option<ObjectId> {
    let (_, parents, _) = repo.commit(commit).ok()?;
    parents.first().copied()
}

/// What these commits changed, but for those not here.
pub(crate) fn settled_by(repo: &Repository, commits: &[String]) -> Result<Vec<Change>> {
    let mut all = Vec::new();
    for commit in commits.iter().filter_map(|commit| commit_id(commit)) {
        if repo.has_commit(commit)? {
            all.extend(changes(changed_by(repo, commit)?));
        }
    }
    Ok(all)
}

/// Whether a save's change and an answer's are of one record (`is_of`). Where
/// either has no `id`, the save's may also be the answer's moved, if that is
/// no longer where the answer left it and the save's file has come since, and
/// is taken for it.
fn same_record(
    repo: &Repository,
    change: &Change,
    written: &Change,
    commit: ObjectId,
    tip: ObjectId,
) -> Result<bool> {
    if change.is_of(written) {
        return Ok(true);
    }
    let told = !change.ids().is_empty() && !written.ids().is_empty();
    if told || file_at(repo, tip, written.left())?.is_some() {
        return Ok(false);
    }
    Ok(change.was.is_some() && file_at(repo, commit, &change.paths[0])?.is_none())
}

/// A record as an answer left it, at `commit`: where a commit it settled left
/// it, or where another of those, `wrote`, moved it. None where it is not
/// there.
fn left(
    repo: &Repository,
    written: &Change,
    wrote: &[Change],
    commit: ObjectId,
) -> Result<Option<Value>> {
    let others = wrote.iter().rev().filter(|other| other.is_of(written));
    for change in std::iter::once(written).chain(others) {
        if let Some(record) = at(repo, commit, change.left())? {
            return Ok(Some(record));
        }
    }
    Ok(None)
}

/// Each field both changes are of, or, where one is within the other, the one
/// within.
fn overlap(one: &Change, other: &Change) -> Vec<Vec<String>> {
    let (one, other) = (one.fields(), other.fields());
    let pairs = one.iter().flat_map(|a| other.iter().map(move |b| (a, b)));
    let within = pairs.filter_map(|(a, b)| match (a.starts_with(b), b.starts_with(a)) {
        (true, _) => Some(a.clone()),
        (_, true) => Some(b.clone()),
        _ => None,
    });
    within.collect()
}

/// Each field in which `one` would replace what `had` changed: what `had` left
/// is there still, and is not kept (`keeps`).
pub(crate) fn replaced_in(one: &Change, had: &Change) -> Vec<Vec<String>> {
    let mut fields = overlap(one, had);
    fields.retain(|field| {
        let [was, now, to] = [&had.was, &one.was, &one.now].map(|it| field_of(it, field));
        alike_at(&had.now, &one.was, field) && !keeps(was, now, to)
    });
    fields
}

/// Whether two records are there or not alike, and have the same at a field.
fn alike_at(one: &Option<Value>, other: &Option<Value>, field: &[String]) -> bool {
    one.is_some() == other.is_some() && field_of(one, field) == field_of(other, field)
}

/// What a record has at a field, if it is there and has one.
pub(crate) fn field_of<'a>(record: &'a Option<Value>, field: &[String]) -> Option<&'a Value> {
    let field = field.iter();
    field.fold(record.as_ref(), |value, key| value?.get(key.as_str()))
}

/// Whether a list, as it is `asked`, keeps what was changed in it from `was` to
/// `now`: each element put in or changed is there, none taken out is there
/// again, and, where any was put in or moved, those in both are in the order
/// they are in now. An element is told by its `id`, if it has one, and else is
/// what it is. False where they can't be told apart by that (one there twice in
/// a list, or an `id` that is null), or any of the three is no list.
pub(crate) fn keeps(was: Option<&Value>, now: Option<&Value>, asked: Option<&Value>) -> bool {
    let list = |value: Option<&Value>| value.and_then(Value::as_array).cloned();
    let (Some(was), Some(now), Some(asked)) = (list(was), list(now), list(asked)) else {
        return false;
    };
    fn key(element: &Value) -> &Value {
        element.get("id").unwrap_or(element)
    }
    let is_told = |list: &Vec<Value>| {
        let mut keys = list.iter().map(key).enumerate();
        keys.all(|(n, it)| !it.is_null() && !list[..n].iter().any(|had| key(had) == it))
    };
    if ![&was, &now, &asked].into_iter().all(is_told) {
        return false;
    }
    let has = |list: &[Value], element: &Value| list.iter().any(|it| key(it) == key(element));
    let ordered = |list: &[Value], other: &[Value]| -> Vec<Value> {
        let both = list.iter().filter(|element| has(other, element));
        both.map(key).cloned().collect()
    };
    let put = now.iter().filter(|element| !was.contains(element));
    let taken = was.iter().filter(|element| !has(&now, element));
    let placed = now.iter().any(|it| !has(&was, it)) || ordered(&was, &now) != ordered(&now, &was);
    put.into_iter().all(|element| asked.contains(element))
        && taken.into_iter().all(|element| !has(&asked, element))
        && (!placed || ordered(&asked, &now) == ordered(&now, &asked))
}

impl Change {
    pub fn fields(&self) -> Vec<Vec<String>> {
        let mut fields = Vec::new();
        differences(
            &mut Vec::new(),
            self.now.as_ref(),
            self.was.as_ref(),
            &mut fields,
        );
        fields.into_iter().map(|clash| clash.field).collect()
    }

    /// The record's `id`, if it is JSON with one: two, where another record
    /// was written over it.
    fn ids(&self) -> Vec<&Value> {
        [&self.was, &self.now].into_iter().filter_map(id).collect()
    }

    /// Whether two changes are of one record: by its `id` alone, or by its
    /// file where either has none.
    pub fn is_of(&self, other: &Change) -> bool {
        let (ids, others) = (self.ids(), other.ids());
        if ids.is_empty() || others.is_empty() {
            return self.paths.iter().any(|path| other.paths.contains(path));
        }
        ids.iter().any(|id| others.contains(id))
    }

    /// What tells its record from others, as `record_at` does.
    pub fn record(&self) -> String {
        let id = self.ids().first().map(|id| name(id));
        id.unwrap_or_else(|| self.left().to_string())
    }

    /// The file the record was in, or, not there before, is made in.
    pub fn was_in(&self) -> &str {
        self.was.as_ref().map_or(self.left(), |_| &self.paths[0])
    }

    /// The file it left the record in, or deleted.
    pub fn left(&self) -> &str {
        &self.paths[self.paths.len() - 1]
    }
}

fn id(record: &Option<Value>) -> Option<&Value> {
    let id = record.as_ref()?.get("id");
    id.filter(|id| id.is_string() || id.is_number())
}

/// The files changed, each as it was and as it is, by record: one made as
/// another with its `id` goes is that one moved. Where several have one `id`,
/// those most alike are paired first.
pub(crate) fn changes(files: Vec<File>) -> Vec<Change> {
    let mut changes: Vec<_> = files.into_iter().map(Some).collect();
    let mut pairs = Vec::new();
    for (from, gone) in changes.iter().enumerate() {
        for (to, made) in changes.iter().enumerate() {
            if let (Some((_, was, None)), Some((_, None, now))) = (gone, made) {
                if id(was).is_some() && id(was) == id(now) {
                    pairs.push((alike(was, now), from, to));
                }
            }
        }
    }
    pairs.sort_by_key(|(alike, ..)| std::cmp::Reverse(*alike));
    let mut moved = Vec::new();
    for (_, from, to) in pairs {
        if changes[from].is_some() && changes[to].is_some() {
            let (gone, made) = (changes[from].take(), changes[to].take());
            if let (Some((from, was, _)), Some((to, _, now))) = (gone, made) {
                let paths = vec![from, to];
                moved.push(Change { paths, was, now });
            }
        }
    }
    let others = changes
        .into_iter()
        .flatten()
        .map(|(path, was, now)| Change {
            paths: vec![path],
            was,
            now,
        });
    moved.extend(others);
    moved
}

/// What tells the record of the file at `path` from others: its `id`, in the
/// first of these commits where the file is there with one, or the path.
pub(crate) fn record_at(
    repo: &Repository,
    path: &str,
    commits: &[Option<ObjectId>],
) -> Result<String> {
    for commit in commits.iter().flatten() {
        if let Some(id) = id(&at(repo, *commit, path)?) {
            return Ok(name(id));
        }
    }
    Ok(path.to_string())
}

/// The same, of a file that has it: its `id`, if it is there.
pub(crate) fn record_in(file: &StoredFile) -> Option<String> {
    id(&Some(value(&file.text))).map(name)
}

fn name(id: &Value) -> String {
    id.as_str().map_or_else(|| id.to_string(), str::to_string)
}

/// How many fields two records have alike.
fn alike(one: &Option<Value>, other: &Option<Value>) -> usize {
    match (one, other) {
        (Some(Value::Object(one)), Some(Value::Object(other))) => {
            let alike = one
                .iter()
                .filter(|(key, value)| other.get(*key) == Some(value));
            alike.count()
        }
        _ => 0,
    }
}

/// Each file a commit changed, as its parent had it and as it does.
pub(crate) fn changed_by(repo: &Repository, commit: ObjectId) -> Result<Vec<File>> {
    let (after, parents, _) = repo.commit(commit)?;
    let before = match parents.first() {
        Some(parent) => Some(repo.commit(*parent)?.0),
        None => None,
    };
    let mut files = Vec::new();
    changed_within(repo, "", before, Some(after), &mut files)?;
    Ok(files)
}

/// What differs of each record between two commits.
pub(crate) fn between(repo: &Repository, from: ObjectId, to: ObjectId) -> Result<Vec<Change>> {
    let (from, ..) = repo.commit(from)?;
    let (to, ..) = repo.commit(to)?;
    let mut files = Vec::new();
    changed_within(repo, "", Some(from), Some(to), &mut files)?;
    Ok(changes(files))
}

/// Each file that differs between two directories at `path`, either of which
/// may not be there. What is the same in both is not read.
fn changed_within(
    repo: &Repository,
    path: &str,
    before: Option<ObjectId>,
    after: Option<ObjectId>,
    files: &mut Vec<File>,
) -> Result<()> {
    let mut entries = BTreeMap::new();
    for (side, tree) in [before, after].into_iter().enumerate() {
        for entry in tree
            .map(|id| repo.tree(id))
            .transpose()?
            .into_iter()
            .flatten()
        {
            let name = String::from_utf8_lossy(&entry.filename).into_owned();
            let sides: &mut [Option<(ObjectId, bool)>; 2] = entries.entry(name).or_default();
            if is_file(entry.mode) || entry.mode.is_tree() {
                sides[side] = Some((entry.oid, entry.mode.is_tree()));
            }
        }
    }
    for (name, sides) in entries {
        if sides[0] == sides[1] {
            continue;
        }
        let path = format!("{path}{name}");
        let [before, after] = sides.map(|side| side.filter(|(_, tree)| *tree).map(|(id, _)| id));
        if before.is_some() || after.is_some() {
            changed_within(repo, &format!("{path}/"), before, after, files)?;
        }
        let file = |side: Option<(ObjectId, bool)>| {
            let id = side.filter(|(_, tree)| !tree).map(|(id, _)| id);
            id.map(|id| stored(repo, id)).transpose()
        };
        let (was, now) = (file(sides[0])?, file(sides[1])?);
        if was.is_some() || now.is_some() {
            files.push((path, was, now));
        }
    }
    Ok(())
}

fn at(repo: &Repository, commit: ObjectId, path: &str) -> Result<Option<Value>> {
    let id = file_at(repo, commit, path)?;
    id.map(|id| stored(repo, id)).transpose()
}

fn stored(repo: &Repository, id: ObjectId) -> Result<Value> {
    let mut data = Vec::new();
    Ok(value(&String::from_utf8_lossy(repo.read(
        id,
        Kind::Blob,
        &mut data,
    )?)))
}

fn value(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.to_string()))
}
