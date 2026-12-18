// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Replaying the saves waiting apart, and moving the branch once (ADR 0001,
//! section 3; git-data-store#12). Each save is replayed as a pure function of
//! what it asked (its intent), the files it was read at, and the files as they
//! are now, on a tip built on no ref; the branch is then moved to it in one
//! journaled write, and the saves on it sent in one push.
//!
//! It stands beside 0.3.0's driver (`GitStore::replay`, with the crate's own
//! `Replay`) until that goes (git-data-store#15), which is why its names are
//! in this module and not at the crate's top.

use crate::files::file_at;
use crate::save;
use crate::waiting::Writer;
use crate::{
    commit_id, journal, move_refs, step, Changeset, Comparison, Error, FieldClash, Files, GitStore,
    Result, Saves,
};

use gix_hash::ObjectId;
use serde::Serialize;

use crate::repository::Repository;

/// The application's part in a replay: its use cases, as functions of what
/// they are given, with no state of their own.
pub trait Replay {
    /// Run a save's use case, from its `intent`, over the files as they are
    /// `now`, given the files it was read at: `None` where that commit can't
    /// be read, so that what it was read at is not known (`Base::Unknown`).
    ///
    /// It is asked again for the same save in every replay, and answers alike
    /// for the same files. Everything else asked of the store's directory
    /// waits until this answers, so it must ask nothing of a store itself.
    fn replay(&self, intent: &str, was: Option<&Files>, now: &Files) -> Replayed;
}

/// What became of a save's use case, run again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Replayed {
    /// It fits: what to write, and the commit's message. A changeset that
    /// changes nothing is `Nothing`; one the store refuses puts the save in
    /// question, as `QuestionKind::Refused`.
    ///
    /// `compared` is that the use case compared what it writes three ways
    /// (the `Comparison` that `three_way` gave it). Without it, a changeset
    /// that writes or deletes a file changed since the save was read puts the
    /// save in question, as a `QuestionKind::Clash` naming that file: the
    /// safety net of ADR 0001, section 2. Where what the save was read at
    /// can't be read, every file it writes or deletes that is there from
    /// elsewhere (in the server's commit the replay starts from) counts as
    /// changed, so a new record, or one an earlier save here wrote, is not
    /// put in question for it. With it, no file the changeset writes or
    /// deletes is looked at: a use case whose save writes several files
    /// compares each, or does not hand it back.
    Keep {
        changeset: Changeset,
        message: String,
        compared: Option<Comparison>,
    },
    /// What it asked is there already, or it changes nothing. It is dropped
    /// once the push is taken, as that may be so only because of saves before
    /// it not yet sent; until then it is to be tried.
    Nothing,
    /// The person is to be asked: the save is in question.
    Ask(Question),
}

/// What the person is asked about a save, in one outline wherever it is
/// raised (ADR 0001, section 4), and spelled so for a host: `kind` in lower
/// case, each field as `FieldClash` says, and `path`, `read_at` and
/// `depends_on` null where there are none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Question {
    pub kind: QuestionKind,
    /// Why, in the application's words.
    pub why: String,
    /// The path of the record it is about, if it is about one: the
    /// application's. A save in question is said to depend on an earlier one
    /// only by it.
    pub path: Option<String>,
    /// The fields where the save and what is there now differ, each with its
    /// three values, as `three_way` gave them. None for a question that is not
    /// of fields.
    pub fields: Vec<FieldClash>,
    /// The commit this was worked out at. The store's: set by the driver,
    /// whatever the application gives.
    pub read_at: Option<String>,
    /// The earlier save in question whose first commit wrote the record at
    /// `path`, by its id, if there is one: the nearest before it. None where
    /// that commit is not here, as after a `replace`. The store's: set by the
    /// driver, whatever the application gives.
    pub depends_on: Option<String>,
}

/// What kind of question it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum QuestionKind {
    /// Fields that the save and someone else changed differently.
    Clash,
    /// Cautions for the person to confirm.
    Cautions,
    /// The rules refuse it, or the store its changeset. Not a failure of the
    /// disk or the copy, which stops what was asked, and leaves the save as
    /// it was.
    Refused,
    /// The record it changes is gone.
    Gone,
}

/// What a replay came to.
#[derive(Debug, Default)]
pub struct ReplayedApart {
    /// Each save in question, in the order they were first saved, with what
    /// the application asks about it. Nothing keeps why: a later replay asks
    /// the application again.
    pub in_question: Vec<InQuestion>,
    /// Why the saves on the branch were not sent, if they were not: they wait,
    /// shown, and any that changed nothing wait to be tried again. `MovedOn`
    /// where the rounds ran out.
    pub not_sent: Option<Error>,
}

/// A save in question, and what the person is to be asked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InQuestion {
    /// The store's name for it (`WaitingSave::id`).
    pub save: String,
    pub question: Question,
}

/// What became of a save tried on a tip.
enum Tried {
    Kept(ObjectId),
    Nothing,
    Asked(Question),
}

impl GitStore {
    /// Have `app` replay a save on `tip`, built on the server's commit
    /// `there`, given what it was read at, and make its commit there, on no
    /// ref, if it fits; authored `authored`. A failure of the disk or the
    /// copy is an error, and not a question.
    #[allow(clippy::too_many_arguments)]
    fn try_on(
        &self,
        repo: &Repository,
        intent: &str,
        read_at: Option<ObjectId>,
        there: ObjectId,
        tip: ObjectId,
        authored: gix_date::Time,
        app: &impl Replay,
    ) -> Result<Tried> {
        let files = self.files();
        let read_at = match read_at {
            Some(id) if repo.has_commit(id)? => Some(id),
            _ => None,
        };
        let was = read_at.map(|id| files.at(id));
        let (changeset, message, compared) = match app.replay(intent, was.as_ref(), &files.at(tip))
        {
            Replayed::Keep {
                changeset,
                message,
                compared,
            } if !changeset.is_empty() => (changeset, message, compared),
            Replayed::Keep { .. } | Replayed::Nothing => return Ok(Tried::Nothing),
            Replayed::Ask(question) => return Ok(Tried::Asked(question)),
        };
        if compared.is_none() {
            if let Some(path) = changed_since(repo, &changeset, read_at, there, tip)? {
                return Ok(Tried::Asked(Question {
                    kind: QuestionKind::Clash,
                    why: format!(
                        "{path} was changed since the save was read, and the save did not \
                         compare it"
                    ),
                    path: Some(path),
                    fields: Vec::new(),
                    read_at: None,
                    depends_on: None,
                }));
            }
        }
        let times = (authored, gix_date::Time::now_local_or_utc());
        let made =
            save::commit_or_refused(repo, Some(tip), &changeset, &message, &self.settings, times)?;
        Ok(match made {
            Ok((id, _)) => Tried::Kept(id),
            Err(why) => Tried::Asked(Question {
                kind: QuestionKind::Refused,
                why,
                path: None,
                fields: Vec::new(),
                read_at: None,
                depends_on: None,
            }),
        })
    }

    /// Replay the saves waiting here over the server's newest files, apart,
    /// and send them: refresh; from the server's commit, have `app` replay
    /// each save in order, keeping those that fit as commits on no ref, and
    /// putting in question those it asks about, while the next is still
    /// tried; then move the branch once, and push. If the server's branch
    /// moved on meanwhile, do it all again, for up to `rounds` rounds (at
    /// least one).
    ///
    /// A save whose commit is on what is being built already (nothing changed
    /// under it) stands as it is, and `app` is not asked about it: so with the
    /// server's branch where it was, and none in question or to be tried, it
    /// is a push of the commits waiting.
    ///
    /// A push in doubt (`Waiting::in_doubt`) is settled first, by sending
    /// again: if that is `MovedOn`, the replay goes on. An error is a replay
    /// that stopped: the server could not be asked, the disk failed, or the
    /// saves and the copy disagree (`Waiting::disagreement`), which is the
    /// person's to decide. What is shown is then what was shown before it, or
    /// what it built, whole: the next replay goes on from either.
    pub fn replay_apart(
        &self,
        token: &str,
        rounds: u32,
        app: &impl Replay,
    ) -> Result<ReplayedApart> {
        self.url()?;
        if self.waiting()?.in_doubt {
            match self.send(token) {
                Ok(()) | Err(Error::MovedOn(_)) => {}
                Err(error) => return Err(error),
            }
        }
        let mut round = 1;
        loop {
            let replayed = self.replay_apart_once(token, app)?;
            if !matches!(replayed.not_sent, Some(Error::MovedOn(_))) || round >= rounds {
                return Ok(replayed);
            }
            round += 1;
        }
    }

    fn replay_apart_once(&self, token: &str, app: &impl Replay) -> Result<ReplayedApart> {
        self.refresh(token, &mut |_| {})?;
        let waiting = self.waiting()?;
        if let Some(why) = waiting.disagreement {
            return Err(Error::Other(format!(
                "{why}: start again from the server's records first"
            )));
        }
        // A repository with no commit has nothing to build on.
        if waiting.saves.is_empty() {
            return Ok(ReplayedApart::default());
        }
        let (in_question, nothing) = {
            let _held = self.place.enter();
            self.is_ours()?;
            let repo = Repository::open(&self.place.copy)?;
            let mut saves = self.saves(&repo)?;
            let there = saves.settled()?;
            // A push that may still land, as the server's branch is where it
            // would move it from: built again, its saves could be sent twice.
            // Unless none of its commits is here (the chain is empty, as after
            // a `replace`): `send` could never settle it, and what is built is
            // pushed from the same commit, so the server takes one of the two
            // at most; if the old one lands, the next round finds each save
            // there already. It stays noted until a push is noted over it.
            if saves.record.unconfirmed.is_some() && !saves.chain.is_empty() {
                return Err(Error::Other(
                    "saves sent from here may still reach the server: send them again first"
                        .to_string(),
                ));
            }
            let built = self.noting_damage(self.build(&repo, &mut saves, there, app))?;
            drop(repo);
            self.pack_loose();
            built
        };
        let not_sent = self.send(token).err();
        // Not before: they may be there only because of saves sent with it.
        // The push was taken: a failure here is logged, not answered, so that
        // the questions of the round are still shown. The saves that changed
        // nothing wait, to be tried, and are dropped by the next replay sent.
        if not_sent.is_none() && !nothing.is_empty() {
            step("replay apart: sent");
            let dropped = (|| -> Result<()> {
                let _held = self.place.enter();
                let repo = Repository::open(&self.place.copy)?;
                let mut saves = self.saves(&repo)?;
                saves.settled()?;
                let record = &mut saves.record;
                record.saves.retain(|save| {
                    save.commit.is_some() || save.in_question || !nothing.contains(&save.id)
                });
                if record.saves.is_empty() {
                    record.backed_up = record.backed_up.max(record.fetched);
                }
                record.write(&self.place.waiting)
            })();
            if let Err(error) = dropped {
                log::warn!("could not drop the saves that changed nothing; the next will: {error}");
            }
        }
        Ok(ReplayedApart {
            in_question,
            not_sent,
        })
    }

    /// From `there`, the server's commit, replay each save in order on a tip
    /// built on no ref, then, in one journaled write, note the saves as they
    /// stand and move the branch to the tip. Answers the saves in question,
    /// and the names of those that changed nothing.
    fn build(
        &self,
        repo: &Repository,
        saves: &mut Saves,
        there: ObjectId,
        app: &impl Replay,
    ) -> Result<(Vec<InQuestion>, Vec<String>)> {
        let before = saves.record.saves.clone();
        let mut tip = there;
        let mut in_question = Vec::new();
        let mut nothing = Vec::new();
        let mut earlier = Vec::new();
        for save in &mut saves.record.saves {
            let commit = save.commit.as_deref().and_then(commit_id);
            let commit = commit.filter(|id| repo.has(*id));
            if let Some(id) = commit {
                if repo.commit(id)?.1.first() == Some(&tip) {
                    tip = id;
                    continue;
                }
            }
            let read_at = save.read_at.as_deref().and_then(commit_id);
            let authored = save.saved.into();
            match self.try_on(repo, &save.intent, read_at, there, tip, authored, app)? {
                Tried::Kept(id) => {
                    tip = id;
                    save.commit = Some(id.to_string());
                    (save.in_question, save.depends_on) = (false, None);
                }
                Tried::Nothing => {
                    save.commit = None;
                    (save.in_question, save.depends_on) = (false, None);
                    nothing.push(save.id.clone());
                }
                Tried::Asked(question) => {
                    let question = asked(repo, question, tip, &earlier)?;
                    save.commit = None;
                    save.in_question = true;
                    save.depends_on = question.depends_on.clone();
                    earlier.push(save.id.clone());
                    in_question.push(InQuestion {
                        save: save.id.clone(),
                        question,
                    });
                }
            }
        }
        if tip == saves.tip && saves.record.saves == before {
            return Ok((in_question, nothing));
        }
        step("replay apart: built");
        // The saves as they stand, with the journal, then the server's ref
        // and the branch, then the saves without it. Stopped before the
        // journal, nothing shows; after it, the next use finishes it.
        let record = &mut saves.record;
        record.journal = Some(journal(Writer::Replay, tip, there, None));
        record.write(&self.place.waiting)?;
        step("replay apart: journal written");
        if let Err(error) = move_refs(repo, &saves.branch, there, tip) {
            log::warn!("could not show the saves replayed; the next use will: {error}");
            return Ok((in_question, nothing));
        }
        step("replay apart: branch moved");
        record.journal = None;
        if let Err(error) = record.write(&self.place.waiting) {
            log::warn!("could not note that the saves were replayed; the next use will: {error}");
        }
        Ok((in_question, nothing))
    }
}

/// A question as the store gives it: worked out at `tip`, and depending on
/// the nearest of the saves in question before it (`earlier`, in order) whose
/// first commit wrote the record it is about.
fn asked(
    repo: &Repository,
    mut question: Question,
    tip: ObjectId,
    earlier: &[String],
) -> Result<Question> {
    question.read_at = Some(tip.to_string());
    question.depends_on = None;
    if let Some(path) = question.path.as_deref() {
        for id in earlier.iter().rev() {
            if wrote(repo, id, path)? {
                question.depends_on = Some(id.clone());
                break;
            }
        }
    }
    Ok(question)
}

/// Whether a save's first commit (its id) wrote or deleted the file at
/// `path`: false where that commit is not here, as after a `replace`.
fn wrote(repo: &Repository, save: &str, path: &str) -> Result<bool> {
    let Some(id) = commit_id(save).filter(|id| repo.has(*id)) else {
        return Ok(false);
    };
    let (_, parents, _) = repo.commit(id)?;
    let before = match parents.first() {
        Some(parent) => file_at(repo, *parent, path)?,
        None => None,
    };
    Ok(file_at(repo, id, path)? != before)
}

/// The first file a changeset writes or deletes that changed between
/// `read_at` and `tip`. Where `read_at` can't be read (none), each that is
/// there from elsewhere, in the server's commit `there` that `tip` was built
/// on, counts as changed: one only an earlier save on `tip` wrote is the
/// person's own.
fn changed_since(
    repo: &Repository,
    changeset: &Changeset,
    read_at: Option<ObjectId>,
    there: ObjectId,
    tip: ObjectId,
) -> Result<Option<String>> {
    let writes = changeset.writes.iter().map(|file| &file.path);
    for path in writes.chain(&changeset.deletes) {
        let changed = match read_at {
            Some(read_at) => file_at(repo, read_at, path)? != file_at(repo, tip, path)?,
            None => file_at(repo, there, path)?.is_some(),
        };
        if changed {
            return Ok(Some(path.clone()));
        }
    }
    Ok(None)
}
