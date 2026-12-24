// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Whether an answer to a save in question would replace anything that was
//! changed since that save was read, and that no question showed
//! (git-data-store#80, ADR 0001 section 3). Whether the answer's value is older
//! or new makes no difference.
//!
//! One rule (`replaced_in`) tells it, over the files as they were before a
//! change, as they are, and as the answer would leave them. It is asked first
//! of the stored files (`replaced`), and an answer that replaces nothing there
//! that no question showed by its name there is taken there and then. Then it is
//! asked of what the application says of the same files (`named`), only for the
//! names: a question shows a field by the application's name, whichever file it
//! is in. What the application's question doesn't speak of has the names it has
//! in the files. The application may go over every record each time it is
//! asked, so it is asked no more than that needs, and once over the same files.

use std::cell::RefCell;
use std::collections::BTreeMap;

use gix_hash::ObjectId;
use serde_json::Value;

use crate::driver::own_question;
use crate::repository::Repository;
use crate::undoes::{
    asked_of, between, changed_by, changes, field_of, last_over, parent, record_at, record_in,
    replaced_in, settled_by, Change,
};
use crate::waiting::{AskedField, Entry};
use crate::{
    commit_id, Base, Changeset, FieldClash, Files, Question, QuestionKind, Replay, Replayed, Result,
};

/// An answer to be kept in place of `save`: its `intent`, read over the files
/// `was`, those at `read_at`, comes to `changeset` over those `now`, at the commit `tip`.
pub(crate) struct Answered<'a, A> {
    pub app: &'a A,
    pub save: &'a Entry,
    pub intent: &'a str,
    pub read_at: Option<ObjectId>,
    pub was: Option<&'a Files>,
    pub now: &'a Files,
    pub tip: ObjectId,
    pub changeset: &'a Changeset,
    pub replayed: RefCell<BTreeMap<Over, Replayed>>,
}

/// The files that the application is asked about the answer over, with no
/// base: a commit's, with the files at these paths as the answer has them.
pub(crate) type Over = (ObjectId, Vec<String>);

/// A record of the stored files, in the files of `change`, with each of its
/// fields that the answer would replace.
struct Replaced<'a> {
    change: &'a Change,
    fields: Vec<FieldClash>,
}

/// What was changed since a save in question was read, by a commit, or by all
/// since its `read_at`: from the commit `before`, none where that isn't known,
/// to the commit `after`; but what is `in_hand` is not counted.
struct Since {
    before: Option<ObjectId>,
    after: ObjectId,
    changed: Vec<Change>,
    in_hand: Vec<Change>,
}

/// What the application asks about the answer over some files with no base:
/// the record it is about, and each of its fields that would change, none
/// where nothing would.
struct Asks {
    record: Option<String>,
    question: Question,
}

impl<A: Replay> Answered<'_, A> {
    /// What to ask, if it is to be asked about: of each value that it would
    /// replace, was changed since the save was read, and was not shown. And
    /// what that shows, to be noted.
    pub fn unseen(&self, repo: &Repository) -> Result<Option<(Question, Vec<AskedField>)>> {
        let asked = asked_of(repo, self.changeset, self.tip)?;
        let (mut since, all_known) = self.since(repo, &asked)?;
        let mut stored = replaced(&asked, &mut since);
        for one in &mut stored {
            let record = one.change.record();
            let was_shown = |clash: &FieldClash| self.save.was_shown(Some(&record), clash);
            one.fields.retain(|clash| !was_shown(clash));
        }
        stored.retain(|one| !one.fields.is_empty());
        if stored.is_empty() {
            return Ok(None);
        }
        let asked_before = self.replayed.borrow().len();
        let (mut question, mut shows) = (None, Vec::new());
        if let Some(now) = self.asks(repo, self.tip, &Changeset::default())? {
            let is_shown = |part: &FieldClash| self.save.was_shown(now.record.as_deref(), part);
            // Which of them it would replace makes no difference then.
            let fields = &now.question.fields;
            let all_shown = !fields.is_empty() && fields.iter().all(is_shown);
            let named = match all_shown {
                true => Vec::new(),
                false => self.named(repo, &now, &since)?,
            };
            if all_shown || !named.is_empty() {
                let mut others = Vec::new();
                for one in stored {
                    if !self.speaks_of(repo, &now, one.change, asked.len() == 1)? {
                        others.push(one);
                    }
                }
                stored = others;
            }
            let unseen = named
                .into_iter()
                .filter(|(_, parts)| !parts.iter().all(is_shown));
            let fields: Vec<_> = unseen.map(|(clash, _)| clash).collect();
            if !fields.is_empty() {
                let named = Question {
                    fields,
                    ..now.question
                };
                shows = AskedField::of(&named, now.record);
                question = Some(named);
            }
        }
        let mut paths = Vec::new();
        for Replaced { change, fields } in stored {
            let record = change.record();
            let path = change.was_in().to_string();
            let asked = question.get_or_insert_with(|| {
                own_question(QuestionKind::Clash, String::new(), Some(path.clone()))
            });
            let shown = fields.iter();
            shows.extend(shown.map(|clash| AskedField::new(Some(record.clone()), clash)));
            asked.fields.extend(fields);
            paths.push(path);
        }
        // The last that the application is asked is what comes of the answer,
        // as it may keep what it last answered.
        if self.replayed.borrow().len() > asked_before {
            self.app.replay(self.intent, self.was, self.now);
        }
        let Some(mut question) = question else {
            return Ok(None);
        };
        self.app.replay(self.intent, None, self.now);
        if !paths.is_empty() {
            let of = paths.join(" and ");
            let why = format!(
                "it would change {of}, which may have been changed since the save was read"
            );
            question.why = match question.why.is_empty() {
                true => why,
                false => format!("{}; and {why}", question.why),
            };
        }
        if !all_known {
            let not_known = NOT_KNOWN[usize::from(self.save.read_at.is_none())];
            question.why = format!("{not_known}: {}", question.why);
        }
        Ok(Some((question, shows)))
    }

    /// Each field of the application's question over the files as they are
    /// (`now`) in which the answer would replace what was changed, with the
    /// parts of it that it would.
    #[allow(clippy::type_complexity)]
    fn named(
        &self,
        repo: &Repository,
        now: &Asks,
        since: &[Since],
    ) -> Result<Vec<(FieldClash, Vec<FieldClash>)>> {
        let to = self.asks(repo, self.tip, self.changeset)?;
        let mut changed = Vec::new();
        let as_is = Changeset::default();
        for one in since {
            let before = match one.before {
                Some(before) if repo.has_commit(before)? => self.asks(repo, before, &as_is)?,
                _ => None,
            };
            changed.push((before, self.asks(repo, one.after, &as_is)?));
        }
        let change = |was, now| Change {
            paths: Vec::new(),
            was,
            now,
        };
        let has = |asks: &Option<Asks>, clash: &FieldClash| asks.as_ref()?.has(&now.record, clash);
        let parts = |clash: &FieldClash| {
            let to = has(&to, clash).unwrap_or(clash.asked.clone());
            let one = change(clash.now.clone(), to);
            let mut parts = Vec::new();
            for (before, after) in &changed {
                let before = has(before, clash).unwrap_or(Some(Value::Null));
                let after = has(after, clash).unwrap_or(clash.now.clone());
                parts.extend(replaced_in(&one, &change(before, after)));
            }
            let parts = parts.iter().map(|part| FieldClash {
                field: [&clash.field[..], part].concat(),
                now: field_of(&clash.now, part).cloned(),
                ..clash.clone()
            });
            parts.collect::<Vec<_>>()
        };
        let named = now.question.fields.iter().map(|it| (it.clone(), parts(it)));
        Ok(named.filter(|(_, parts)| !parts.is_empty()).collect())
    }

    /// Whether the application's question over the files as they are speaks of
    /// this record too: it is about it, or the record is the `only` one that
    /// the answer changes, over the files it was read at. Or else the question
    /// is another with the record as the answer has it, or the same though
    /// every other is; not where there is none over either, as of an
    /// application that refuses the one without the others.
    fn speaks_of(
        &self,
        repo: &Repository,
        now: &Asks,
        record: &Change,
        only: bool,
    ) -> Result<bool> {
        let is_about_it = now.record == Some(record.record());
        if is_about_it || (only && self.read_at == Some(self.tip)) {
            return Ok(true);
        }
        let with = |its: bool| {
            let mut part = self.changeset.clone();
            let is_part = |path: &String| record.paths.contains(path) == its;
            part.writes.retain(|file| is_part(&file.path));
            part.deletes.retain(is_part);
            self.asks(repo, self.tip, &part)
        };
        let (Some(alone), Some(others)) = (with(true)?, with(false)?) else {
            return Ok(false);
        };
        let is_as_now =
            |it: Asks| it.record == now.record && it.question.fields == now.question.fields;
        Ok(!is_as_now(alone) || is_as_now(others))
    }

    /// What the application asks about it with no base, over the files at a
    /// commit with this part of the answer: none where it asks no question that
    /// names each field that would change.
    fn asks(&self, repo: &Repository, at: ObjectId, with: &Changeset) -> Result<Option<Asks>> {
        let files = self.now.at(at).with(with);
        let written = with.writes.iter().map(|file| &file.path);
        let paths = written.chain(&with.deletes).cloned().collect();
        let mut replayed = self.replayed.borrow_mut();
        let replayed = replayed
            .entry((at, paths))
            .or_insert_with(|| self.app.replay(self.intent, None, &files));
        let question = match replayed {
            Replayed::Nothing => own_question(QuestionKind::Clash, String::new(), None),
            Replayed::Ask(question) if names_fields(question) => question.clone(),
            _ => return Ok(None),
        };
        let read_at = self.save.read_at.as_ref().and_then(|id| commit_id(id));
        let commits = [Some(self.tip), self.read_at, read_at];
        let record = match &question.path {
            Some(path) => Some(match files.read(path)?.first().and_then(record_in) {
                Some(record) => record,
                None => record_at(repo, path, &commits)?,
            }),
            None => None,
        };
        Ok(Some(Asks { record, question }))
    }

    /// What was changed since the save was read: since its `read_at`; and by
    /// each save and answer noted on it, as what a person has put back as it
    /// was read is changed all the same. Where one of them can't be read, all
    /// that is `asked` is taken to be changed, and that is answered too: but
    /// no record that is not there, and was not as a question last said so
    /// (`Entry::not_known_at`). Its id may be made anew at each try, and be
    /// asked about for ever.
    fn since(&self, repo: &Repository, asked: &[Change]) -> Result<(Vec<Since>, bool)> {
        let mut since = Vec::new();
        let read_at = self.here(repo, self.save.read_at.as_ref())?;
        let mut all_known = read_at.is_some();
        if let Some(read_at) = read_at {
            since.push(Since {
                before: Some(read_at),
                after: self.tip,
                changed: between(repo, read_at, self.tip)?,
                in_hand: Vec::new(),
            });
        }
        for noted in &self.save.answers {
            // Where the save was made over the one that this answered, what
            // that one had changed is what the person had in hand then.
            let over = match read_at {
                Some(read_at) => last_over(repo, noted, read_at)?,
                None => None,
            };
            for id in noted.own() {
                let Some(id) = self.here(repo, Some(id))? else {
                    all_known = false;
                    continue;
                };
                since.push(Since {
                    before: parent(repo, id),
                    after: id,
                    changed: changes(changed_by(repo, id)?),
                    in_hand: settled_by(repo, over.map_or(&[], |last| &noted.wrote[..=last]))?,
                });
            }
        }
        if !all_known {
            let gone_since = match self.here(repo, self.save.not_known_at.as_ref())? {
                Some(said_at) => Some(between(repo, said_at, self.tip)?),
                None => None,
            };
            let counts = |one: &&Change| match &gone_since {
                Some(gone) => one.was.is_some() || gone.iter().any(|it| it.is_of(one)),
                None => true,
            };
            let changed = asked.iter().filter(counts).map(|one| Change {
                paths: one.paths.clone(),
                was: Some(Value::Null),
                now: one.was.clone(),
            });
            since.push(Since {
                before: None,
                after: self.tip,
                changed: changed.collect(),
                in_hand: Vec::new(),
            });
        }
        Ok((since, all_known))
    }

    /// A commit, if it is here.
    fn here(&self, repo: &Repository, id: Option<&String>) -> Result<Option<ObjectId>> {
        match id.and_then(|id| commit_id(id)) {
            Some(id) if repo.has_commit(id)? => Ok(Some(id)),
            _ => Ok(None),
        }
    }
}

/// What a question says first, where what was changed can't all be told, in
/// words for a page to show as they are: as a commit is not here, or as the
/// save has no `read_at`.
pub(crate) const NOT_KNOWN: [&str; 2] = [
    "The copy on this device was fetched again after this was saved, so what was changed in the \
     meantime isn't known",
    "This was saved by an older version, so what was changed in the meantime isn't known",
];

/// Each record of which the answer would replace what was changed, in a field
/// of the stored files; and leaves of `since` what had one.
fn replaced<'a>(asked: &'a [Change], since: &mut Vec<Since>) -> Vec<Replaced<'a>> {
    let mut all: Vec<_> = asked.iter().map(|change| (change, Vec::new())).collect();
    since.retain(|since| {
        let mut any = false;
        for (one, fields) in &mut all {
            for had in since.changed.iter().filter(|had| had.is_of(one)) {
                let in_hand = |field: &Vec<String>| {
                    let mut its = since.in_hand.iter().filter(|it| it.is_of(one));
                    its.any(|it| it.fields().iter().any(|part| field.starts_with(part)))
                };
                let replaced = replaced_in(one, had);
                for field in replaced.into_iter().filter(|field| !in_hand(field)) {
                    any = true;
                    if !fields.iter().any(|it: &FieldClash| it.field == field) {
                        fields.push(FieldClash {
                            was: Base::Unknown,
                            asked: field_of(&one.now, &field).cloned(),
                            now: field_of(&one.was, &field).cloned(),
                            field,
                        });
                    }
                }
            }
        }
        any
    });
    let all = all.into_iter().filter(|(_, fields)| !fields.is_empty());
    all.map(|(change, fields)| Replaced { change, fields })
        .collect()
}

impl Asks {
    /// What there is over these files at a field that `clash` names, of the
    /// answer over others: what the answer has, where nothing would change.
    /// None where it can't be told: the question is about another `record`, or
    /// names parts of the field alone.
    fn has(&self, record: &Option<String>, clash: &FieldClash) -> Option<Option<Value>> {
        let fields = &self.question.fields;
        if fields.is_empty() {
            return Some(clash.asked.clone());
        }
        if self.record != *record {
            return None;
        }
        let mut around = fields
            .iter()
            .map(|had| (had, clash.field.strip_prefix(&had.field[..])));
        if let Some((had, within)) = around.find_map(|(had, within)| Some((had, within?))) {
            return Some(field_of(&had.now, within).cloned());
        }
        let is_part = |had: &FieldClash| had.field.starts_with(&clash.field);
        (!fields.iter().any(is_part)).then(|| clash.asked.clone())
    }
}

/// Whether a question names each field that would change: a refusal names what
/// a rule is about, and a caution nothing.
fn names_fields(question: &Question) -> bool {
    matches!(question.kind, QuestionKind::Clash | QuestionKind::Gone) && !question.fields.is_empty()
}

/// Each field where a save differs from these files, as the application names
/// them: none, where it can't be told.
pub(crate) fn fields_over(
    app: &impl Replay,
    intent: &str,
    files: &Files,
) -> Option<Vec<FieldClash>> {
    match app.replay(intent, None, files) {
        Replayed::Nothing => Some(Vec::new()),
        Replayed::Ask(question) if names_fields(&question) => Some(question.fields),
        _ => None,
    }
}
