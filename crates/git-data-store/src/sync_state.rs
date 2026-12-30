// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! One sync state for a host to show: what the copy here is and what waits,
//! put together (git-data-store#50, for pilot-logbook#520).

use crate::files::Reading;
use crate::repository;
use crate::{CopyHere, Error, GitStore, Result, Waiting};

/// What a host shows of the copy here and its saves (`GitStore::sync_state`):
/// one state, and beside it, whichever it is, the counts and times. Spelled so
/// for a host, the state by its name in `state` and each other field by its
/// own, null where there is none:
///
/// ```json
/// { "state": "disagreement", "why": "…", "waiting": 2, "in_question": 0,
///   "asks": 0, "fetched": 1765800000, "backed_up": 1765700000 }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SyncState {
    /// The first state that holds, in the order of `SyncStateKind`.
    #[serde(flatten)]
    pub state: SyncStateKind,
    /// How many saves are commits here, to be sent.
    pub waiting: usize,
    /// How many saves are in question, or wait to be tried.
    pub in_question: usize,
    /// How many of those are in question, and need the person's answer
    /// (git-data-store#96), which can be given only once the state allows it:
    /// not under a disagreement, nor with no copy. A save to be tried that
    /// can't be replayed is not counted, though it may wait for the person to
    /// drop it: a host learns of it only from `Error::ReplayFailed`.
    pub asks: usize,
    /// When the server's branch was last fetched, in seconds since 1970
    /// (`Waiting::fetched`).
    pub fetched: Option<i64>,
    /// When the server last held every save made here, as far as is known,
    /// in seconds since 1970 (`Waiting::backed_up`).
    pub backed_up: Option<i64>,
}

/// Which state the copy here and its saves are in: the first of these that
/// holds, in this order, but that a repository's copy that can't be read is
/// `Damaged` only after a disagreement, which says what is at stake. Spelled for a host in snake case: `"damaged"`,
/// `"none"`, `"on_this_device"`, `"disagreement"` (with `"why"`),
/// `"in_doubt"`, `"in_question"`, `"waiting"` and `"synced"`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum SyncStateKind {
    /// The copy here can't be read (`CopyHere::Damaged`, or a repository's
    /// whose branch can't be read).
    Damaged,
    /// There is no copy (`CopyHere::None`).
    None,
    /// A copy started on the device, with no repository (`CopyHere::Started`).
    OnThisDevice,
    /// The saves waiting and the copy disagree, with why
    /// (`Waiting::disagreement`).
    Disagreement { why: String },
    /// A send may still arrive (`Waiting::in_doubt`).
    InDoubt,
    /// A save is in question, or waits to be tried.
    InQuestion,
    /// Saves are commits here, to be sent.
    Waiting,
    /// A repository's copy with nothing waiting.
    Synced,
}

impl SyncState {
    /// The state of what is here, and of what waits for it. `readable` is
    /// whether a repository's copy can be read (`GitStore::can_be_read`).
    fn of(here: CopyHere, readable: bool, waiting: Waiting) -> SyncState {
        let to_send = waiting.saves.iter().filter(|save| save.committed).count();
        let in_question = waiting.saves.len() - to_send;
        let asks = waiting.saves.iter().filter(|save| save.in_question).count();
        let state = match here {
            CopyHere::Damaged => SyncStateKind::Damaged,
            CopyHere::None => SyncStateKind::None,
            CopyHere::Started => SyncStateKind::OnThisDevice,
            // With saves waiting over a copy that can't be read, that it
            // can't be read is the disagreement, which says what is at stake.
            CopyHere::Repository => match waiting.disagreement {
                Some(why) => SyncStateKind::Disagreement { why },
                None if !readable => SyncStateKind::Damaged,
                None if waiting.in_doubt => SyncStateKind::InDoubt,
                None if in_question > 0 => SyncStateKind::InQuestion,
                None if to_send > 0 => SyncStateKind::Waiting,
                None => SyncStateKind::Synced,
            },
        };
        SyncState {
            state,
            waiting: to_send,
            in_question,
            asks,
            fetched: waiting.fetched,
            backed_up: waiting.backed_up,
        }
    }
}

impl GitStore {
    /// The one sync state a host shows (git-data-store#50): what the copy here
    /// is (`copy_here`) and what waits for it (`waiting`), read together under
    /// the place's lock, so that it never mixes a copy from before a call with
    /// what waits after it. A host asks this for what to show, and the two
    /// calls for the detail.
    ///
    /// A copy that is damaged or started here has no saves kept beside it (with
    /// them it would be a repository's, `copy_here`), so nothing waits and
    /// nothing was fetched, whatever the settings name. With no copy, or a
    /// repository's, what waits is `waiting`'s, and so are its refusals: so
    /// with no copy it is `none` where nothing of a repository's is kept, and
    /// an error where saves of one are kept that `none` would hide (a store
    /// with no address, another repository's saves, a file that can't be
    /// read). A repository's copy that can't be read is `damaged`, after a
    /// disagreement, which `waiting` says where saves wait over it; one
    /// fetched from a repository with no commit yet can be read, as none. Where
    /// the disk won't say (whether a file is there, or what the branch, its
    /// commit or a server's ref is), that is the error, never a state: damage
    /// alone is `damaged` (`Error::Damaged` against the system's errors).
    ///
    /// Asked from within another call over the copy, on its thread (a
    /// refresh's `Progress`, `in_place_of`'s `intent`), it is an error, as
    /// `copy_here` is, and does not wait for that call for ever.
    pub fn sync_state(&self) -> Result<SyncState> {
        self.not_from_within()?;
        let _held = self.place.enter();
        let here = self.what_is_here()?;
        let waiting = match here {
            CopyHere::Damaged | CopyHere::Started => Waiting::default(),
            CopyHere::None | CopyHere::Repository => self.waiting_here()?,
        };
        let readable = here != CopyHere::Repository || self.can_be_read()?;
        Ok(SyncState::of(here, readable, waiting))
    }

    /// Whether a repository's copy can be read: on a branch at a commit whose
    /// files can be read, or at none where it has no ref of a server's branch,
    /// as when it was fetched from a repository with no commit yet. A branch
    /// at none, or `HEAD` on one that is not there, where the server had a
    /// commit, was lost; and a branch at a commit, or files, that can't be
    /// read is damage, with a server's ref or none; so is a branch at none
    /// whose server's refs are kept in what is damaged (`refs/remotes/origin`
    /// a file, `packed-refs` a directory). Damage is `false`; where
    /// the system fails to say, it is the error (`Error::over_the_copy`).
    pub(crate) fn can_be_read(&self) -> Result<bool> {
        Ok(match self.files().reading()? {
            Reading::Usable => true,
            Reading::AtNone => match repository::holds_a_servers_ref(&self.place.copy) {
                Ok(holds) => !holds,
                Err(Error::Damaged(_)) => false,
                Err(error) => return Err(error),
            },
            Reading::Damaged => false,
        })
    }
}
