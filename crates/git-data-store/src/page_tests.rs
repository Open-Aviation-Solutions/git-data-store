// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What the page package (`web/`, ADR 0002) reads of this crate, as this crate
//! spells it: written to `web/tests/from-the-crate.json`, which the package's
//! own tests hold its types and words to, and which of its calls put a new
//! copy in the place of a damaged one, which the page is to ask about first.

use std::path::Path;
use std::{env, fs};

use serde_json::{json, Value};

use crate::testing::{fetched, git, keep, refresh, writes, Server, MAY_WRITE};
use crate::{Error, Files, GitStore, Replay, Replayed, SyncState, SyncStateKind};

/// One of each variant. A new one stops this compiling until it is listed,
/// and each listed is to be of the variant it is listed for.
macro_rules! every {
    ($of:ty: $($variant:pat => $made:expr),+ $(,)?) => {{
        let _listed = |one: &$of| match one { $($variant => ()),+ };
        vec![$({
            let made: $of = $made;
            assert!(matches!(made, $variant), "{made:?} is listed for another");
            made
        }),+]
    }};
}

fn every_state() -> Vec<SyncStateKind> {
    use SyncStateKind::*;
    every![SyncStateKind:
        Damaged => Damaged,
        None => None,
        OnThisDevice => OnThisDevice,
        Disagreement { .. } => Disagreement { why: "made up".to_string() },
        InDoubt => InDoubt,
        InQuestion => InQuestion,
        Waiting => Waiting,
        Synced => Synced,
    ]
}

fn every_error() -> Vec<Error> {
    use Error::*;
    let (why, url) = (String::new, String::new);
    every![Error:
        MovedOn(_) => MovedOn(why()),
        NotTaken(_) => NotTaken(why()),
        TokenRefused(_) => TokenRefused(why()),
        Unreachable(_) => Unreachable(why()),
        Certificate(_) => Certificate(why()),
        Damaged(_) => Damaged(why()),
        NoRepository(_) => NoRepository(why()),
        HasOtherHistory(_) => HasOtherHistory(why()),
        Connecting { .. } => Connecting { url: url(), why: why() },
        Disconnecting { .. } => Disconnecting { url: url(), why: why() },
        ReplayFailed { .. } => ReplayFailed { save: None, why: why() },
        SavesNotInHistory { .. } => SavesNotInHistory { saves: 1, why: why() },
        OtherRepository(_) => OtherRepository(why()),
        NoCopy(_) => NoCopy(why()),
        Disagreement(_) => Disagreement(why()),
        InDoubt(_) => InDoubt(why()),
        NotOnServersBranch(_) => NotOnServersBranch(why()),
        CommitNotHere(_) => CommitNotHere(why()),
        Disk(_) => Disk(why()),
        Other(_) => Other(why()),
    ]
}

/// A use case for which every save comes to nothing.
struct ToNothing;

impl Replay for ToNothing {
    fn replay(&self, _: &str, _: Option<&Files>, _: &Files) -> Replayed {
        Replayed::Nothing
    }
}

type Call = fn(&GitStore) -> crate::Result<()>;

/// The calls a host makes over a copy, but for those that only read it, answer
/// or drop a save, or connect or disconnect.
const CALLS: [(&str, Call); 8] = [
    ("refresh", refresh),
    ("refresh_if, not accepted", |store| {
        let refuse = |_: &Files| Err(Error::Other("made up".to_string()));
        store.refresh_if(MAY_WRITE, refuse, &mut |_| {})
    }),
    ("replay_apart", |store| {
        store.replay_apart(MAY_WRITE, 1, &ToNothing).map(drop)
    }),
    ("send", |store| store.send(MAY_WRITE)),
    ("start_again", |store| store.start_again().map(drop)),
    ("put", |store| {
        let change = writes(&[("put.json", "{}")]);
        keep(store, Some(MAY_WRITE), &change, "put", "put", None).map(drop)
    }),
    ("apply", |store| {
        let change = writes(&[("applied.json", "{}")]);
        store.apply(MAY_WRITE, &change, "apply").map(drop)
    }),
    ("changed_elsewhere", |store| {
        store.changed_elsewhere(MAY_WRITE).map(drop)
    }),
];

type Damage = fn(&Path);

const DAMAGES: [(&str, Damage); 4] = [
    ("the branch is lost", |copy| {
        git(copy, &["update-ref", "-d", "refs/heads/main"]);
    }),
    ("a save met it", |copy| {
        fs::write(copy.join(crate::DAMAGED), "").unwrap()
    }),
    ("the address can't be read", |copy| {
        fs::write(copy.join("config"), "[core").unwrap()
    }),
    ("only a fetch meets it", |copy| {
        let id = git(copy, &["rev-parse", "refs/remotes/origin/main:here.json"]);
        let (directory, file) = id.trim().split_at(2);
        fs::remove_file(copy.join("objects").join(directory).join(file)).unwrap()
    }),
];

/// For each damage, with a save waiting and with none: what a host can know of
/// it beforehand, and the calls that put a new copy in its place unasked.
fn over_a_damaged_copy() -> Vec<Value> {
    let mut rows = Vec::new();
    for (damage, break_it) in DAMAGES {
        for waits in [false, true] {
            let mut known = None;
            let mut replaced_by = Vec::new();
            for (call, make) in CALLS {
                let server = Server::start();
                let (store, root) = fetched(&server.url());
                let here = writes(&[("here.json", "{}")]);
                store.apply(MAY_WRITE, &here, "here").unwrap();
                if waits {
                    let kept = writes(&[("kept.json", "{\"kept\": 1}")]);
                    keep(&store, None, &kept, "kept", "kept", None).unwrap();
                }
                let copy = root.path().join("copy");
                break_it(&copy);
                let state = store.sync_state();
                let now = json!({
                    "damage": damage,
                    "state": state.as_ref().ok().map(|state| json!(state)["state"].clone()),
                    "unread": state.as_ref().err().map(|error| error.kind()),
                    "waiting_unread": store.waiting().err().map(|error| error.kind()),
                    "saves": usize::from(waits),
                    "commit_read": store.commit().is_ok(),
                    "may_disconnect": store.may_disconnect().err().map(|error| error.kind()),
                });
                assert_eq!(known.get_or_insert(now.clone()), &now);
                fs::write(copy.join("the old one"), "").unwrap();
                let _ = make(&store);
                if !copy.join("the old one").exists() {
                    replaced_by.push(call);
                }
            }
            let mut row = known.unwrap();
            row["replaced_by"] = json!(replaced_by);
            rows.push(row);
        }
    }
    rows
}

#[test]
fn the_page_package_reads_what_this_crate_spells() {
    // Each time set in one state and null in the next.
    let times = [Some(1_765_800_000), None];
    let states: Vec<Value> = (every_state().into_iter().zip(0..))
        .map(|(state, n)| SyncState {
            state,
            waiting: 1,
            in_question: 2,
            asks: 1,
            fetched: times[n % 2],
            backed_up: times[(n + 1) % 2],
        })
        .map(|state| json!(state))
        .collect();
    let kinds: Vec<&str> = every_error().iter().map(Error::kind).collect();
    let lines = |rows: Vec<Value>| {
        let rows: Vec<String> = rows.iter().map(Value::to_string).collect();
        rows.join(",\n    ")
    };
    let spelled = format!(
        "{{\n  \"error_kinds\": {},\n  \"sync_states\": [\n    {}\n  ],\n  \"over_a_damaged_copy\": [\n    {}\n  ]\n}}\n",
        json!(kinds),
        lines(states),
        lines(over_a_damaged_copy())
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
