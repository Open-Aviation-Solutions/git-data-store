// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Whether a held save would change what an answer wrote (git-data-store#69):
//! what the answer's commit changed, against what the save would, field by
//! field as `three_way` compares, in the stored files. A file that is not
//! JSON is one value, as a list is.

use serde_json::Value;

use crate::files::{file_at, find};
use crate::repository::Repository;
use crate::three_way::differences;
use crate::{commit_id, Changeset, Result};

use gix_hash::ObjectId;
use gix_object::Kind;

/// A file changed: its path, and what it held and holds, none where it is not
/// there.
type File = (String, Option<Value>, Option<Value>);

/// A record a commit or a changeset changes: the file it is in, or, moved to
/// another, both, the one it was in first.
struct Change {
    paths: Vec<String>,
    was: Option<Value>,
    now: Option<Value>,
}

/// The first file, as it is at `tip`, where `changeset` would change a field
/// that one of the commits `answers` changed. Where one of those is not here,
/// as after a `replace`, what it changed can't be told, and any file is one.
///
/// None for a changeset that writes nothing: a deletion held behind the save
/// that made its record is carried out (git-data-store#29).
pub(crate) fn undoes(
    repo: &Repository,
    answers: &[String],
    changeset: &Changeset,
    tip: ObjectId,
) -> Result<Option<String>> {
    if answers.is_empty() || changeset.writes.is_empty() {
        return Ok(None);
    }
    let mut files = Vec::new();
    for file in &changeset.writes {
        let now = Some(value(&file.text));
        files.push((file.path.clone(), at(repo, tip, &file.path)?, now));
    }
    for path in &changeset.deletes {
        files.push((path.clone(), at(repo, tip, path)?, None));
    }
    let asked = changes(files);
    for answer in answers {
        let commit = match commit_id(answer) {
            Some(id) if repo.has_commit(id)? => id,
            _ => return Ok(asked.first().map(|change| change.paths[0].clone())),
        };
        let wrote = changes(changed_by(repo, commit)?);
        for change in &asked {
            for written in &wrote {
                if same_record(repo, change, written, commit, tip)? && overlap(change, written) {
                    return Ok(Some(change.paths[0].clone()));
                }
            }
        }
    }
    Ok(None)
}

/// Whether a save's change and an answer's are of one record: they share a
/// file; or the answer's is no longer where the answer left it, and the
/// save's has come since, so that it may have been moved there.
fn same_record(
    repo: &Repository,
    change: &Change,
    written: &Change,
    commit: ObjectId,
    tip: ObjectId,
) -> Result<bool> {
    if change.paths.iter().any(|path| written.paths.contains(path)) {
        return Ok(true);
    }
    let left = &written.paths[written.paths.len() - 1];
    Ok(written.now.is_some()
        && change.was.is_some()
        && file_at(repo, tip, left)?.is_none()
        && file_at(repo, commit, &change.paths[0])?.is_none())
}

/// Whether two changes are of one field, or of one within the other.
fn overlap(one: &Change, other: &Change) -> bool {
    let (one, other) = (one.fields(), other.fields());
    one.iter()
        .any(|a| other.iter().any(|b| a.starts_with(b) || b.starts_with(a)))
}

impl Change {
    fn fields(&self) -> Vec<Vec<String>> {
        let mut fields = Vec::new();
        differences(
            &mut Vec::new(),
            self.now.as_ref(),
            self.was.as_ref(),
            &mut fields,
        );
        fields.into_iter().map(|clash| clash.field).collect()
    }
}

/// The files changed, each as it was and as it is, by record: one made as
/// another goes is that one moved, where they have a field alike.
fn changes(files: Vec<File>) -> Vec<Change> {
    let (mut gone, others): (Vec<_>, Vec<_>) =
        files.into_iter().partition(|(_, _, now)| now.is_none());
    let mut changes = Vec::new();
    for (path, was, now) in others {
        let from = (0..gone.len())
            .filter(|_| was.is_none())
            .map(|at| (alike(&gone[at].1, &now), at))
            .filter(|(alike, _)| *alike > 0)
            .max();
        changes.push(match from {
            Some((_, at)) => {
                let (from, was, _) = gone.remove(at);
                let paths = vec![from, path];
                Change { paths, was, now }
            }
            None => Change {
                paths: vec![path],
                was,
                now,
            },
        });
    }
    changes.extend(gone.into_iter().map(|(path, was, now)| Change {
        paths: vec![path],
        was,
        now,
    }));
    changes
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
fn changed_by(repo: &Repository, commit: ObjectId) -> Result<Vec<File>> {
    let after = find(repo, commit, "**")?;
    let before = match repo.commit(commit)?.1.first() {
        Some(parent) => find(repo, *parent, "**")?,
        None => Vec::new(),
    };
    let mut files = Vec::new();
    for (path, id) in &after {
        // Both are in order, by path.
        let was = before.binary_search_by(|(other, _)| other.cmp(path));
        let was = was.ok().map(|at| before[at].1);
        if was != Some(*id) {
            let was = was.map(|id| stored(repo, id)).transpose()?;
            files.push((path.clone(), was, Some(stored(repo, *id)?)));
        }
    }
    for (path, id) in &before {
        if after
            .binary_search_by(|(other, _)| other.cmp(path))
            .is_err()
        {
            files.push((path.clone(), Some(stored(repo, *id)?), None));
        }
    }
    Ok(files)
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
