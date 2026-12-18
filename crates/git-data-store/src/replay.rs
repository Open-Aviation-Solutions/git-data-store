// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Replaying the saves waiting through the application's use cases
//! (pilot-logbook#440): a driver over the store's own calls, which writes
//! nothing itself.

use crate::{Changeset, Error, Files, GitStore, Result, WaitingSave};

/// How many rounds to give `GitStore::replay`, unless there is a reason for
/// another number.
pub const REPLAY_ROUNDS: u32 = 3;

/// The application's part in a replay: its use cases.
pub trait Replay {
    /// Run the save's use case again, from its `intent` and with the ids it made
    /// the first time, over the files as they are now: the server's, and the
    /// saves before it kept again. It is asked again for the same save in a
    /// later round, so only its last answer stands.
    ///
    /// Everything else asked of the store's directory waits until this
    /// answers, so it must ask nothing of a store itself.
    fn replay(&mut self, files: &Files, save: &WaitingSave) -> Replayed;
}

/// What became of a save's use case, run again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Replayed {
    /// It fits: to be kept in the save's place. `intent` is what is kept as
    /// its intent, the same again unless the application changed it. With a
    /// changeset that changes nothing, it is dropped, as `SentAlready`; with
    /// one the store refuses, it is held, as `Held`.
    Keep {
        changeset: Changeset,
        message: String,
        intent: String,
    },
    /// There is nothing to do, or the records with its ids are there already.
    /// It is dropped once the saves kept before it are sent, as that may be so
    /// only because of them; until then it waits.
    SentAlready,
    /// It no longer fits, and why. It waits, and so does every save after it,
    /// none of which is asked about: each was made over files that had it.
    Held(String),
}

/// What a replay came to. With neither, nothing waits.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Replays {
    /// The save that no longer fits, which every save after it waits behind.
    pub held: Option<Held>,
    /// Why the saves kept again were not sent, if they were not: they are
    /// commits here, shown and waiting, and any with nothing to do wait to be
    /// asked about again. `MovedOn` where the rounds ran out.
    pub not_sent: Option<Error>,
}

/// A save held, for the person to decide on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Held {
    /// The store's name for it (`WaitingSave::id`).
    pub save: String,
    /// Why, as the application said, or the store of its changeset.
    pub why: String,
}

impl GitStore {
    /// Replay the saves waiting here over the server's newest files, and send
    /// them: refresh, start again, have `app` run each save's use case again,
    /// in order, and send those kept in one push. If the server's branch moved
    /// on meanwhile, do it all again, for up to `rounds` rounds (at least one).
    ///
    /// An error is a replay that stopped part-way: the server could not be
    /// asked, or the disk failed. No save is lost by it, and `waiting` says
    /// how each then stands. It is also one, with no save asked about:
    /// - while a push is in doubt (`Waiting::in_doubt`), as `start_again` is
    ///   refused. A save kept while the server could not be reached leaves
    ///   one. `send` first; if that succeeds or is `MovedOn`, replay what
    ///   still waits;
    /// - while the saves and the copy disagree (`Waiting::disagreement`), as
    ///   the person decides that: `start_again`, once they have, then replay.
    pub fn replay(&self, token: &str, rounds: u32, app: &mut impl Replay) -> Result<Replays> {
        let mut round = 1;
        loop {
            let replays = self.replay_once(token, app)?;
            if !matches!(replays.not_sent, Some(Error::MovedOn(_))) || round >= rounds {
                return Ok(replays);
            }
            round += 1;
        }
    }

    fn replay_once(&self, token: &str, app: &mut impl Replay) -> Result<Replays> {
        self.refresh(token, &mut |_| {})?;
        // `start_again` would settle it by dropping commits no save names.
        let waiting = self.waiting()?;
        if let Some(why) = waiting.disagreement {
            return Err(Error::Other(format!(
                "{why}: start again from the server's records first"
            )));
        }
        // A repository with no commit has nowhere to start again from.
        if waiting.saves.is_empty() {
            return Ok(Replays::default());
        }
        let mut held = None;
        let mut dropped = Vec::new();
        // Refused while a push is in doubt.
        for save in self.start_again()? {
            let replayed = {
                let _held = self.place.enter();
                app.replay(&self.shown_files()?, &save)
            };
            let refused = match replayed {
                Replayed::Keep {
                    changeset,
                    message,
                    intent,
                } if !changeset.is_empty() => {
                    // With no token: they are sent together, below.
                    match self.keep(None, &changeset, &message, &intent, None, Some(&save.id)) {
                        Ok(_) => None,
                        // A changeset refused, or the disk's: the store doesn't
                        // say which. Held, the save waits, and those before it go.
                        Err(Error::Other(why)) => Some(why),
                        Err(error) => return Err(error),
                    }
                }
                Replayed::Keep { .. } | Replayed::SentAlready => {
                    dropped.push(save.id.clone());
                    None
                }
                Replayed::Held(why) => Some(why),
            };
            if let Some(why) = refused {
                held = Some(Held { save: save.id, why });
                break;
            }
        }
        // With none kept, nothing is asked of the server.
        let not_sent = self.send(token).err();
        // Not before: they may rest on saves that were kept here alone.
        if not_sent.is_none() {
            for id in &dropped {
                self.sent_already(id)?;
            }
        }
        Ok(Replays { held, not_sent })
    }
}
