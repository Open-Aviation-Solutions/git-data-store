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
    feed_git, fetched, git, hold, keep, refresh, snapshot, stopped_at, store, when_at, writes,
    Server, MAY_WRITE,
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

/// Where the damaged copy that is kept is: there is one.
fn the_kept(root: &Path) -> PathBuf {
    let kept = root.join("kept-damaged");
    let names = beside(&kept);
    assert_eq!(names.len(), 1, "{names:?}");
    kept.join(&names[0])
}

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
                let mut after = held(&the_kept(root));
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
        assert_eq!(held(&the_kept(root.path())), before);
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
    assert_eq!(held(&the_kept(root.path())), before);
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
    assert_eq!(held(&the_kept(root.path())), copy);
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
        let kept = the_kept(root.path());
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

/// The latest takes the place of the one kept before it, whatever only that one
/// held, and whichever repository's it was; and is told as kept.
#[test]
fn the_latest_damaged_copy_takes_the_place_of_the_one_kept() {
    let (server, other) = (Server::start(), Server::start());
    let (store, root) = prepared(&server, true);
    let root = root.path();
    let (first, came) = replaced_again(&store, root);
    assert_eq!((came, held(&the_kept(root)) == first), (KEPT, true));
    // The first alone holds the save as it was made, and this one another.
    let only_here = writes(&[("only.json", "only here")]);
    keep(&store, None, &only_here, "Only here", "only", None).unwrap();
    let (second, came) = replaced_again(&store, root);
    assert_eq!((came, held(&the_kept(root)) == second), (KEPT, true));
    let file = git(&the_kept(root), &["show", "main:only.json"]);
    assert_eq!(file, "only here");
    assert_eq!(beside(root), ["copy", "kept-damaged", "waiting.json"]);
    assert_eq!(store.waiting().unwrap().saves.len(), 2);

    // One that is whole takes no place.
    let there = self::store(root, &other.url());
    let whole = fetched(&server.url()).1;
    fs::remove_dir_all(root.join("copy")).unwrap();
    fs::rename(whole.path().join("copy"), root.join("copy")).unwrap();
    fs::copy(whole.path().join("waiting.json"), root.join("waiting.json")).unwrap();
    refresh(&there).unwrap();
    assert_eq!(there.take_replaced(), None);
    assert!(held(&the_kept(root)) == second);
    let (third, came) = replaced_again(&there, root);
    assert_eq!((came, held(&the_kept(root)) == third), (KEPT, true));
}

/// One kept that can't be moved or removed, as another program has a file of it
/// open, refuses no refresh, and each later one is kept; it goes once it can.
#[test]
fn one_kept_that_cant_be_removed_is_in_the_way_of_nothing() {
    let server = Server::start();
    let (store, root) = prepared(&server, true);
    let root = root.path();
    replaced_again(&store, root);
    hold(Some(root.join("kept-damaged/1")));
    for number in ["2", "3"] {
        let (damaged, came) = replaced_again(&store, root);
        assert_eq!(came, KEPT);
        assert_eq!(beside(&root.join("kept-damaged")), ["1", number]);
        assert!(held(&root.join("kept-damaged").join(number)) == damaged);
        assert_eq!(store.waiting().unwrap().saves.len(), 1);
    }
    hold(None);
    assert!(store.keeps_damaged_copy().unwrap());
    assert_eq!(beside(&root.join("kept-damaged")), ["3"]);
}

/// Where the copy was set aside, and can be neither put back nor removed, signing
/// out drops none of the saves waiting in it.
#[test]
fn forgetting_a_copy_set_aside_that_cant_be_removed_keeps_what_waits() {
    let server = Server::start();
    let (store, root) = prepared(&server, true);
    for name in ["replaced", "replaced-damaged"] {
        let aside = root.path().join(name);
        fs::rename(root.path().join("copy"), &aside).unwrap();
        hold(Some(aside));
        forget_copy(root.path()).unwrap_err();
        assert_eq!(beside(root.path()), [name, "waiting.json"]);
        hold(None);
        assert_eq!(store.waiting().unwrap().saves.len(), 1);
        assert_eq!(beside(root.path()), ["copy", "waiting.json"]);
    }
    forget_copy(root.path()).unwrap();
    assert!(beside(root.path()).is_empty());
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
        "replace: put by",
        "replace: copy replaced",
    ] {
        for saves in [false, true] {
            for earlier in [false, true] {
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
                assert!(held(&the_kept(root)) == damaged, "{named}");
                assert_eq!(beside(root), ["copy", "kept-damaged", "waiting.json"]);
                store.replay_apart(MAY_WRITE, 1, &Kept).unwrap();
                assert_eq!(store.commit().unwrap(), server.head(), "{named}");
            }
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
    assert!(held(&the_kept(root.path())) == before);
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

/// With one kept that can't be removed, signing out takes the rest all the same,
/// and answers why; and where the copy can't go, what waits in it stays too.
#[test]
fn forgetting_tries_each_and_never_parts_the_copy_from_what_waits() {
    let server = Server::start();
    // What is in the way of removing a directory is a file.
    for (in_the_way, left) in [
        ("kept-damaged", vec!["kept-damaged"]),
        // Left with no copy, it would be put back as that.
        ("replaced", vec!["copy", "replaced", "waiting.json"]),
        ("candidate", vec!["candidate", "copy", "waiting.json"]),
    ] {
        let (store, root) = prepared(&server, true);
        fs::write(root.path().join(in_the_way), "").unwrap();
        forget_copy(root.path()).unwrap_err();
        assert_eq!(beside(root.path()), left);
        if store.exists() {
            assert_eq!(store.waiting().unwrap().saves.len(), 1);
        }
        fs::remove_file(root.path().join(in_the_way)).unwrap();
        forget_copy(root.path()).unwrap();
        assert!(beside(root.path()).is_empty());
    }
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
    let aside = root.join("replaced-damaged");
    when_at("replace: renamed", move || hold(Some(aside)));
    refresh(&store).unwrap();
    assert_eq!(store.take_replaced(), KEPT);
    assert_eq!(held(&root.join("replaced-damaged")), before);
    assert!(store.keeps_damaged_copy().unwrap());
    hold(None);
    assert!(store.exists());
    assert_eq!(held(&the_kept(root)), before);
}
