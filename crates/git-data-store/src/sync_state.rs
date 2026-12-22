// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! One sync state for a host to show: what the copy here is and what waits,
//! put together (git-data-store#50, for pilot-logbook#520).

use crate::{CopyHere, Error, GitStore, Result, Waiting, CANT_BE_TOLD};

/// What a host shows of the copy here and its saves (`GitStore::sync_state`):
/// one state, and beside it, whichever it is, the counts and times. Spelled so
/// for a host, the state by its name in `state` and each other field by its
/// own, null where there is none:
///
/// ```json
/// { "state": "disagreement", "why": "…", "waiting": 2, "in_question": 0,
///   "fetched": 1765800000, "backed_up": 1765700000 }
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
    /// When the server's branch was last fetched, in seconds since 1970
    /// (`Waiting::fetched`).
    pub fetched: Option<i64>,
    /// When the server last held every save made here, as far as is known,
    /// in seconds since 1970 (`Waiting::backed_up`).
    pub backed_up: Option<i64>,
}

/// Which state the copy here and its saves are in: the first of these that
/// holds, in this order, but that a repository's copy that is damaged is
/// `Damaged` only after a disagreement, which says what is at stake. Spelled for a host in snake case: `"damaged"`,
/// `"none"`, `"on_this_device"`, `"disagreement"` (with `"why"`),
/// `"in_doubt"`, `"in_question"`, `"waiting"` and `"synced"`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum SyncStateKind {
    /// The copy here is damaged (`CopyHere::Damaged`, or a repository's that a
    /// refresh would refuse as `Error::Damaged` before it fetched anything).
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
    /// The state of what is here, and of what waits for it. `sound` is
    /// whether a repository's copy is not damaged (`GitStore::look_over`).
    fn of(here: CopyHere, sound: bool, waiting: Waiting) -> SyncState {
        let to_send = waiting.saves.iter().filter(|save| save.committed).count();
        let in_question = waiting.saves.len() - to_send;
        let state = match here {
            CopyHere::Damaged => SyncStateKind::Damaged,
            CopyHere::None => SyncStateKind::None,
            CopyHere::Started => SyncStateKind::OnThisDevice,
            // With saves waiting over a copy that can't be read, that it
            // can't be read is the disagreement, which says what is at stake.
            // With none noted, that it is damaged says as much.
            CopyHere::Repository => match waiting.disagreement {
                Some(why) if why == CANT_BE_TOLD => SyncStateKind::Damaged,
                Some(why) => SyncStateKind::Disagreement { why },
                None if !sound => SyncStateKind::Damaged,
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
    /// read). A repository's copy is `damaged` where a refresh would refuse it
    /// so before fetching (git-data-store#59), after a disagreement, which
    /// `waiting` says where saves wait over one that can't be read; one
    /// fetched from a repository with no commit yet is not. No file is read
    /// but the last commit's first directory, so damage that only a refresh
    /// comes upon, in a file or the history, is not told here. Where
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
        let sound = match (here, &self.settings.repo_url) {
            // As a refresh finds it before it fetches, so that the two agree.
            (CopyHere::Repository, Some(url)) => match self.look_over(url) {
                Err(Error::Damaged { .. }) => false,
                looked => looked.map(|_| true)?,
            },
            _ => true,
        };
        Ok(SyncState::of(here, sound, waiting))
    }
}
