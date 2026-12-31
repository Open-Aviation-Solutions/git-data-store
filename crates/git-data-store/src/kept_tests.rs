// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A damaged copy that is replaced is kept beside the new one, and the caller
//! can tell (git-data-store#59).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use tempfile::{tempdir, TempDir};

use crate::connect_tests::{empty, started};
use crate::testing::{
    disk_fails_next, feed_git, fetched, git, keep, refresh, snapshot, stopped_at, store, when_at,
    writes, Server, MAY_WRITE,
};
use crate::{
    forget_copy, CopyHere, Error, Files, GitStore, Replaced, Replay, Replayed, SyncStateKind,
};

type Damage = fn(&Path);

/// Each way for a copy to be damaged, and whether only a fetch comes upon it,
/// which then has added what it brought to the copy's storage.
const DAMAGES: [(&str, Damage, bool); 17] = [
    ("a save's note", note, false),
    ("a record gone", lose_a_record, true),
    ("the branch lost", lose_the_branch, false),
    ("no HEAD", |root| remove(root, "copy/HEAD"), false),
    (
        "configuration gone",
        |root| remove(root, "copy/config"),
        false,
    ),
    (
        "configuration emptied",
        |root| fs::write(root.join("copy/config"), "").unwrap(),
        false,
    ),
    (
        "a broken section header",
        |root| {
            configured(root, |held| {
                held.replace("[remote \"origin\"]", "[remote \"or")
            })
        },
        false,
    ),
    ("address cut off", cut_the_address, false),
    (
        "address cut off, and no waiting.json",
        |root| {
            cut_the_address(root);
            remove(root, "waiting.json");
        },
        false,
    ),
    ("another address", change_the_address, false),
    (
        "another address, and no waiting.json",
        |root| {
            change_the_address(root);
            remove(root, "waiting.json");
        },
        false,
    ),
    (
        "sends git elsewhere",
        |root| {
            configured(root, |held| {
                format!("{held}[url \"http://elsewhere.invalid/\"]\n\tinsteadOf = http://\n")
            })
        },
        false,
    ),
    ("both of its refs gone", lose_both_refs, false),
    (
        "both of its refs and waiting.json gone",
        |root| {
            lose_both_refs(root);
            remove(root, "waiting.json");
        },
        false,
    ),
    (
        "every object gone",
        |root| fs::remove_dir_all(root.join("copy/objects")).unwrap(),
        false,
    ),
    (
        "a pack's index gone",
        |root| {
            let packs = fs::read_dir(root.join("copy/objects/pack")).unwrap();
            let mut paths = packs.map(|file| file.unwrap().path());
            let index = paths.find(|path| path.extension().unwrap() == "idx");
            fs::remove_file(index.unwrap()).unwrap()
        },
        false,
    ),
    (
        "the history behind the last commit",
        |root| {
            let first = git(&root.join("copy"), &["rev-list", "origin/main"]);
            remove(root, &object(first.lines().nth(1).unwrap()));
        },
        true,
    ),
];

fn remove(root: &Path, file: &str) {
    fs::remove_file(root.join(file)).unwrap();
}

fn object(id: &str) -> String {
    format!("copy/objects/{}/{}", &id[..2], &id[2..])
}

fn note(root: &Path) {
    fs::write(root.join("copy").join(crate::DAMAGED), "").unwrap();
}

/// The one `prepared` saved last, which is loose, and which the server keeps.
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

fn change_the_address(root: &Path) {
    configured(root, |held| held.replace("data.git", "dat!.git"));
}

/// A copy with two saves sent and, with `saves`, one waiting.
fn prepared(server: &Server, saves: bool) -> (GitStore, TempDir) {
    let (store, root) = fetched(&server.url());
    for text in ["first", "second"] {
        let save = writes(&[("sent.json", text)]);
        store.apply(MAY_WRITE, &save, text).unwrap();
    }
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
    fn replay(&self, _: &str, _: Option<&Files>, _: &Files) -> Replayed {
        Replayed::Keep {
            changeset: kept(),
            message: "Kept".to_string(),
            compared: None,
        }
    }
}

/// Every file of a copy, by its path in it.
fn held(copy: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let files = snapshot(copy).into_iter();
    files
        .map(|(path, bytes)| (path.strip_prefix(copy).unwrap().to_path_buf(), bytes))
        .collect()
}

/// What is under the store's directory.
fn beside(root: &Path) -> Vec<String> {
    let entries = fs::read_dir(root).unwrap();
    let mut names: Vec<_> = entries
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

const KEPT: Option<Replaced> = Some(Replaced { kept: true });
const NOT_KEPT: Option<Replaced> = Some(Replaced { kept: false });

fn accepted(store: &GitStore, over_started: bool) -> Result<(), Error> {
    let accept = |_: &Files| Ok::<_, Error>(());
    match over_started {
        true => store.refresh_if_replacing_started(MAY_WRITE, accept, &mut |_| {}),
        false => store.refresh_if(MAY_WRITE, accept, &mut |_| {}),
    }
}

type Call = fn(&GitStore) -> Result<(), Error>;

const CALLS: [(&str, Call); 4] = [
    ("refresh", refresh),
    ("refresh_if", |store| accepted(store, false)),
    ("refresh_if_replacing_started", |store| {
        accepted(store, true)
    }),
    ("replay_apart", |store| {
        store.replay_apart(MAY_WRITE, 1, &Kept).map(drop)
    }),
];

/// By each call that fetches: the new copy is in place, the damaged one is kept
/// byte for byte, the save waiting is kept too, and sent once, and the caller is
/// told once. Forgetting the copy leaves nothing.
#[test]
fn a_damaged_copy_that_is_replaced_is_kept_whole() {
    for (damage, break_it, by_a_fetch) in DAMAGES {
        for (call, replace) in CALLS {
            for saves in [false, true] {
                let named = format!("{damage}, {call}, {saves}");
                let server = Server::start();
                let (store, root) = prepared(&server, saves);
                let root = root.path();
                let copy = root.join("copy");
                break_it(root);
                Server::move_on(&server.repo());
                let there = server.head();
                let before = held(&copy);
                // Nothing is replaced where nothing new can be had.
                store.refresh("unknown", &mut |_| {}).unwrap_err();
                assert_eq!(held(&copy), before, "{named}");
                assert_eq!(store.take_replaced(), None, "{named}");
                assert!(!store.keeps_damaged_copy().unwrap(), "{named}");

                // Of a copy that doesn't say whose it is, a replay asks first
                // what waits, and that is refused before anything is fetched.
                if replace(&store).is_err() {
                    assert_eq!(call, "replay_apart", "{named}");
                    assert_eq!(held(&copy), before, "{named}");
                    refresh(&store).unwrap();
                }
                assert_eq!(store.take_replaced(), KEPT, "{named}");
                assert_eq!(store.take_replaced(), None, "{named}");
                assert!(store.keeps_damaged_copy().unwrap(), "{named}");
                assert_eq!(
                    beside(root),
                    ["copy", "kept-damaged", "waiting.json"],
                    "{named}"
                );
                let mut after = held(&root.join("kept-damaged"));
                if by_a_fetch {
                    after.retain(|path, _| before.contains_key(path));
                }
                assert!(after == before, "{named}: not as it was");

                let waited = saves && !damage.contains("waiting.json");
                store.replay_apart(MAY_WRITE, 3, &Kept).unwrap();
                let sent = ["log", "--format=%s", &format!("{there}..main")];
                let sent = git(&server.repo(), &sent);
                assert_eq!(sent, if waited { "Kept" } else { "" }, "{named}");
                let state = store.sync_state().unwrap().state;
                assert_eq!(state, SyncStateKind::Synced, "{named}");
                assert_eq!(store.may_disconnect(), Ok(()), "{named}");
                assert_eq!(store.take_replaced(), None, "{named}");

                forget_copy(root).unwrap();
                assert!(beside(root).is_empty(), "{named}");
                assert!(!store.keeps_damaged_copy().unwrap(), "{named}");
            }
        }
    }
}

/// Brought up to date in place, taken for another repository's, or taken over
/// one started here: a whole copy is not kept.
#[test]
fn a_whole_copy_is_not_kept() {
    let (server, other) = (Server::start(), Server::start());
    let (store, root) = prepared(&server, false);
    let is_not_kept = |store: &GitStore, root: &Path| {
        assert_eq!(store.take_replaced(), None);
        assert_eq!(beside(root), ["copy", "waiting.json"]);
    };
    for (_, call) in CALLS {
        Server::move_on(&server.repo());
        call(&store).unwrap();
        assert_eq!(store.commit().unwrap(), server.head());
        is_not_kept(&store, root.path());
    }
    let there = self::store(root.path(), &other.url());
    refresh(&there).unwrap();
    assert_eq!(there.commit().unwrap(), other.head());
    is_not_kept(&there, root.path());

    let root = tempdir().unwrap();
    started(root.path());
    let there = self::store(root.path(), &other.url());
    accepted(&there, true).unwrap();
    is_not_kept(&there, root.path());

    // An empty repository's, once that has a commit.
    let (url, repo) = empty(&server);
    let root = tempdir().unwrap();
    let there = self::store(root.path(), &url);
    refresh(&there).unwrap();
    refresh(&there).unwrap();
    is_not_kept(&there, root.path());
    let first = Server::move_on(&repo);
    refresh(&there).unwrap();
    assert_eq!(there.commit().unwrap(), first);
    is_not_kept(&there, root.path());
}

/// Damaged, one that is replaced for another reason is kept too.
#[test]
fn a_damaged_copy_is_kept_whatever_it_is_replaced_for() {
    let server = Server::start();
    let other = Server::start();
    let damages: [Damage; 4] = [note, lose_a_record, lose_the_branch, lose_both_refs];
    for damage in damages {
        let (_, root) = prepared(&server, false);
        damage(root.path());
        let before = held(&root.path().join("copy"));
        let there = store(root.path(), &other.url());
        refresh(&there).unwrap();
        assert_eq!(there.commit().unwrap(), other.head());
        assert_eq!(there.take_replaced(), KEPT);
        assert_eq!(held(&root.path().join("kept-damaged")), before);
        git(&server.repo(), &["update-ref", "refs/heads/main", "main~2"]);
    }
    let root = tempdir().unwrap();
    started(root.path());
    lose_the_branch(root.path());
    let before = held(&root.path().join("copy"));
    let there = store(root.path(), &other.url());
    assert_eq!(there.copy_here().unwrap(), CopyHere::Started);
    accepted(&there, true).unwrap();
    assert_eq!(there.take_replaced(), KEPT);
    assert_eq!(held(&root.path().join("kept-damaged")), before);
}

/// One that lost its branch is left while its repository has no commit, and the
/// first one made there then replaces it (the comment of 25 December on #59).
#[test]
fn a_copy_that_lost_its_branch_is_kept_once_its_repository_has_a_first_commit() {
    let server = Server::start();
    let (store, root) = prepared(&server, true);
    lose_the_branch(root.path());
    let before = snapshot(root.path());
    git(&server.repo(), &["update-ref", "-d", "refs/heads/main"]);
    let error = refresh(&store).unwrap_err();
    assert!(error.why().contains("has no commit"), "{error}");
    assert_eq!(snapshot(root.path()), before);
    assert_eq!(store.take_replaced(), None);

    let copy = held(&root.path().join("copy"));
    Server::move_on(&server.repo());
    refresh(&store).unwrap();
    assert_eq!(store.take_replaced(), KEPT);
    assert_eq!(held(&root.path().join("kept-damaged")), copy);
    assert_eq!(store.waiting().unwrap().saves.len(), 1);
}

/// `replay_apart` replaces the copy in its second round's fetch, once the first
/// built the save in it: told as much, even where the replay then fails.
#[test]
fn a_replay_that_replaces_the_copy_in_a_fetch_of_its_own_says_so() {
    struct FailsLater(std::cell::Cell<u32>);
    impl Replay for FailsLater {
        fn replay(&self, intent: &str, was: Option<&Files>, now: &Files) -> Replayed {
            self.0.set(self.0.get() + 1);
            match self.0.get() {
                1 => Kept.replay(intent, was, now),
                _ => Replayed::Failed("made up".to_string()),
            }
        }
    }
    for fails in [false, true] {
        let server = Server::start();
        let (store, root) = prepared(&server, true);
        Server::move_on(&server.repo());
        let (repo, there) = (server.repo(), root.path().to_path_buf());
        server.before_next_push_refs(move || {
            Server::change(&repo, &[("again.json", "{}")]);
            lose_a_record(&there);
        });
        let answer = match fails {
            true => store.replay_apart(MAY_WRITE, 3, &FailsLater(Default::default())),
            false => store.replay_apart(MAY_WRITE, 3, &Kept),
        };
        match (fails, answer) {
            (false, Ok(replayed)) => assert_eq!(replayed.not_sent, None),
            (true, Err(Error::ReplayFailed { .. })) => {}
            (_, answer) => panic!("{answer:?}"),
        }
        assert_eq!(store.take_replaced(), KEPT);
        // It holds what the first round built.
        let kept = root.path().join("kept-damaged");
        assert_eq!(git(&kept, &["log", "-1", "--format=%s", "main"]), "Kept");
        assert_eq!(store.waiting().unwrap().saves.len(), usize::from(fails));
    }
}

/// Damage the copy, whatever it holds, and have it replaced.
fn replaced_again(store: &GitStore, root: &Path) -> (BTreeMap<PathBuf, Vec<u8>>, Option<Replaced>) {
    note(root);
    let before = held(&root.join("copy"));
    refresh(store).unwrap();
    (before, store.take_replaced())
}

/// The earlier one stays for as long as it holds something that the new copy
/// doesn't, or may; and where it holds nothing more, the later one is kept.
#[test]
fn the_earlier_one_stays_while_only_it_holds_something() {
    let server = Server::start();
    let (store, root) = prepared(&server, true);
    let root = root.path();
    let kept = root.join("kept-damaged");
    // Its save's file is on no server.
    let (first, came) = replaced_again(&store, root);
    assert_eq!((came, held(&kept) == first), (KEPT, true));
    let (_, came) = replaced_again(&store, root);
    assert_eq!((came, held(&kept) == first), (NOT_KEPT, true));
    assert_eq!(beside(root), ["copy", "kept-damaged", "waiting.json"]);
    // Sent, by a commit of its own, the server has all that the first holds.
    store.replay_apart(MAY_WRITE, 1, &Kept).unwrap();
    let last = held(&kept);
    let (second, came) = replaced_again(&store, root);
    assert_eq!((came, held(&kept) == second), (KEPT, true));
    assert_ne!(second, last);
    // A mere shell gives way too; one with a pack that nothing says the
    // contents of may hold anything, and stays.
    fs::remove_dir_all(kept.join("objects")).unwrap();
    let (third, came) = replaced_again(&store, root);
    assert_eq!((came, held(&kept) == third), (KEPT, true));
    fs::write(kept.join("objects/pack/pack-1.pack"), "").unwrap();
    assert_eq!(replaced_again(&store, root).1, NOT_KEPT);
    assert!(kept.join("objects/pack/pack-1.pack").exists());
}

/// Killed at each point between the renames, with a save waiting or none, and
/// with an earlier one kept that is to go or none: the next use finds one copy
/// in place that is whole or the damaged one, and once refreshed, the new one is
/// in place and the damaged one kept.
#[test]
fn a_kill_as_a_damaged_copy_is_replaced_loses_neither() {
    for point in [
        "replace: set aside",
        "replace: renamed",
        "keep: earlier one set aside",
        "keep: one to go",
        "replace: copy replaced",
    ] {
        for saves in [false, true] {
            for earlier in [false, true] {
                if point.starts_with("keep: earlier") && !earlier {
                    continue;
                }
                let named = format!("{point}, {saves}, {earlier}");
                let server = Server::start();
                let (store, root) = prepared(&server, false);
                let root = root.path();
                if earlier {
                    assert_eq!(replaced_again(&store, root).1, KEPT, "{named}");
                }
                if saves {
                    keep(&store, None, &kept(), "Kept", "kept", None).unwrap();
                }
                note(root);
                let damaged = held(&root.join("copy"));
                stopped_at(point, || refresh(&store));

                let store = self::store(root, &server.url());
                let is_back = point == "replace: set aside";
                assert_eq!(store.copy_here().unwrap(), CopyHere::Repository, "{named}");
                assert_eq!(held(&root.join("copy")) == damaged, is_back, "{named}");
                assert_eq!(
                    store.keeps_damaged_copy().unwrap(),
                    earlier || !is_back,
                    "{named}"
                );
                assert_eq!(store.waiting().unwrap().saves.len(), usize::from(saves));
                refresh(&store).unwrap();
                assert_eq!(store.take_replaced().is_some(), is_back, "{named}");
                assert!(held(&root.join("kept-damaged")) == damaged, "{named}");
                assert_eq!(beside(root), ["copy", "kept-damaged", "waiting.json"]);
                store.replay_apart(MAY_WRITE, 1, &Kept).unwrap();
                assert_eq!(store.commit().unwrap(), server.head(), "{named}");
            }
        }
    }
}

/// A save sent over another device's change is another commit, of other
/// directories, with the same files: the copy it was kept in then holds nothing
/// more, and gives way to one that alone holds a save.
#[test]
fn one_whose_save_was_sent_over_another_devices_change_gives_way() {
    let server = Server::start();
    let (store, root) = prepared(&server, true);
    let root = root.path();
    Server::move_on(&server.repo());
    assert_eq!(replaced_again(&store, root).1, KEPT);
    store.replay_apart(MAY_WRITE, 1, &Kept).unwrap();
    assert_eq!(store.waiting().unwrap().saves.len(), 0);

    let only_here = writes(&[("only.json", "only here")]);
    keep(&store, None, &only_here, "Only here", "only", None).unwrap();
    remove(root, "waiting.json");
    let (second, came) = replaced_again(&store, root);
    assert_eq!(came, KEPT);
    let kept = root.join("kept-damaged");
    assert!(held(&kept) == second);
    let file = git(&kept, &["show", "main:only.json"]);
    assert_eq!(file, "only here");
}

/// One kept of another repository never outranks this one's, though its files
/// are on no server of this one's. One whose address can't be read is taken for
/// this one's.
#[test]
fn one_of_another_repository_gives_way_to_the_next() {
    for unread in [false, true] {
        let (server, other) = (Server::start(), Server::start());
        let (store, root) = prepared(&server, true);
        let root = root.path();
        if unread {
            fs::write(root.join("copy/config"), "[core").unwrap();
        }
        let (first, came) = replaced_again(&store, root);
        assert_eq!(came, KEPT);
        store.replay_apart(MAY_WRITE, 1, &Kept).unwrap();
        // So that a file of it is on neither server.
        fs::write(root.join("kept-damaged/objects/pack/pack-1.pack"), "").unwrap();

        let there = self::store(root, &other.url());
        refresh(&there).unwrap();
        assert_eq!(there.take_replaced(), None);
        let (second, came) = replaced_again(&there, root);
        let kept = held(&root.join("kept-damaged"));
        if unread {
            assert_eq!(came, NOT_KEPT);
            assert!(first.keys().all(|file| kept.contains_key(file)));
        } else {
            assert_eq!(came, KEPT);
            assert!(kept == second);
        }
    }
}

/// Another repository's copy that is ahead of where that was last fetched, with
/// nothing waiting that says so, may be all that holds those saves: it is kept.
#[test]
fn another_repositorys_copy_with_commits_that_no_save_names_is_kept() {
    let (server, other) = (Server::start(), Server::start());
    let (_, root) = prepared(&server, true);
    let waiting = root.path().join("waiting.json");
    // As it was before the save, from a backup.
    let mut record: serde_json::Value =
        serde_json::from_slice(&fs::read(&waiting).unwrap()).unwrap();
    record["saves"] = serde_json::json!([]);
    fs::write(&waiting, record.to_string()).unwrap();
    let before = held(&root.path().join("copy"));
    let there = store(root.path(), &other.url());
    refresh(&there).unwrap();
    assert_eq!(there.take_replaced(), KEPT);
    assert!(held(&root.path().join("kept-damaged")) == before);
}

/// Where the disk won't say whether the copy is noted as damaged, it is taken
/// to be.
#[test]
fn a_note_that_cant_be_looked_up_is_damage() {
    let (server, other) = (Server::start(), Server::start());
    let (_, root) = prepared(&server, false);
    // A link that leads to itself, which root can't look up either.
    let note = root.path().join("copy").join(crate::DAMAGED);
    std::os::unix::fs::symlink(&note, &note).unwrap();
    let there = store(root.path(), &other.url());
    refresh(&there).unwrap();
    assert_eq!(there.take_replaced(), KEPT);
}

/// Told once, and so: whether the later one is kept is decided before anything
/// is moved, and a removal that fails changes nothing of it.
#[test]
fn a_removal_that_fails_changes_nothing_of_what_is_told() {
    let server = Server::start();
    let (store, root) = prepared(&server, true);
    let root = root.path();
    let (first, _) = replaced_again(&store, root);
    note(root);
    when_at("replace: renamed", disk_fails_next);
    refresh(&store).unwrap();
    assert_eq!(store.take_replaced(), NOT_KEPT);
    assert!(store.keeps_damaged_copy().unwrap());
    assert!(held(&root.join("kept-damaged")) == first);
    assert_eq!(beside(root), ["copy", "kept-damaged", "waiting.json"]);
}

/// With one kept that can't be removed, signing out takes the rest all the same,
/// and answers why; and where the copy can't go, what waits in it stays too.
#[test]
fn forgetting_tries_each_and_never_parts_the_copy_from_what_waits() {
    let server = Server::start();
    // What is in the way of removing a directory is a file.
    for (in_the_way, left) in [
        ("kept-damaged", vec!["kept-damaged"]),
        // Not put back as the copy, once there is none.
        ("replaced", vec!["kept-damaged"]),
        ("candidate", vec!["candidate", "copy", "waiting.json"]),
    ] {
        let (store, root) = prepared(&server, true);
        fs::write(root.path().join(in_the_way), "").unwrap();
        forget_copy(root.path()).unwrap_err();
        assert_eq!(beside(root.path()), left);
        if store.exists() {
            assert_eq!(store.waiting().unwrap().saves.len(), 1);
        }
        fs::remove_file(root.path().join(left[0])).unwrap();
        forget_copy(root.path()).unwrap();
        assert!(beside(root.path()).is_empty());
    }
}

/// Killed as the later one is removed, the earlier one is still what is kept.
#[test]
fn a_kill_as_a_later_one_is_removed_leaves_the_earlier() {
    let server = Server::start();
    let (store, root) = prepared(&server, true);
    let root = root.path();
    let (first, _) = replaced_again(&store, root);
    note(root);
    stopped_at("replace: renamed", || refresh(&store));
    // Part removed, as a kill can leave it.
    fs::remove_file(root.join("replaced/HEAD")).unwrap();
    let store = self::store(root, &server.url());
    assert_eq!(store.commit().unwrap(), server.head());
    assert!(held(&root.join("kept-damaged")) == first);
    assert_eq!(beside(root), ["copy", "kept-damaged", "waiting.json"]);
}

/// Where the new copy can't be put in place, or the damaged one can't be put
/// by, nothing is lost, and the next use puts it right.
#[test]
fn a_replace_that_fails_loses_neither() {
    let server = Server::start();
    let (store, root) = prepared(&server, true);
    let root = root.path();
    note(root);
    let before = held(&root.join("copy"));
    // As it is set aside, the one fetched goes.
    let apart = root.join("candidate");
    when_at("replace: set aside", move || {
        fs::remove_dir_all(apart).unwrap()
    });
    refresh(&store).unwrap_err();
    assert_eq!(held(&root.join("copy")), before);
    assert_eq!(store.take_replaced(), None);
    // What is in the way of removing one is a file.
    let aside = root.join("replaced");
    when_at("replace: renamed", move || fs::write(aside, "").unwrap());
    refresh(&store).unwrap();
    assert_eq!(store.take_replaced(), KEPT);
    assert_eq!(held(&root.join("replaced-damaged")), before);
    assert!(store.keeps_damaged_copy().unwrap());
    fs::remove_file(root.join("replaced")).unwrap();
    assert!(store.exists());
    assert_eq!(held(&root.join("kept-damaged")), before);
}
