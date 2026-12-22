// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A damaged copy is replaced only where the caller allows it
//! (git-data-store#59).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;

use tempfile::{tempdir, TempDir};

use crate::connect_tests::{empty, on_device, started};
use crate::testing::{
    feed_git, fetched, git, keep, refresh, snapshot, stopped_at, store, when_at, writes, Server,
    MAY_WRITE,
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

const CASES: [Case; 15] = [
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
    // And with that gone, what the copy itself was noted to be of.
    case(
        "another address, and no waiting.json",
        |root| {
            configured(root, |held| held.replace("data.git", "dat!.git"));
            remove(root, "waiting.json");
        },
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

/// The use case of the save `prepared` keeps, which reads every file it is
/// given, as an application's does.
struct Kept;

impl Replay for Kept {
    fn replay(&self, intent: &str, was: Option<&Files>, now: &Files) -> Replayed {
        assert_eq!(intent, "kept");
        for files in was.into_iter().chain([now]) {
            if let Err(error) = files.read(EVERY) {
                return Replayed::Failed(error.to_string());
            }
        }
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

/// A server with only a part of its history is no damage here: fetched from
/// again and again, by a copy made before where that history ends was noted,
/// and once the server has the rest. A save over it is replayed and sent.
#[test]
fn a_copy_of_a_history_the_server_has_only_a_part_of_is_not_damaged() {
    let server = Server::start();
    Server::move_on(&server.repo());
    let ends = server.repo().join("shallow");
    fs::write(&ends, format!("{}\n", server.head())).unwrap();
    let (store, root) = fetched(&server.url());
    let noted = root.path().join("copy/shallow");
    for round in 0..4 {
        if round == 1 {
            fs::remove_file(&noted).unwrap();
        }
        if round == 2 {
            fs::remove_file(&ends).unwrap();
        }
        let file = format!("round-{round}.json");
        Server::change(&server.repo(), &[(&file, "{}")]);
        refresh(&store).unwrap();
        assert_eq!(store.commit().unwrap(), server.head(), "{round}");
        assert_eq!(store.sync_state().unwrap().state, SyncStateKind::Synced);
    }
    keep(&store, None, &kept(), "Kept", "kept", None).unwrap();
    Server::change(&server.repo(), &[("last.json", "{}")]);
    let replayed = store.replay_apart(MAY_WRITE, 3, &Kept).unwrap();
    assert_eq!(replayed.not_sent, None);
    assert_eq!(store.commit().unwrap(), server.head());
}

/// With no save noted, a copy that is there and can't be read is never
/// answered as one with nothing waiting: what was kept in it can't be told.
/// A host is shown that it is damaged.
#[test]
fn a_damaged_copy_with_no_save_noted_is_not_said_to_have_none() {
    let server = Server::start();
    let damages: [fn(&Path); 2] = [
        |root| fs::write(root.join("copy/config"), "").unwrap(),
        lose_the_branch,
    ];
    let told = |store: &GitStore| {
        let waiting = store.waiting().unwrap();
        assert!(waiting.saves.is_empty());
        assert!(waiting.disagreement.is_some(), "{waiting:?}");
        let state = store.sync_state().unwrap().state;
        assert_eq!(state, SyncStateKind::Damaged);
    };
    for damage in damages {
        let (store, root) = prepared(&server, true);
        fs::remove_file(root.path().join("waiting.json")).unwrap();
        damage(root.path());
        told(&store);
        git(&server.repo(), &["update-ref", "refs/heads/main", "main~2"]);
    }

    let root = tempdir().unwrap();
    started(root.path());
    remove(root.path(), "copy/keeps-saves");
    told(&store(root.path(), &server.url()));
}

/// Another repository's sound copy, at a commit of no files, has nothing in
/// it that a repository with no commit would take the place of.
#[test]
fn another_repositorys_copy_of_no_files_is_replaced_by_an_empty_repositorys() {
    let server = Server::start();
    let tree = feed_git(&server.repo(), &["mktree"], b"");
    let author = ["-c", "user.name=a", "-c", "user.email=a@example.invalid"];
    let none = [&author[..], &["commit-tree", &tree, "-m", "None"]].concat();
    let none = git(&server.repo(), &none);
    git(&server.repo(), &["update-ref", "refs/heads/main", &none]);
    let (_, root) = fetched(&server.url());
    let (url, _) = empty(&server);
    let there = store(root.path(), &url);
    refresh(&there).unwrap();
    assert_eq!(there.sync_state().unwrap().state, SyncStateKind::Synced);
    assert!(there.may_disconnect().is_err());
}

/// What the system won't let be read is its failure, whatever a save noted
/// or the configuration says: never damage, and never replaced for it.
#[test]
fn a_damaged_copy_the_system_wont_read_is_an_error_and_is_kept() {
    use std::os::unix::fs::PermissionsExt;
    let mode = |path: &Path, mode| fs::set_permissions(path, fs::Permissions::from_mode(mode));
    let server = Server::start();
    let damages: [fn(&Path); 2] = [note, |root| {
        fs::write(root.join("copy/config"), "").unwrap()
    }];
    for damage in damages {
        for unread in ["copy/HEAD", "copy/refs"] {
            let (store, root) = fetched(&server.url());
            damage(root.path());
            let before = snapshot(root.path());
            let path = root.path().join(unread);
            let was = fs::metadata(&path).unwrap().permissions().mode();
            mode(&path, 0o000).unwrap();
            if fs::File::open(&path).is_ok() {
                mode(&path, was).unwrap();
                eprintln!("skipped: run as root, which reads any file");
                return;
            }
            let answers = [
                refresh(&store),
                store.may_disconnect(),
                store.refresh_replacing_damaged(MAY_WRITE, &mut |_| {}),
            ];
            mode(&path, was).unwrap();
            for answer in answers {
                assert!(
                    matches!(answer, Err(Error::Disk(_))),
                    "{unread}: {answer:?}"
                );
            }
            assert_eq!(snapshot(root.path()), before);
        }
    }
}

/// A copy whose saves wait on a push in doubt, or on none.
fn waiting_and(in_doubt: bool, server: &Server) -> (GitStore, TempDir) {
    let (store, root) = prepared(server, true);
    if in_doubt {
        server.before_next_push(|| false);
        store.send(MAY_WRITE).unwrap_err();
        assert!(store.waiting().unwrap().in_doubt);
    }
    (store, root)
}

/// Damage where the server's branch was last fetched, met only once the saves
/// are looked at, is told as any other is.
#[test]
fn damage_to_the_servers_ref_is_told_with_what_can_be_read() {
    for in_doubt in [false, true] {
        let server = Server::start();
        let (store, root) = waiting_and(in_doubt, &server);
        fs::write(root.path().join("copy/refs/remotes/origin/main"), "").unwrap();
        for answer in [
            refresh(&store),
            store.may_disconnect(),
            store.disconnect(),
            store.replay_apart(MAY_WRITE, 3, &NotAsked).map(drop),
        ] {
            assert!(
                matches!(
                    answer,
                    Err(Error::Damaged {
                        readable: Some(All),
                        ..
                    })
                ),
                "{in_doubt}: {answer:?}"
            );
        }
        let state = store.sync_state().unwrap();
        assert!(matches!(state.state, SyncStateKind::Disagreement { .. }));
        assert_eq!(state.waiting, 1);
    }
}

/// Settling a push in doubt, a replay that meets damage leaves no note of it
/// in the copy, which is as it was.
#[test]
fn a_replay_in_doubt_that_meets_damage_leaves_the_copy_as_it_was() {
    let server = Server::start();
    let (store, root) = waiting_and(true, &server);
    let copy = root.path().join("copy");
    let blob = git(&copy, &["rev-parse", "main:kept.json"]);
    remove(root.path(), &object(&blob));
    let before = snapshot(root.path());
    let refused = store.replay_apart(MAY_WRITE, 3, &NotAsked).unwrap_err();
    assert!(
        matches!(
            refused,
            Error::Damaged {
                readable: Some(Part),
                ..
            }
        ),
        "{refused:?}"
    );
    assert_eq!(snapshot(root.path()), before);

    // As the README says: allowed, then replayed, and the save is sent.
    store
        .refresh_replacing_damaged(MAY_WRITE, &mut |_| {})
        .unwrap();
    assert_eq!(kept_here(&store), [false]);
    let replayed = store.replay_apart(MAY_WRITE, 3, &Kept).unwrap();
    assert_eq!(replayed.not_sent, None);
    assert_eq!(git(&server.repo(), &["show", "main:kept.json"]), "{}");
    assert_eq!(store.sync_state().unwrap().state, SyncStateKind::Synced);
}

/// Whether each save waiting is a commit here.
fn kept_here(store: &GitStore) -> Vec<bool> {
    let saves = store.waiting().unwrap().saves;
    saves.iter().map(|save| save.committed).collect()
}

/// A sound copy is not replaced where it is allowed: its saves are commits
/// here still.
#[test]
fn a_sound_copy_with_saves_waiting_is_not_replaced_though_it_is_allowed() {
    for in_doubt in [false, true] {
        let server = Server::start();
        let (store, _root) = waiting_and(in_doubt, &server);
        Server::change(&server.repo(), &[("sent.json", "third")]);
        store
            .refresh_replacing_damaged(MAY_WRITE, &mut |_| {})
            .unwrap();
        assert_eq!(kept_here(&store), [true], "{in_doubt}");
    }
}

type Damage = fn(&Path);

/// What a push of the save waiting came to, before the copy was damaged.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Pushed {
    Not,
    CutOff,
    /// Taken by the server, which hung up before it said so.
    Unanswered,
}

/// Damage to what the save waiting needs, which nothing else may read.
const OF_THE_SAVE: [(&str, Damage); 7] = [
    ("the save's record gone", |root| {
        remove(root, &of_the_copy(root, "main:kept.json"))
    }),
    ("the save's record emptied", |root| {
        fs::remove_file(root.join(of_the_copy(root, "main:kept.json"))).unwrap();
        fs::write(root.join(of_the_copy(root, "main:kept.json")), "").unwrap();
    }),
    ("the save's directory gone", |root| {
        remove(root, &of_the_copy(root, "main^{tree}"))
    }),
    ("the save's commit gone", |root| {
        remove(root, &of_the_copy(root, "main"))
    }),
    ("the directory it was made on gone", |root| {
        remove(root, &of_the_copy(root, "main^^{tree}"))
    }),
    ("the commit it was made on gone", |root| {
        remove(root, &of_the_copy(root, "main^"))
    }),
    ("the server's ref emptied", |root| {
        fs::write(root.join("copy/refs/remotes/origin/main"), "").unwrap()
    }),
];

fn of_the_copy(root: &Path, name: &str) -> String {
    object(&git(&root.join("copy"), &["rev-parse", name]))
}

/// What an application does, whatever is damaged: refresh and replay, and
/// where either is refused, or a replay fails at what it reads, allow a
/// replacement, once. Then neither is refused again, the save is on the
/// server once, and the copy is synced. Every way that does not end so is
/// told.
#[test]
fn a_replacement_allowed_once_mends_whatever_a_refresh_or_a_replay_refuses() {
    let damages = CASES.iter().map(|case| (case.what, case.damage));
    let mut refused_again = Vec::new();
    for (what, damage) in damages.chain(OF_THE_SAVE) {
        thread::scope(|scope| {
            let mut ways = Vec::new();
            for pushed in [Pushed::Not, Pushed::CutOff, Pushed::Unanswered] {
                // The server's branch where it was, or moved on by a change
                // to the record that was there when the save was made.
                for moved in [false, true] {
                    let named = format!("{what}, {pushed:?}, {moved}");
                    ways.push(scope.spawn(move || mended_once(damage, pushed, moved, &named)));
                }
            }
            for way in ways {
                refused_again.extend(way.join().unwrap().err());
            }
        });
    }
    assert!(refused_again.is_empty(), "{refused_again:#?}");
}

fn mended_once(damage: fn(&Path), pushed: Pushed, moved: bool, named: &str) -> Result<(), String> {
    let server = Server::start();
    let (store, root) = prepared(&server, true);
    match pushed {
        Pushed::Not => {}
        Pushed::CutOff => server.before_next_push(|| false),
        Pushed::Unanswered => server.take_next_push_unanswered(),
    }
    if pushed != Pushed::Not {
        store.send(MAY_WRITE).unwrap_err();
        assert!(store.waiting().unwrap().in_doubt, "{named}");
    }
    damage(root.path());
    // With the note of it gone, a save not sent is lost.
    let noted = root.path().join("waiting.json").exists();
    if moved {
        Server::change(&server.repo(), &[("sent.json", "third")]);
    }
    let gone_on = || {
        refresh(&store)?;
        let replayed = store.replay_apart(MAY_WRITE, 3, &Kept)?;
        replayed.not_sent.map_or(Ok(()), Err)
    };
    if let Err(refused) = gone_on() {
        assert!(
            matches!(refused, Error::Damaged { .. } | Error::ReplayFailed { .. }),
            "{named}: {refused:?}"
        );
        store
            .refresh_replacing_damaged(MAY_WRITE, &mut |_| {})
            .unwrap();
        gone_on().map_err(|again| format!("{named}: {again:?}"))?;
    }
    let sent = git(&server.repo(), &["log", "--format=%s", "main"]);
    let sent = sent.lines().filter(|line| *line == "Kept").count();
    let expected = usize::from(noted || pushed == Pushed::Unanswered);
    assert_eq!(sent, expected, "{named}");
    let state = store.sync_state().unwrap().state;
    assert_eq!(state, SyncStateKind::Synced, "{named}");
    assert_eq!(store.commit().unwrap(), server.head(), "{named}");
    Ok(())
}

/// Replace the copy here by a refresh, with `waiting.json` left as it is just
/// before it says so: by a kill, or by a disk that will not write it.
fn replaced_and_not_noted(store: &GitStore, root: &Path, killed: bool) {
    let point = "replace: copy replaced";
    if killed {
        return stopped_at(point, || refresh(store));
    }
    let beside = root.join("waiting.json.new");
    let in_its_way = beside.clone();
    when_at(point, move || fs::create_dir(in_its_way).unwrap());
    refresh(store).unwrap();
    fs::remove_dir(beside).unwrap();
}

/// A copy put in another repository's place says itself whose it is, so that
/// it is sound whatever `waiting.json` came to say, for whichever repository
/// is asked for next.
#[test]
fn a_copy_replaced_and_not_noted_is_not_damaged() {
    let (first, second, third) = (Server::start(), Server::start(), Server::start());
    for killed in [true, false] {
        for next in [&first, &second, &third] {
            let (_, root) = fetched(&first.url());
            let root = root.path();
            replaced_and_not_noted(&store(root, &second.url()), root, killed);
            let there = store(root, &next.url());
            refresh(&there).unwrap();
            assert_eq!(there.commit().unwrap(), next.head());
            assert_eq!(there.sync_state().unwrap().state, SyncStateKind::Synced);
        }
    }
}

/// A copy connected notes whose it is in place of what was there, as 0.9's
/// disconnect leaves the note of the repository it was of: so it is sound
/// whichever repository is asked for next, wherever the connect was stopped.
#[test]
fn a_copy_connected_over_another_repositorys_note_is_not_damaged() {
    let points = [
        None,
        Some("connect: pushed"),
        Some("connect: whose it is noted"),
        Some("connect: journal written"),
        Some("connect: address written"),
        Some("connect: origin moved"),
    ];
    for point in points {
        for next in 0..3 {
            let (first, second, third) = (Server::start(), Server::start(), Server::start());
            let (there, root) = fetched(&first.url());
            let note = root.path().join("copy").join(crate::KEEPS_SAVES);
            let noted = fs::read(&note).unwrap();
            there.disconnect().unwrap();
            fs::write(&note, noted).unwrap();

            let (url, repo) = empty(&second);
            let there = store(root.path(), &url);
            let connect = || there.connect(MAY_WRITE, &mut |_| {});
            if let Some(point) = point {
                stopped_at(point, connect);
            }
            connect().unwrap();
            let next = [
                (first.url(), first.repo()),
                (url.clone(), repo),
                (third.url(), third.repo()),
            ][next]
                .clone();
            let there = store(root.path(), &next.0);
            refresh(&there).unwrap();
            let head = git(&next.1, &["rev-parse", "main"]);
            assert_eq!(there.commit().unwrap(), head, "{point:?}");
            assert_eq!(there.sync_state().unwrap().state, SyncStateKind::Synced);
        }
    }
}

/// The same of a copy with no commit, put in place with a save waiting: the
/// save is to be tried, as its commit went with the old copy.
#[test]
fn an_empty_repositorys_copy_replaced_and_not_noted_is_not_damaged() {
    let points = [
        None,
        Some("replace: journal written"),
        Some("replace: copy replaced"),
    ];
    for point in points {
        let server = Server::start();
        let (there, root) = fetched(&server.url());
        keep(&there, None, &kept(), "Kept", "kept", None).unwrap();
        fs::remove_dir_all(root.path().join("copy")).unwrap();
        git(&server.repo(), &["update-ref", "-d", "refs/heads/main"]);
        match point {
            Some(point) => stopped_at(point, || refresh(&there)),
            None => replaced_and_not_noted(&there, root.path(), false),
        }
        assert_eq!(there.waiting().unwrap().saves.len(), 1, "{point:?}");
        for _ in 0..2 {
            refresh(&there).unwrap();
            let waiting = there.waiting().unwrap();
            assert_eq!(waiting.saves.len(), 1, "{point:?}");
            assert!(!waiting.saves[0].committed, "{point:?}");
        }
        Server::move_on(&server.repo());
        there.replay_apart(MAY_WRITE, 3, &Kept).unwrap();
        assert!(there.waiting().unwrap().saves.is_empty());
    }
}

/// Allowed to be replaced, with the server out of reach: the damaged copy is
/// there byte for byte, and is replaced once the server is reached.
#[test]
fn a_damaged_copy_allowed_to_be_replaced_is_kept_while_the_server_is_out_of_reach() {
    let away = Arc::new(AtomicBool::new(false));
    let hangs_up = away.clone();
    let server = Server::start_with(Box::new(move |stream| {
        match hangs_up.load(Ordering::Relaxed) {
            true => Err(std::io::ErrorKind::ConnectionReset.into()),
            false => Ok(Box::new(stream)),
        }
    }));
    let (store, root) = prepared(&server, true);
    lose_the_branch(root.path());
    let before = snapshot(root.path());
    away.store(true, Ordering::Relaxed);
    for answer in [
        store.refresh_replacing_damaged(MAY_WRITE, &mut |_| {}),
        store.refresh_if_replacing_damaged(MAY_WRITE, never, &mut |_| {}),
    ] {
        assert!(matches!(answer, Err(Error::Unreachable(_))), "{answer:?}");
        assert_eq!(snapshot(root.path()), before);
    }
    away.store(false, Ordering::Relaxed);
    store
        .refresh_replacing_damaged(MAY_WRITE, &mut |_| {})
        .unwrap();
    assert_eq!(store.commit().unwrap(), server.head());
    assert_eq!(store.waiting().unwrap().saves.len(), 1);
}
