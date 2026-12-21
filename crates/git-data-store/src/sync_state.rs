// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! One sync state for a host to show: what the copy here is and what waits,
//! put together (git-data-store#50, for pilot-logbook#520).

use crate::{CopyHere, GitStore, Result, Waiting};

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
/// holds, in this order. Spelled for a host in snake case: `"damaged"`,
/// `"none"`, `"on_this_device"`, `"disagreement"` (with `"why"`),
/// `"in_doubt"`, `"in_question"`, `"waiting"` and `"synced"`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum SyncStateKind {
    /// The copy here can't be read (`CopyHere::Damaged`).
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
    /// The state of what is here, and of what waits for it.
    fn of(here: CopyHere, waiting: Waiting) -> SyncState {
        let to_send = waiting.saves.iter().filter(|save| save.committed).count();
        let in_question = waiting.saves.len() - to_send;
        let state = match here {
            CopyHere::Damaged => SyncStateKind::Damaged,
            CopyHere::None => SyncStateKind::None,
            CopyHere::Started => SyncStateKind::OnThisDevice,
            CopyHere::Repository => match waiting.disagreement {
                Some(why) => SyncStateKind::Disagreement { why },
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
    /// repository's, what waits is `waiting`'s, and so are its refusals: a
    /// store with no address over a repository's copy, another repository's
    /// copy or saves, and the rest. Where the disk won't say whether a file is
    /// there, that is the error, never a state.
    pub fn sync_state(&self) -> Result<SyncState> {
        let _held = self.place.enter();
        let here = self.what_is_here()?;
        let waiting = match here {
            CopyHere::Damaged | CopyHere::Started => Waiting::default(),
            CopyHere::None | CopyHere::Repository => self.waiting_here()?,
        };
        Ok(SyncState::of(here, waiting))
    }
}
