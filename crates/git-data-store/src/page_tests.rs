// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What the page package (`web/`, ADR 0002) reads of this crate, as this crate
//! spells it: written to `web/tests/from-the-crate.json`, which the package's
//! own tests hold its types and words to.

use std::path::Path;
use std::{env, fs, iter};

use crate::{Error, SyncState, SyncStateKind};

/// Every state, each found from the one before it, so that a new one stops
/// this compiling until it is given its place.
fn next_state(state: &SyncStateKind) -> Option<SyncStateKind> {
    use SyncStateKind::*;
    Some(match state {
        Damaged => None,
        None => OnThisDevice,
        OnThisDevice => Disagreement {
            why: "made up".to_string(),
        },
        Disagreement { .. } => InDoubt,
        InDoubt => InQuestion,
        InQuestion => Waiting,
        Waiting => Synced,
        Synced => return Option::None,
    })
}

/// Every kind of failure, the same.
fn next_error(error: &Error) -> Option<Error> {
    use Error::*;
    let (why, url) = (String::new, String::new);
    Some(match error {
        MovedOn(_) => NotTaken(why()),
        NotTaken(_) => TokenRefused(why()),
        TokenRefused(_) => Unreachable(why()),
        Unreachable(_) => Certificate(why()),
        Certificate(_) => Damaged(why()),
        Damaged(_) => NoRepository(why()),
        NoRepository(_) => HasOtherHistory(why()),
        HasOtherHistory(_) => Connecting {
            url: url(),
            why: why(),
        },
        Connecting { .. } => Disconnecting {
            url: url(),
            why: why(),
        },
        Disconnecting { .. } => ReplayFailed {
            save: None,
            why: why(),
        },
        ReplayFailed { .. } => SavesNotInHistory {
            saves: 1,
            why: why(),
        },
        SavesNotInHistory { .. } => OtherRepository(why()),
        OtherRepository(_) => NoCopy(why()),
        NoCopy(_) => Disagreement(why()),
        Disagreement(_) => InDoubt(why()),
        InDoubt(_) => NotOnServersBranch(why()),
        NotOnServersBranch(_) => CommitNotHere(why()),
        CommitNotHere(_) => Disk(why()),
        Disk(_) => Other(why()),
        Other(_) => return None,
    })
}

#[test]
fn the_page_package_reads_what_this_crate_spells() {
    let states: Vec<String> = iter::successors(Some(SyncStateKind::Damaged), next_state)
        .map(|state| SyncState {
            state,
            waiting: 1,
            in_question: 2,
            asks: 1,
            fetched: Some(1_765_800_000),
            backed_up: None,
        })
        .map(|state| serde_json::to_string(&state).unwrap())
        .collect();
    let kinds: Vec<&str> = iter::successors(Some(Error::MovedOn(String::new())), next_error)
        .map(|error| error.kind())
        .collect();
    let spelled = format!(
        "{{\n  \"error_kinds\": {},\n  \"sync_states\": [\n    {}\n  ]\n}}\n",
        serde_json::to_string(&kinds).unwrap(),
        states.join(",\n    ")
    );

    let web = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web");
    if !web.exists() {
        // The crate as it is published, which holds no page.
        return;
    }
    let file = web.join("tests/from-the-crate.json");
    if env::var_os("WRITE_FROM_THE_CRATE").is_some() {
        fs::write(&file, &spelled).unwrap();
    }
    assert!(
        fs::read_to_string(&file).unwrap_or_default() == spelled,
        "web/tests/from-the-crate.json is not what the crate spells: `make web-spelling` writes it"
    );
}
