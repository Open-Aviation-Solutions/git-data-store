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

use crate::save;
use crate::waiting::Writer;
use crate::{
    commit_id, journal, move_refs, step, Changeset, Error, FieldClash, Files, GitStore, Result,
    Saves,
};

use gix_hash::ObjectId;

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
    Keep {
        changeset: Changeset,
        message: String,
    },
    /// What it asked is there already, or it changes nothing. It is dropped
    /// once the push is taken, as that may be so only because of saves before
    /// it not yet sent; until then it is to be tried.
    Nothing,
    /// The person is to be asked: the save is in question.
    Ask(Question),
}

/// What the person is asked about a save, in one outline wherever it is
/// raised (ADR 0001, section 4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub kind: QuestionKind,
    /// Why, in the application's words.
    pub why: String,
    /// The fields where the save and what is there now differ, each with its
    /// three values, as `three_way` gave them. None for a question that is not
    /// of fields.
    pub fields: Vec<FieldClash>,
    /// The commit this was worked out at. The store's: set by the driver,
    /// whatever the application gives.
    pub read_at: Option<String>,
    /// The earlier save in question that this one came after, by its id, if
    /// there is one. The store's: set by the driver, whatever the application
    /// gives.
    pub depends_on: Option<String>,
}

/// What kind of question it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuestionKind {
    /// Fields that the save and someone else changed differently.
    Clash,
    /// Cautions for the person to confirm.
    Cautions,
    /// The rules refuse it, or the store its changeset.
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
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InQuestion {
    /// The store's name for it (`WaitingSave::id`).
    pub save: String,
    pub question: Question,
}

impl GitStore {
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
        let files = self.files();
        let before = saves.record.saves.clone();
        let mut tip = there;
        let mut in_question = Vec::new();
        let mut nothing = Vec::new();
        let mut last_in_question: Option<String> = None;
        let now = gix_date::Time::now_local_or_utc();
        for save in &mut saves.record.saves {
            let commit = save.commit.as_deref().and_then(commit_id);
            let commit = commit.filter(|id| repo.has(*id));
            if let Some(id) = commit {
                if repo.commit(id)?.1.first() == Some(&tip) {
                    tip = id;
                    continue;
                }
            }
            let was = match save.read_at.as_deref().and_then(commit_id) {
                Some(id) if repo.has_commit(id)? => Some(files.at(id)),
                _ => None,
            };
            let asked = match app.replay(&save.intent, was.as_ref(), &files.at(tip)) {
                Replayed::Keep { changeset, message } if !changeset.is_empty() => {
                    let times = (save.saved.into(), now);
                    match save::commit(repo, Some(tip), &changeset, &message, &self.settings, times)
                    {
                        Ok((id, _)) => {
                            tip = id;
                            save.commit = Some(id.to_string());
                            (save.in_question, save.depends_on) = (false, None);
                            None
                        }
                        // A changeset refused, or the disk's: the store doesn't
                        // say which. It waits, and is tried again by the next.
                        Err(Error::Other(why)) => Some(Question {
                            kind: QuestionKind::Refused,
                            why,
                            fields: Vec::new(),
                            read_at: None,
                            depends_on: None,
                        }),
                        Err(error) => return Err(error),
                    }
                }
                Replayed::Keep { .. } | Replayed::Nothing => {
                    save.commit = None;
                    (save.in_question, save.depends_on) = (false, None);
                    nothing.push(save.id.clone());
                    None
                }
                Replayed::Ask(question) => Some(question),
            };
            if let Some(mut question) = asked {
                question.read_at = Some(tip.to_string());
                question.depends_on = last_in_question.clone();
                save.commit = None;
                save.in_question = true;
                save.depends_on = question.depends_on.clone();
                last_in_question = Some(save.id.clone());
                in_question.push(InQuestion {
                    save: save.id.clone(),
                    question,
                });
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
