// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Whether an answer to a save in question would replace anything that was
//! changed since that save was read, and that no question showed
//! (git-data-store#80, ADR 0001 section 3). Whether the answer's value is older
//! or new makes no difference.
//!
//! Whether anything was changed is told in the stored files (`replaced`), and
//! an answer that replaces none of it is taken there and then. What it was, and
//! whether it was shown, is told in the application's own terms, as its
//! questions are: asked about the answer with no base, it names each field
//! that the answer would change. So the file that a field is in, and its name
//! there, need not be those of the question.

use gix_hash::ObjectId;
use serde_json::Value;

use crate::driver::own_question;
use crate::repository::Repository;
use crate::undoes::{
    self, alike_at, asked_of, between, changed_by, changes, field_of, keeps, overlap, parent,
    record_at, Change,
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
}

/// A field of the stored files that it would replace: its file, and what tells
/// its record from others.
struct Replaced {
    path: String,
    record: String,
    clash: FieldClash,
}

impl<A: Replay> Answered<'_, A> {
    /// What to ask, if it is to be asked about: of each value that it would
    /// replace, was changed since the save was read, and was not shown. And
    /// what that shows, to be noted.
    pub fn unseen(&self, repo: &Repository) -> Result<Option<(Question, Vec<AskedField>)>> {
        let (stored, before) = self.replaced(repo)?;
        if stored.is_empty() {
            return Ok(None);
        }
        let asked = match self.named(repo, &before)? {
            Some(asked) => asked,
            None => self.stored(stored),
        };
        // The last that the application is asked is what comes of the answer,
        // as it may keep what it last answered.
        match asked {
            Some(_) => drop(self.over_now()),
            None => drop(self.app.replay(self.intent, self.was, self.now)),
        }
        Ok(asked)
    }

    /// Each field of the stored files that it would replace, and that was
    /// changed since the save was read, with its file; and each commit that
    /// had one as it was before (`since`).
    fn replaced(&self, repo: &Repository) -> Result<(Vec<Replaced>, Vec<Option<ObjectId>>)> {
        let asked = asked_of(repo, self.changeset, self.tip)?;
        let (mut all, mut before) = (Vec::<Replaced>::new(), Vec::new());
        for (commit, since) in since(repo, self.save, &asked, self.tip)? {
            let pairs = asked
                .iter()
                .flat_map(|one| since.iter().map(move |had| (one, had)));
            for (one, had) in pairs.filter(|(one, had)| had.is_of(one)) {
                for field in overlap(one, had) {
                    let [was, now, to] =
                        [&had.was, &one.was, &one.now].map(|it| field_of(it, &field));
                    // What a noted save wrote may be there no more.
                    if !alike_at(&had.now, &one.was, &field) || keeps(was, now, to) {
                        continue;
                    }
                    before.push(commit);
                    let path = one.was.as_ref().map_or(had.left(), |_| &one.paths[0]);
                    let is_it = |it: &Replaced| it.path == *path && it.clash.field == field;
                    if !all.iter().any(is_it) {
                        let clash = FieldClash {
                            was: Base::Unknown,
                            asked: to.cloned(),
                            now: now.cloned(),
                            field,
                        };
                        all.push(Replaced {
                            path: path.to_string(),
                            record: one.record(),
                            clash,
                        });
                    }
                }
            }
        }
        before.dedup();
        Ok((all, before))
    }

    /// The application's question, with only the fields that are to be asked
    /// about: no question where there are none. None at all where it does not
    /// ask one that accounts for what would be replaced.
    #[allow(clippy::type_complexity)]
    fn named(
        &self,
        repo: &Repository,
        before: &[Option<ObjectId>],
    ) -> Result<Option<Option<(Question, Vec<AskedField>)>>> {
        let Some(mut question) = self.over_now().filter(names_fields) else {
            return Ok(None);
        };
        let all = question.fields.len();
        let read_at = self.save.read_at.as_ref().and_then(|id| commit_id(id));
        let commits = [Some(self.tip), self.read_at, read_at];
        let path = question.path.as_ref();
        let record = path.map(|path| record_at(repo, path, &commits));
        let record = record.transpose()?;
        let is_shown = |clash: &FieldClash| self.save.was_shown(record.as_deref(), clash);
        question.fields.retain(|clash| !is_shown(clash));
        let some_shown = question.fields.len() < all;
        if !question.fields.is_empty() {
            let before = before
                .iter()
                .map(|commit| fields_over(self.app, self.intent, &self.now.at((*commit)?)));
            let before: Vec<_> = before.collect();
            let is_changed = |clash: &FieldClash| before.iter().any(|it| replaces(it, clash));
            question.fields.retain(is_changed);
        }
        Ok(match (question.fields.is_empty(), some_shown) {
            (true, true) => Some(None),
            (true, false) => None,
            (false, _) => {
                let shows = AskedField::of(&question, record);
                Some(Some((question, shows)))
            }
        })
    }

    /// The store's own question, of the fields as they are stored.
    fn stored(&self, mut all: Vec<Replaced>) -> Option<(Question, Vec<AskedField>)> {
        all.retain(|it| !self.save.was_shown(Some(&it.record), &it.clash));
        let path = all.first()?.path.clone();
        let shows = all
            .iter()
            .map(|it| AskedField::new(Some(it.record.clone()), &it.clash));
        let shows = shows.collect();
        let why =
            format!("it would change {path}, which may have been changed since the save was read");
        let mut question = own_question(QuestionKind::Clash, why, Some(path));
        question.fields = all.into_iter().map(|it| it.clash).collect();
        Some((question, shows))
    }

    /// What the application asks about it over the files as they are, with no
    /// base, just after it kept it with one.
    fn over_now(&self) -> Option<Question> {
        self.app.replay(self.intent, self.was, self.now);
        match self.app.replay(self.intent, None, self.now) {
            Replayed::Ask(question) => Some(question),
            _ => None,
        }
    }
}

/// Whether a question names each field that would change: a refusal says what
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

/// What was changed since a save in question was read, each with the commit
/// that has it as it was before: since its `read_at`; and by each save and
/// answer noted on it, as what a person has put back as it was read is changed
/// all the same. Where one of them can't be read, all that is `asked` is taken to
/// be changed, with no commit.
fn since(
    repo: &Repository,
    save: &Entry,
    asked: &[Change],
    tip: ObjectId,
) -> Result<Vec<(Option<ObjectId>, Vec<Change>)>> {
    let here = |id: Option<&String>| match id.and_then(|id| commit_id(id)) {
        Some(id) if repo.has_commit(id)? => Ok::<_, crate::Error>(Some(id)),
        _ => Ok(None),
    };
    let mut since = Vec::new();
    let read_at = here(save.read_at.as_ref())?;
    let mut all_known = read_at.is_some();
    if let Some(read_at) = read_at {
        since.push((Some(read_at), between(repo, read_at, tip)?));
    }
    for noted in &save.answers {
        // The save was made over the one that this answered: what the answer
        // has put back is what the person had in hand then.
        let was_over = match read_at {
            Some(read_at) => !undoes::since(repo, noted, read_at)?.is_empty(),
            None => false,
        };
        for id in noted.own().iter().filter(|_| !was_over) {
            match here(Some(id))? {
                Some(id) => since.push((parent(repo, id), changes(changed_by(repo, id)?))),
                None => all_known = false,
            }
        }
    }
    if !all_known {
        let changed = asked.iter().map(|one| Change {
            paths: one.paths.clone(),
            was: Some(Value::Null),
            now: one.was.clone(),
        });
        since.push((None, changed.collect()));
    }
    Ok(since)
}

/// Whether an answer would replace what a field was changed to since a commit:
/// `clash` is of the answer over the files now, and `before` are those over
/// that commit's files, or none where that isn't known.
fn replaces(before: &Option<Vec<FieldClash>>, clash: &FieldClash) -> bool {
    let Some(before) = before else {
        return true;
    };
    let above = before
        .iter()
        .find(|had| clash.field.starts_with(&had.field));
    let was = match above {
        Some(had) => field_of(&had.now, &clash.field[had.field.len()..]),
        // It was as the answer has it, but for a part of it.
        None if before.iter().any(|had| had.field.starts_with(&clash.field)) => return true,
        None => clash.asked.as_ref(),
    };
    was != clash.now.as_ref() && !keeps(was, clash.now.as_ref(), clash.asked.as_ref())
}
