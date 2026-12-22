// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A damaged copy is replaced only where the caller allows it
//! (git-data-store#59).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use tempfile::{tempdir, TempDir};

use crate::connect_tests::{empty, on_device, started};
use crate::testing::{
    feed_git, fetched, git, keep, refresh, snapshot, stopped_at, store, writes, Server, MAY_WRITE,
};
use crate::{CopyHere, Error, Files, GitStore, Readable, Replay, Replayed, SyncStateKind};

use Readable::{All, Nothing, Part};

const EVERY: &str = "**";

/// A way for a copy to be damaged.
struct Case {
    what: &'static str,
    damage: fn(&Path),
    readable: Readable,
    /// Whether it is found with nothing fetched, and so told by `sync_state`.
    before_a_fetch: bool,
}

const CASES: [Case; 14] = [
    case("a save's note", note, All, true),
    case("a record gone", lose_a_record, Part, false),
    case("the branch lost", lose_the_branch, Nothing, true),
    case("no HEAD", |root| remove(root, "copy/HEAD"), Nothing, true),
    case(
        "configuration gone",
        |root| remove(root, "copy/config"),
        Nothing,
        true,
    ),
    case(
        "configuration emptied",
        |root| fs::write(root.join("copy/config"), "").unwrap(),
        Nothing,
        true,
    ),
    // The address's line is still there, and still the settings'.
    case(
        "a broken section header",
        |root| {
            configured(root, |held| {
                held.replace("[remote \"origin\"]", "[remote \"or")
            })
        },
        Nothing,
        true,
    ),
    case("address cut off", cut_the_address, Nothing, true),
    case(
        "address cut off, and no waiting.json",
        |root| {
            cut_the_address(root);
            remove(root, "waiting.json");
        },
        Nothing,
        true,
    ),
    // Whole, and wrong: only `waiting.json` says that it was not so.
    case(
        "another address",
        |root| configured(root, |held| held.replace("data.git", "dat!.git")),
        Nothing,
        true,
    ),
    case("both of its refs gone", lose_both_refs, Nothing, true),
    case(
        "both of its refs and waiting.json gone",
        |root| {
            lose_both_refs(root);
            remove(root, "waiting.json");
        },
        Nothing,
        true,
    ),
    // Nothing goes by when it was last fetched.
    case(
        "a record gone, last fetched by a clock years ahead",
        |root| {
            lose_a_record(root);
            let path = root.join("waiting.json");
            let mut held: serde_json::Value =
                serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            held["fetched"] = 4_000_000_000_i64.into();
            fs::write(path, held.to_string()).unwrap();
        },
        Part,
        false,
    ),
    // Met while looking for what to tell the server is here.
    case(
        "the history behind the last commit",
        |root| {
            let first = git(&root.join("copy"), &["rev-list", "origin/main"]);
            remove(root, &object(first.lines().nth(1).unwrap()));
        },
        All,
        false,
    ),
];

const fn case(
    what: &'static str,
    damage: fn(&Path),
    readable: Readable,
    before_a_fetch: bool,
) -> Case {
    Case {
        what,
        damage,
        readable,
        before_a_fetch,
    }
}

fn remove(root: &Path, file: &str) {
    fs::remove_file(root.join(file)).unwrap();
}

fn object(id: &str) -> String {
    format!("copy/objects/{}/{}", &id[..2], &id[2..])
}

fn note(root: &Path) {
    fs::write(root.join("copy").join(crate::DAMAGED), "").unwrap();
}

/// The one `prepared` saved, which is loose, and which the server keeps.
fn lose_a_record(root: &Path) {
    let blob = feed_git(&root.join("copy"), &["hash-object", "--stdin"], b"second");
    remove(root, &object(&blob));
}

fn lose_the_branch(root: &Path) {
    remove(root, "copy/refs/heads/main");
}

fn lose_both_refs(root: &Path) {
    lose_the_branch(root);
    remove(root, "copy/refs/remotes/origin/main");
}

fn configured(root: &Path, change: fn(String) -> String) {
    let path = root.join("copy/config");
    let held = fs::read_to_string(&path).unwrap();
    let changed = change(held.clone());
    assert_ne!(changed, held);
    fs::write(path, changed).unwrap();
}

fn cut_the_address(root: &Path) {
    configured(root, |held| held[..held.find(".git").unwrap() - 2].into());
}

/// A copy with two saves sent and, with `saves`, one waiting, and the
/// server's branch moved on since.
fn prepared(server: &Server, saves: bool) -> (GitStore, TempDir) {
    let (store, root) = fetched(&server.url());
    for text in ["first", "second"] {
        let save = writes(&[("sent.json", text)]);
        store.apply(MAY_WRITE, &save, text).unwrap();
    }
    // `apply` writes no `waiting.json`; a refresh does.
    refresh(&store).unwrap();
    if saves {
        keep(&store, None, &kept(), "Kept", "kept", None).unwrap();
    }
    (store, root)
}

fn kept() -> crate::Changeset {
    writes(&[("kept.json", "{}")])
}

/// The use case of the save `prepared` keeps.
struct Kept;

impl Replay for Kept {
    fn replay(&self, intent: &str, _: Option<&Files>, _: &Files) -> Replayed {
        assert_eq!(intent, "kept");
        Replayed::Keep {
            changeset: kept(),
            message: "Kept".to_string(),
            compared: None,
        }
    }
}

struct NotAsked;

impl Replay for NotAsked {
    fn replay(&self, _: &str, _: Option<&Files>, _: &Files) -> Replayed {
        panic!("a save was replayed")
    }
}

/// Every file under `root` but the copy's storage, where a fetch may leave
/// what it brought.
fn but_its_storage(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut held = snapshot(root);
    held.retain(|path, _| !path.starts_with(root.join("copy/objects")));
    held
}

fn never(_: &Files) -> Result<(), Error> {
    panic!("asked whether to take a copy")
}

/// Refused by every call that would replace it, and as it was: with the saves
/// waiting, and what a host shows, as they were. Allowed, but not fetched or
/// not accepted, it is there byte for byte. Allowed, the fresh copy is there,
/// and the save waiting is kept, and sent once by a replay.
#[test]
fn a_damaged_copy_is_replaced_only_where_the_caller_allows_it() {
    let both = CASES.iter().flat_map(|case| [(case, false), (case, true)]);
    for (case, saves) in both {
        let server = Server::start();
        let (store, root) = prepared(&server, saves);
        let root = root.path();
        (case.damage)(root);
        Server::move_on(&server.repo());
        let head = server.head();
        // Found where the server's branch is where it was, too.
        let named = format!("{}, {saves}", case.what);
        if case.what.starts_with("a record gone") {
            git(&server.repo(), &["update-ref", "refs/heads/main", "main^"]);
        }
        let head = match case.what.starts_with("a record gone") {
            true => server.head(),
            false => head,
        };

        let here = store.copy_here().unwrap();
        assert_eq!(here, CopyHere::Repository, "{named}");
        let shown = store.sync_state().unwrap();
        // Where saves wait over a copy that can't be read, that is the
        // disagreement, which leads (`SyncStateKind`).
        let damaged = shown.state == SyncStateKind::Damaged
            || matches!(&shown.state, SyncStateKind::Disagreement { why }
                if saves && why.contains("can't be read"));
        assert_eq!(damaged, case.before_a_fetch, "{named}: {shown:?}");

        let (before, waiting) = (but_its_storage(root), store.waiting().unwrap());
        let is_as_it_was = || {
            assert_eq!(but_its_storage(root), before, "{named}");
            assert_eq!(store.waiting().unwrap(), waiting, "{named}");
            assert_eq!(server.head(), head, "{named}");
        };
        let refused = |answer: Result<(), Error>| {
            let Err(Error::Damaged { readable, .. }) = answer else {
                panic!("{named}: {answer:?}")
            };
            assert_eq!(readable, Some(case.readable), "{named}");
            is_as_it_was();
        };
        if case.before_a_fetch {
            let whole = snapshot(root);
            refused(store.refresh("unknown", &mut |_| {}));
            refused(store.may_disconnect());
            assert_eq!(snapshot(root), whole, "{named}");
        }
        refused(refresh(&store));
        refused(store.refresh_if(MAY_WRITE, never, &mut |_| {}));
        refused(store.refresh_if_replacing_started(MAY_WRITE, never, &mut |_| {}));
        refused(store.replay_apart(MAY_WRITE, 3, &NotAsked).map(drop));
        assert_eq!(
            store.read(EVERY).is_ok_and(|it| !it.is_empty()),
            case.readable == All
        );

        let whole = snapshot(root);
        store
            .refresh_replacing_damaged("unknown", &mut |_| {})
            .unwrap_err();
        assert_eq!(snapshot(root), whole, "{named}");
        let not_this = |files: &Files| {
            assert_eq!(files.commit()?, head);
            Err(Error::Other("not this one".to_string()))
        };
        let answer = store.refresh_if_replacing_damaged(MAY_WRITE, not_this, &mut |_| {});
        assert_eq!(answer, Err(Error::Other("not this one".to_string())));
        assert_eq!(snapshot(root), whole, "{named}");

        store
            .refresh_replacing_damaged(MAY_WRITE, &mut |_| {})
            .unwrap();
        assert_eq!(store.commit().unwrap(), head, "{named}");
        let kept = store.waiting().unwrap();
        assert_eq!(kept.saves.len(), waiting.saves.len(), "{named}");
        assert!(kept.saves.iter().all(|save| !save.committed), "{named}");
        assert_eq!(kept.disagreement, None, "{named}");
        let replayed = store.replay_apart(MAY_WRITE, 3, &Kept).unwrap();
        assert_eq!(replayed.not_sent, None, "{named}");
        let sent = git(
            &server.repo(),
            &["log", "--format=%s", &format!("{head}..main")],
        );
        let expected = if waiting.saves.is_empty() { "" } else { "Kept" };
        assert_eq!(sent, expected, "{named}");
        let synced = store.sync_state().unwrap().state;
        assert_eq!(synced, SyncStateKind::Synced, "{named}");
    }
}

/// Another repository's copy is taken in place of only where it is sound:
/// damaged, it is refused as the settings' own is, and its files are not
/// read through these settings.
#[test]
fn another_repositorys_damaged_copy_is_not_replaced_unasked() {
    let (server, other) = (Server::start(), Server::start());
    let damages: [fn(&Path); 4] = [note, lose_a_record, lose_the_branch, lose_both_refs];
    for damage in damages {
        let (_, root) = prepared(&server, false);
        let root = root.path();
        let store = store(root, &other.url());
        damage(root);
        let before = snapshot(root);
        for answer in [
            refresh(&store),
            store.refresh_if(MAY_WRITE, never, &mut |_| {}),
        ] {
            assert!(
                matches!(
                    answer,
                    Err(Error::Damaged {
                        readable: Some(Readable::Nothing),
                        ..
                    })
                ),
                "{answer:?}"
            );
            assert_eq!(snapshot(root), before);
        }
        store
            .refresh_if_replacing_damaged(MAY_WRITE, |_| Ok::<_, Error>(()), &mut |_| {})
            .unwrap();
        assert_eq!(store.commit().unwrap(), other.head());
        git(&server.repo(), &["update-ref", "refs/heads/main", "main~2"]);
    }
}

/// The copy of a repository with no commit has nothing to lose, and is not
/// taken for one that lost its branch: refreshed, and replaced by another
/// repository's.
#[test]
fn the_copy_of_an_empty_repository_is_not_damaged() {
    let server = Server::start();
    let (url, _) = empty(&server);
    let root = tempdir().unwrap();
    let there = store(root.path(), &url);
    for _ in 0..2 {
        refresh(&there).unwrap();
        let state = there.sync_state().unwrap().state;
        assert_eq!(state, SyncStateKind::Synced);
    }
    let there = store(root.path(), &server.url());
    refresh(&there).unwrap();
    assert_eq!(there.commit().unwrap(), server.head());
}

/// A connect or a disconnect stopped at any step is never called damage, by
/// the settings' repository or another's: each keeps the answer it had.
#[test]
fn a_connect_or_disconnect_stopped_part_way_is_not_damage() {
    let refreshed = |root: &Path, url: &str| {
        let store = store(root, url);
        let refreshed = refresh(&store);
        for answer in [
            refreshed.clone(),
            store.sync_state().map(drop),
            store.may_disconnect(),
        ] {
            assert!(!matches!(answer, Err(Error::Damaged { .. })), "{answer:?}");
        }
        refreshed
    };
    for point in [
        "connect: journal written",
        "connect: address written",
        "connect: origin moved",
    ] {
        let (server, other) = (Server::start(), Server::start());
        let (url, _) = empty(&server);
        let root = tempdir().unwrap();
        started(root.path());
        let there = store(root.path(), &url);
        stopped_at(point, || there.connect(MAY_WRITE, &mut |_| {}));
        let answer = refreshed(root.path(), &other.url());
        assert!(
            matches!(answer, Err(Error::Other(_))),
            "{point}: {answer:?}"
        );
        let answer = on_device(root.path()).read(EVERY);
        assert!(
            matches!(answer, Err(Error::Connecting { .. })),
            "{answer:?}"
        );
        refreshed(root.path(), &url).unwrap();
    }
    for point in [
        "disconnect: journal written",
        "disconnect: server's refs removed",
        "disconnect: address removed",
    ] {
        let (server, other) = (Server::start(), Server::start());
        let (there, root) = fetched(&server.url());
        stopped_at(point, || there.disconnect());
        for url in [server.url(), other.url()] {
            let answer = refreshed(root.path(), &url);
            assert!(
                matches!(answer, Err(Error::Disconnecting { .. })),
                "{point}: {answer:?}"
            );
        }
        there.disconnect().unwrap();
        assert_eq!(there.copy_here().unwrap(), CopyHere::Started);
    }
}
