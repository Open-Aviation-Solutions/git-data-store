// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What the page package (`web/`, ADR 0002) reads of this crate, as this crate
//! spells it: written to `web/tests/from-the-crate.json`, which the package's
//! own tests hold its types and words to, and which of its calls put a new
//! copy in the place of a damaged one, which the page is to ask about first.
//! The crate's release leaves the file out (`CRATE_ALONE`, `make check-crate`).

use std::path::Path;
use std::{env, fs};

use serde_json::{json, Value};

use crate::testing::{fetched, git, keep, refresh, writes, Server, MAY_WRITE};
use crate::{Error, Files, GitStore, Replaced, Replay, Replayed, SyncState, SyncStateKind};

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
const CALLS: [(&str, Call); 11] = [
    ("refresh", refresh),
    ("refresh_if, not accepted", |store| {
        let refuse = |_: &Files| Err(Error::Other("made up".to_string()));
        store.refresh_if(MAY_WRITE, refuse, &mut |_| {})
    }),
    ("refresh_if", |store| {
        store.refresh_if(MAY_WRITE, |_: &Files| Ok::<_, Error>(()), &mut |_| {})
    }),
    ("refresh_if_replacing_started", |store| {
        let accept = |_: &Files| Ok::<_, Error>(());
        store.refresh_if_replacing_started(MAY_WRITE, accept, &mut |_| {})
    }),
    ("replay_apart", |store| {
        store.replay_apart(MAY_WRITE, 1, &ToNothing).map(drop)
    }),
    ("send", |store| store.send(MAY_WRITE)),
    ("start_again", |store| store.start_again().map(drop)),
    ("start_again_as_warned", |store| {
        let saves = store.waiting()?.saves.into_iter().map(|save| save.id);
        let (saves, at) = (saves.collect::<Vec<_>>(), store.commit().ok());
        store.start_again_as_warned(&saves, at.as_deref()).map(drop)
    }),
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

const DAMAGES: [(&str, Damage); 6] = [
    ("the branch is lost", |copy| {
        git(copy, &["update-ref", "-d", "refs/heads/main"]);
    }),
    ("a save met it", |copy| {
        fs::write(copy.join(crate::DAMAGED), "").unwrap()
    }),
    ("the commit last fetched is gone", |copy| {
        remove_object(copy, "refs/remotes/origin/main");
    }),
    ("the disk won't let it be read", |copy| {
        // A link that leads to itself, which root can't read either.
        let head = copy.join("HEAD");
        fs::remove_file(&head).unwrap();
        std::os::unix::fs::symlink(&head, &head).unwrap();
    }),
    ("the address can't be read", |copy| {
        fs::write(copy.join("config"), "[core").unwrap()
    }),
    ("only a fetch meets it", |copy| {
        remove_object(copy, "refs/remotes/origin/main:here.json");
    }),
];

fn remove_object(copy: &Path, name: &str) {
    let id = git(copy, &["rev-parse", name]);
    let (directory, file) = id.trim().split_at(2);
    fs::remove_file(copy.join("objects").join(directory).join(file)).unwrap()
}

/// Why a save kept and the copy disagree, once each of these was done to them:
/// each reason that `waiting` gives.
fn disagreements() -> Vec<String> {
    let breaks: [Damage; 4] = [
        |copy| drop(git(copy, &["update-ref", "-d", "refs/heads/main"])),
        |copy| {
            let origin = "refs/remotes/origin/main";
            git(copy, &["update-ref", "refs/heads/main", origin]);
        },
        |copy| drop(git(copy, &["update-ref", "-d", "refs/remotes/origin/main"])),
        |copy| fs::remove_file(copy.with_file_name("waiting.json")).unwrap(),
    ];
    let why = |break_it: Damage| {
        let server = Server::start();
        let (store, root) = fetched(&server.url());
        let kept = writes(&[("kept.json", "{}")]);
        keep(&store, None, &kept, "kept", "kept", None).unwrap();
        break_it(&root.path().join("copy"));
        store.waiting().unwrap().disagreement.unwrap()
    };
    breaks.map(why).to_vec()
}

/// With no copy and a save kept, a refresh takes one and keeps the save: the
/// page offers it with nothing to ask first. A replay does not, while a push
/// is in doubt.
#[test]
fn with_no_copy_a_refresh_takes_one_and_keeps_the_save() {
    for in_doubt in [false, true] {
        let server = Server::start();
        let (store, root) = fetched(&server.url());
        let kept = writes(&[("kept.json", "{}")]);
        keep(&store, None, &kept, "kept", "kept", None).unwrap();
        if in_doubt {
            server.take_next_push_unanswered();
            store.send(MAY_WRITE).unwrap_err();
        }
        assert_eq!(store.waiting().unwrap().in_doubt, in_doubt);
        fs::remove_dir_all(root.path().join("copy")).unwrap();
        assert_eq!(store.sync_state().unwrap().state, SyncStateKind::None);
        if in_doubt {
            assert!(store.replay_apart(MAY_WRITE, 1, &ToNothing).is_err());
            assert_eq!(store.sync_state().unwrap().state, SyncStateKind::None);
        }
        refresh(&store).unwrap();
        assert!(store.exists());
        // Unless the server has it, as that push did arrive.
        assert_eq!(store.waiting().unwrap().saves.len(), usize::from(!in_doubt));
    }
}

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
                // Kept wherever it was replaced, and the call can be asked.
                let replaced = !copy.join("the old one").exists();
                let kept = root.path().join("kept-damaged/1/the old one").exists();
                let told = store.take_replaced().map(|replaced| json!(replaced));
                assert_eq!(kept, replaced, "{damage}, {call}");
                assert_eq!(
                    told,
                    replaced.then(|| json!({"kept": true})),
                    "{damage}, {call}"
                );
                if replaced {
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
    // Never false, by this version.
    let replaced = [Replaced { kept: true }];
    let kinds: Vec<&str> = every_error().iter().map(Error::kind).collect();
    let lines = |rows: Vec<Value>| {
        let rows: Vec<String> = rows.iter().map(Value::to_string).collect();
        rows.join(",\n    ")
    };
    let spelled = format!(
        "{{\n  \"error_kinds\": {},\n  \"sync_states\": [\n    {}\n  ],\n  \"replaced\": {},\n  \"disagreements\": {},\n  \"over_a_damaged_copy\": [\n    {}\n  ]\n}}\n",
        json!(kinds),
        lines(states),
        json!(replaced),
        json!(disagreements()),
        lines(over_a_damaged_copy())
    );

    let web = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web");
    if !web.exists() || env::var_os("CRATE_ALONE").is_some() {
        // The crate as it is published, which holds no page, or is about to be.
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
