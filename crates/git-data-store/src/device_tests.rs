// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A copy started on the device, with no repository (git-data-store#3).

use std::fs;
use std::path::Path;

use tempfile::tempdir;

use crate::connect_tests::empty;
use crate::testing::{
    digits, fetched, git, keep, mend, refresh, snapshot, stopped_at, store, writes, Server, FIRST,
    MAY_WRITE,
};
use crate::{forget_copy, CopyHere, Error, Files, GitStore, Replay, Replayed, Settings, Waiting};

const ALL: &str = "**";

/// The store with no repository in its settings.
fn on_device(root: &Path) -> GitStore {
    GitStore::new(
        root,
        Settings {
            repo_url: None,
            author_name: "Made Up".to_string(),
            author_email: "made-up@example.invalid".to_string(),
        },
    )
}

/// What is beside the copy, by name.
fn beside(root: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(root)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn is_no_repository<T: std::fmt::Debug>(answer: Result<T, Error>) {
    assert!(matches!(answer, Err(Error::NoRepository(_))), "{answer:?}");
}

#[test]
fn a_copy_started_here_takes_saves_and_reads_them_back() {
    let root = tempdir().unwrap();
    let store = on_device(root.path());
    assert!(!store.holds_repository());
    store.start().unwrap();
    // Started, with an empty commit: nothing to read yet.
    assert!(store.holds_repository() && store.exists());
    assert!(store.read(ALL).unwrap().is_empty());
    assert!(store.list(ALL).unwrap().is_empty());
    assert_eq!(beside(root.path()), ["copy"]);
    let copy = root.path().join("copy");
    let started = git(&copy, &["rev-parse", "main"]);

    let first = keep(
        &store,
        None,
        &writes(&[("a/one.json", "{}")]),
        "First",
        "an act",
        None,
    )
    .unwrap();
    assert!(first.not_sent.is_none());
    assert_ne!(first.save, first.commit, "an id of its own");
    // A token is not used: there is nowhere to send it.
    let second = keep(
        &store,
        Some(MAY_WRITE),
        &writes(&[("b.json", "[]")]),
        "Second",
        "",
        None,
    )
    .unwrap();
    assert_eq!(second.not_sent, None);
    let read = store.read(ALL).unwrap();
    let read: Vec<_> = read.iter().map(|file| (&*file.path, &*file.text)).collect();
    assert_eq!(read, [("a/one.json", "{}"), ("b.json", "[]")]);
    assert!(store.version().unwrap().ends_with("Second"));

    // The saves are on the commit `start` made, and the branch is the one ref.
    let commits = git(&copy, &["rev-list", "HEAD"]);
    let commits: Vec<_> = commits.lines().collect();
    assert_eq!(commits, [&second.commit, &first.commit, &started]);
    let refs = git(
        &copy,
        &["for-each-ref", "--format=%(refname) %(objectname)"],
    );
    assert_eq!(refs, format!("refs/heads/main {}", second.commit));
    assert!(!git(&copy, &["config", "--list", "--local"]).contains("remote."));
    assert_eq!(git(&copy, &["fsck", "--strict", "--no-dangling"]), "");

    // Nothing waits, and nothing is kept beside it.
    assert_eq!(store.waiting().unwrap(), Waiting::default());
    assert!(store.start_again().unwrap().is_empty());
    let again = store.drop_save(&first.save);
    assert!(again.is_err());
    assert_eq!(beside(root.path()), ["copy"]);

    // Starting again is done already, and changes nothing.
    store.start().unwrap();
    assert_eq!(store.read(ALL).unwrap().len(), 2);
}

#[test]
fn what_a_copy_started_here_saves_is_packed_now_and_then() {
    let root = tempdir().unwrap();
    let store = on_device(root.path());
    store.start().unwrap();
    let copy = root.path().join("copy");
    let packs = || fs::read_dir(copy.join("objects/pack")).unwrap().count();
    let mut saves = 0;
    while packs() == 0 {
        assert!(saves < crate::packing::LOOSE, "never packed");
        let save = writes(&[(&format!("a/b/c/{saves}.json"), &digits(500))]);
        keep(&store, None, &save, "Save", "", None).unwrap();
        saves += 1;
    }
    let repo = crate::repository::Repository::open(&copy).unwrap();
    assert_eq!(repo.loose().iter().count(), 0);
    assert_eq!(git(&copy, &["fsck", "--strict", "--no-dangling"]), "");
    assert_eq!(store.read("a/b/c/*.json").unwrap().len(), saves);
}

struct NeverAsked;

impl Replay for NeverAsked {
    fn replay(&self, intent: &str, _: Option<&Files>, _: &Files) -> Replayed {
        panic!("asked to replay {intent:?}")
    }
}

/// Every call that would ask a server is `NoRepository`, with or without a
/// copy, and leaves what is here as it was.
#[test]
fn a_store_with_no_repository_asks_no_server() {
    let root = tempdir().unwrap();
    let store = on_device(root.path());
    is_no_repository(store.refresh(MAY_WRITE, &mut |_| {}));
    is_no_repository(store.replay_apart(MAY_WRITE, 1, &NeverAsked));
    assert!(beside(root.path()).is_empty());

    store.start().unwrap();
    keep(&store, None, &writes(&[("a.json", "{}")]), "Kept", "", None).unwrap();
    let version = store.version().unwrap();
    is_no_repository(store.refresh(MAY_WRITE, &mut |_| {}));
    let accepted = store.refresh_if::<Error>(
        MAY_WRITE,
        |_| panic!("nothing was fetched to accept"),
        &mut |_| {},
    );
    is_no_repository(accepted);
    let replacing = store.refresh_if_replacing_started::<Error>(
        MAY_WRITE,
        |_| panic!("nothing was fetched to accept"),
        &mut |_| {},
    );
    is_no_repository(replacing);
    is_no_repository(store.apply(MAY_WRITE, &writes(&[("b.json", "{}")]), "Not"));
    is_no_repository(store.send(MAY_WRITE));
    is_no_repository(store.changed_elsewhere(MAY_WRITE));
    assert_eq!(store.version().unwrap(), version);
    assert_eq!(beside(root.path()), ["copy"]);
}

/// Connecting a repository is not a refresh: one never puts a repository's
/// copy in the place of one started here, and a store with no repository
/// takes no repository's copy for one started here.
#[test]
fn a_copy_started_here_and_a_repositorys_are_never_taken_for_each_other() {
    let server = Server::start();
    let head = server.head();
    let root = tempdir().unwrap();
    let here = on_device(root.path());
    here.start().unwrap();
    keep(&here, None, &writes(&[("a.json", "{}")]), "Kept", "", None).unwrap();
    let version = here.version().unwrap();

    let there = store(root.path(), &server.url());
    let refused = refresh(&there).unwrap_err();
    assert!(
        refused.why().contains("started on this device"),
        "{refused:?}"
    );
    let refused = there.refresh_if::<Error>(MAY_WRITE, |_| panic!("not asked"), &mut |_| {});
    assert!(refused.is_err());
    assert!(there.start().is_err());
    assert!(!there.holds_repository());
    assert!(there.read(ALL).is_err());
    assert!(keep(
        &there,
        Some(MAY_WRITE),
        &writes(&[("b.json", "")]),
        "Not",
        "",
        None
    )
    .is_err());
    assert!(there.waiting().is_err());
    assert_eq!(here.version().unwrap(), version);
    assert_eq!(server.head(), head);
    assert_eq!(beside(root.path()), ["copy"]);

    // The other way round.
    let (there, root) = fetched(&server.url());
    let version = there.version().unwrap();
    let here = on_device(root.path());
    assert!(here.start().is_err());
    assert!(!here.holds_repository());
    assert!(here
        .read(ALL)
        .unwrap_err()
        .why()
        .contains("not one started here"));
    assert!(keep(&here, None, &writes(&[("b.json", "")]), "Not", "", None).is_err());
    assert!(here.waiting().is_err());
    is_no_repository(here.refresh(MAY_WRITE, &mut |_| {}));
    assert_eq!(there.version().unwrap(), version);
    assert_eq!(server.head(), head);

    // Nor started where a repository's saves are kept, with no copy.
    let root = tempdir().unwrap();
    fs::write(root.path().join("waiting.json"), "{}").unwrap();
    let here = on_device(root.path());
    assert!(here.start().is_err());
    // Nor said to have none waiting, as it might then be forgotten.
    let refused = here.waiting().unwrap_err();
    assert!(
        refused.why().contains("saves of a repository"),
        "{refused:?}"
    );
    assert_eq!(beside(root.path()), ["waiting.json"]);
}

/// The branch moved, and the sync of its directory after failed: the save
/// was made, and is said to be.
#[test]
fn a_save_here_whose_branch_moved_and_was_not_synced_is_made() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempdir().unwrap();
    let store = on_device(root.path());
    store.start().unwrap();
    let copy = root.path().join("copy");
    let set_mode = |mode| {
        fs::set_permissions(copy.join("refs/heads"), fs::Permissions::from_mode(mode)).unwrap()
    };
    // Written to, and not opened to be synced.
    set_mode(0o300);
    let kept = keep(&store, None, &writes(&[("a.json", "{}")]), "Kept", "", None);
    set_mode(0o755);
    assert_eq!(git(&copy, &["rev-parse", "main"]), kept.unwrap().commit);
    assert_eq!(store.read(ALL).unwrap().len(), 1);
}

#[test]
fn a_kill_during_start_leaves_no_copy() {
    let root = tempdir().unwrap();
    stopped_at("start: made apart", || on_device(root.path()).start());
    assert_eq!(beside(root.path()), ["candidate"]);
    // What the app does when it starts again.
    let store = on_device(root.path());
    assert!(!store.holds_repository());
    assert!(beside(root.path()).is_empty());
    store.start().unwrap();
    assert!(store.holds_repository());
}

#[test]
fn forgetting_removes_a_copy_started_here() {
    let root = tempdir().unwrap();
    let store = on_device(root.path());
    store.start().unwrap();
    keep(&store, None, &writes(&[("a.json", "{}")]), "Kept", "", None).unwrap();
    forget_copy(root.path()).unwrap();
    assert!(!store.holds_repository());
    assert!(beside(root.path()).is_empty());
    store.start().unwrap();
    assert!(store.read(ALL).unwrap().is_empty());
}

/// A copy started here with two saves.
fn started_with_saves(root: &Path) -> (GitStore, String) {
    let store = on_device(root);
    store.start().unwrap();
    keep(
        &store,
        None,
        &writes(&[("a.json", "{}")]),
        "First",
        "",
        None,
    )
    .unwrap();
    let second = keep(
        &store,
        None,
        &writes(&[("b.json", "{}")]),
        "Second",
        "",
        None,
    )
    .unwrap();
    (store, second.commit)
}

fn is_damaged<T: std::fmt::Debug>(answer: Result<T, Error>) {
    assert!(matches!(answer, Err(Error::Damaged { .. })), "{answer:?}");
}

/// What tells a copy started here from the rest is on the disk, whole, when
/// `start` answers. That it is synced can't be seen without a power cut.
#[test]
fn a_copy_started_here_is_whole_when_start_answers() {
    let root = tempdir().unwrap();
    on_device(root.path()).start().unwrap();
    let copy = root.path().join("copy");
    assert_eq!(git(&copy, &["symbolic-ref", "HEAD"]), "refs/heads/main");
    assert!(git(&copy, &["config", "--list", "--local"]).contains("core.bare=true"));
    assert!(copy.join(crate::KEEPS_SAVES).exists());
    assert_eq!(git(&copy, &["ls-tree", "-r", "main"]), "");
    assert_eq!(git(&copy, &["fsck", "--strict"]), "");
    assert_eq!(beside(root.path()), ["copy"]);
}

/// Each class of copy (`GitStore::copy_here`): one started here with any one
/// thing of a repository's in it is a repository's to a store with no
/// repository, and one with nothing of either is damaged.
#[test]
fn a_copy_is_a_repositorys_one_started_here_or_damaged() {
    let evidence = ["address", "server's ref", "packed ref", "saves waiting"];
    for what in evidence {
        let root = tempdir().unwrap();
        let (_, commit) = started_with_saves(root.path());
        let copy = root.path().join("copy");
        match what {
            "address" => drop(git(
                &copy,
                &[
                    "config",
                    "remote.origin.url",
                    "https://example.invalid/a.git",
                ],
            )),
            "server's ref" => drop(git(
                &copy,
                &["update-ref", "refs/remotes/origin/main", &commit],
            )),
            "packed ref" => fs::write(
                copy.join("packed-refs"),
                format!("{commit} refs/remotes/origin/main\n"),
            )
            .unwrap(),
            _ => fs::write(root.path().join("waiting.json"), "{}").unwrap(),
        }
        let store = on_device(root.path());
        let refused = store.read(ALL).unwrap_err();
        assert!(
            refused.why().contains("a repository's"),
            "{what}: {refused:?}"
        );
        assert!(keep(&store, None, &writes(&[("c.json", "")]), "Not", "", None).is_err());
        assert!(store.start().is_err());
        assert!(!store.holds_repository(), "{what}");
    }

    // Started here: `keeps-saves` and nothing of a repository's.
    let root = tempdir().unwrap();
    let (store, commit) = started_with_saves(root.path());
    assert!(store.holds_repository());
    assert_eq!(store.read(ALL).unwrap().len(), 2);

    // Neither: it can't be read as either, and with no repository nothing
    // fetches it again.
    fs::remove_file(root.path().join("copy").join(crate::KEEPS_SAVES)).unwrap();
    is_damaged(store.read(ALL));
    is_damaged(keep(
        &store,
        None,
        &writes(&[("c.json", "")]),
        "Not",
        "",
        None,
    ));
    is_damaged(store.start());
    assert!(!store.holds_repository());
    assert_eq!(
        git(&root.path().join("copy"), &["rev-parse", "main"]),
        commit
    );
}

/// A copy started here that can't be read (a damaged `HEAD` or
/// configuration, or no objects) is still one started here: a refresh with
/// an address never replaces it, and with none it is `Damaged`, not a
/// repository's.
#[test]
fn a_copy_started_here_that_cant_be_read_is_never_replaced() {
    let server = Server::start();
    let head = server.head();
    for damage in ["HEAD", "config", "objects"] {
        let root = tempdir().unwrap();
        let (_, commit) = started_with_saves(root.path());
        let copy = root.path().join("copy");
        match damage {
            "objects" => fs::remove_dir_all(copy.join("objects")).unwrap(),
            "config" => fs::write(copy.join("config"), "[[[ not git's").unwrap(),
            file => fs::write(copy.join(file), "").unwrap(),
        }
        let there = store(root.path(), &server.url());
        let refused = refresh(&there).unwrap_err();
        assert!(
            refused.why().contains("started on this device"),
            "{damage}: {refused:?}"
        );
        let accepted = there.refresh_if::<Error>(MAY_WRITE, |_| panic!("not asked"), &mut |_| {});
        assert!(accepted.is_err());
        assert_eq!(server.head(), head);

        let here = on_device(root.path());
        match damage {
            // Its configuration is not read to save.
            "config" => assert_eq!(here.read(ALL).unwrap().len(), 2),
            _ => {
                is_damaged(here.read(ALL));
                is_damaged(keep(
                    &here,
                    None,
                    &writes(&[("c.json", "")]),
                    "Not",
                    "",
                    None,
                ));
            }
        }
        if damage == "HEAD" {
            // Its saves are all still there.
            fs::write(copy.join("HEAD"), "ref: refs/heads/main\n").unwrap();
            assert_eq!(git(&copy, &["rev-parse", "main"]), commit);
            assert_eq!(here.read(ALL).unwrap().len(), 2);
        }
        assert_eq!(beside(root.path()), ["copy"]);
    }
}

/// `start` made the branch its first commit, so one that is missing is damage:
/// nothing is read as if there were no files, and no new history is started.
#[test]
fn a_copy_started_here_whose_branch_is_lost_is_damaged() {
    let root = tempdir().unwrap();
    let (store, _) = started_with_saves(root.path());
    let copy = root.path().join("copy");
    git(&copy, &["update-ref", "-d", "refs/heads/main"]);
    assert!(!store.holds_repository() && !store.exists());
    is_damaged(store.read(ALL));
    is_damaged(store.waiting());
    is_damaged(keep(
        &store,
        None,
        &writes(&[("c.json", "")]),
        "Lost",
        "",
        None,
    ));
    assert_eq!(git(&copy, &["for-each-ref"]), "");
}

/// Where the disk won't say whether a file is there (here, a link that leads
/// to itself), it is not taken to be absent.
#[test]
fn a_file_the_disk_wont_tell_of_is_not_taken_to_be_absent() {
    let server = Server::start();
    let unknown = |path: &Path| std::os::unix::fs::symlink(path, path).unwrap();
    let root = tempdir().unwrap();
    let (here, commit) = started_with_saves(root.path());
    let copy = root.path().join("copy");
    let keeps_saves = copy.join(crate::KEEPS_SAVES);
    fs::remove_file(&keeps_saves).unwrap();
    unknown(&keeps_saves);
    let there = store(root.path(), &server.url());
    assert!(refresh(&there).is_err());
    let refused = there.refresh_if::<Error>(MAY_WRITE, |_| panic!("not asked"), &mut |_| {});
    assert!(refused.is_err());
    assert!(here.read(ALL).is_err() && here.start().is_err());
    assert_eq!(git(&copy, &["rev-parse", "main"]), commit);

    // Nor is a copy started where a repository's saves may be kept.
    let root = tempdir().unwrap();
    unknown(&root.path().join("waiting.json"));
    let here = on_device(root.path());
    assert!(here.start().is_err() && here.waiting().is_err());
    assert_eq!(beside(root.path()), ["waiting.json"]);
}

/// A repository's copy made before saves were kept (no `keeps-saves`, no
/// server's ref, no file of saves) whose configuration is lost is not taken
/// for one started here: a refresh allowed to mends it, and a store with no repository
/// finds it damaged.
#[test]
fn a_repositorys_old_copy_with_its_configuration_lost_is_not_taken_for_one_started_here() {
    let server = Server::start();
    let (there, root) = fetched(&server.url());
    let version = there.version().unwrap();
    let copy = root.path().join("copy");
    fs::remove_file(copy.join(crate::KEEPS_SAVES)).unwrap();
    git(&copy, &["update-ref", "-d", "refs/remotes/origin/main"]);
    fs::remove_file(root.path().join("waiting.json")).unwrap();
    fs::write(copy.join("config"), "").unwrap();

    let here = on_device(root.path());
    is_damaged(here.read(ALL));
    is_damaged(here.start());
    mend(&there).unwrap();
    assert_eq!(there.version().unwrap(), version);
    assert!(there.holds_repository());
}

/// The server's files, as `data.git`'s first commit holds them.
fn the_servers(files: &Files) {
    let read = files.read(ALL).unwrap();
    let read: Vec<_> = read.iter().map(|file| (&*file.path, &*file.text)).collect();
    let paths = [
        "README.md",
        "records/2020/one.json",
        "records/2021/two.json",
    ];
    assert_eq!(read, paths.map(|path| (path, FIRST)));
}

/// A take allowed to replace a copy started here does so only once `accept`
/// takes what was fetched (git-data-store#49). Until then, and when it is not
/// allowed, the copy started here and its saves are left exactly as they
/// were, and nothing is sent.
#[test]
fn a_copy_started_here_is_replaced_only_when_allowed_and_accepted() {
    let server = Server::start();
    let head = server.head();
    let root = tempdir().unwrap();
    let (here, commit) = started_with_saves(root.path());
    let before = snapshot(root.path());
    let is_as_it_was = |case: &str| {
        assert_eq!(snapshot(root.path()), before, "{case}");
        assert_eq!(here.copy_here().unwrap(), CopyHere::Started, "{case}");
        assert_eq!(here.read(ALL).unwrap().len(), 2, "{case}");
        assert_eq!(server.head(), head, "{case}");
    };
    let there = store(root.path(), &server.url());

    // Not allowed: `refresh_if` is refused before anything is fetched.
    let refused = there.refresh_if::<Error>(MAY_WRITE, |_| panic!("not asked"), &mut |_| {});
    let refused = refused.unwrap_err();
    assert!(
        refused.why().contains("started on this device"),
        "{refused:?}"
    );
    is_as_it_was("not allowed");

    // The fetch fails.
    let failed = there.refresh_if_replacing_started::<Error>(
        "not-a-token",
        |_| panic!("nothing was fetched to accept"),
        &mut |_| {},
    );
    assert!(failed.is_err(), "{failed:?}");
    is_as_it_was("the fetch failed");

    // The repository has no commit to take.
    let (url, _) = empty(&server);
    let nothing = store(root.path(), &url).refresh_if_replacing_started::<Error>(
        MAY_WRITE,
        |_| panic!("nothing was fetched to accept"),
        &mut |_| {},
    );
    assert!(nothing.is_err(), "{nothing:?}");
    is_as_it_was("an empty repository");

    // `accept` refuses what was fetched: its error is the one answered.
    let refused = there.refresh_if_replacing_started(
        MAY_WRITE,
        |files| {
            the_servers(files);
            Err(Error::Other("not this one".to_string()))
        },
        &mut |_| {},
    );
    assert_eq!(refused.unwrap_err().why(), "not this one");
    is_as_it_was("refused");

    // Allowed and accepted: the repository's copy is in its place.
    let mut accepted = false;
    there
        .refresh_if_replacing_started::<Error>(
            MAY_WRITE,
            |files| {
                the_servers(files);
                accepted = true;
                Ok(())
            },
            &mut |_| {},
        )
        .unwrap();
    assert!(accepted);
    assert_eq!(there.copy_here().unwrap(), CopyHere::Repository);
    let read = there.read(ALL).unwrap();
    let read: Vec<_> = read.iter().map(|file| &*file.path).collect();
    assert_eq!(
        read,
        [
            "README.md",
            "records/2020/one.json",
            "records/2021/two.json"
        ]
    );
    // Nothing of the copy started here is sent, or waits: it starts from
    // none waiting, fetched and backed up now.
    let waiting = there.waiting().unwrap();
    assert!(waiting.saves.is_empty() && waiting.disagreement.is_none() && !waiting.in_doubt);
    assert!(waiting.fetched.is_some() && waiting.backed_up == waiting.fetched);
    assert_eq!(server.head(), head);
    let copy = root.path().join("copy");
    assert_eq!(git(&copy, &["rev-parse", "main"]), head);
    assert_eq!(git(&copy, &["rev-parse", "refs/remotes/origin/main"]), head);
    assert!(!git(&copy, &["rev-list", "--all"]).contains(&commit));
    assert_eq!(git(&copy, &["fsck", "--strict", "--no-dangling"]), "");
    assert_eq!(beside(root.path()), ["copy", "waiting.json"]);
    // It is the repository's: a store with no repository reads none of it.
    assert!(here.read(ALL).is_err());
    // And a take allowed to replace a copy started here, over the
    // repository's own, is a refresh.
    let moved = Server::move_on(&server.repo());
    there
        .refresh_if_replacing_started::<Error>(MAY_WRITE, |_| Ok(()), &mut |_| {})
        .unwrap();
    assert_eq!(git(&copy, &["rev-parse", "main"]), moved);
}

/// A take allowed to replace a copy started here, killed once the
/// repository's is in its place and before `waiting.json` is written, leaves
/// the repository's copy with nothing waiting.
#[test]
fn a_take_over_a_copy_started_here_killed_once_it_is_replaced_leaves_the_repositorys() {
    let server = Server::start();
    let root = tempdir().unwrap();
    started_with_saves(root.path());
    let there = store(root.path(), &server.url());
    stopped_at("replace: copy replaced", || {
        there.refresh_if_replacing_started::<Error>(MAY_WRITE, |_| Ok(()), &mut |_| {})
    });
    // What the app does when it starts again.
    let there = store(root.path(), &server.url());
    assert_eq!(there.copy_here().unwrap(), CopyHere::Repository);
    assert_eq!(there.read(ALL).unwrap().len(), 3);
    let waiting = there.waiting().unwrap();
    assert!(waiting.saves.is_empty() && waiting.disagreement.is_none());
    assert_eq!(beside(root.path()), ["copy"]);
}

/// A copy set aside part-way through a refresh, which could not be put back,
/// stops a take allowed to replace a copy started here as it stops
/// `refresh_if`, before anything is fetched: it is not taken for no copy, and
/// is not removed by the copy fetched taking its place.
#[test]
fn a_copy_set_aside_and_not_put_back_stops_a_take_over_one_started_here() {
    use std::os::unix::fs::PermissionsExt;
    let server = Server::start();
    let root = tempdir().unwrap();
    started_with_saves(root.path());
    fs::rename(root.path().join("copy"), root.path().join("replaced")).unwrap();
    let before = snapshot(root.path());
    let writable = |mode| fs::set_permissions(root.path(), fs::Permissions::from_mode(mode));
    writable(0o555).unwrap();
    // As root, the directory is written all the same, and the copy put back.
    // Asked before either take, as root's would put the copy back and fetch.
    if fs::write(root.path().join("probe"), "").is_ok() {
        writable(0o755).unwrap();
        eprintln!("skipped: run as root, which can write any directory");
        return;
    }
    let there = store(root.path(), &server.url());
    let refused = there.refresh_if::<Error>(MAY_WRITE, |_| panic!("not asked"), &mut |_| {});
    let replacing = there.refresh_if_replacing_started::<Error>(
        MAY_WRITE,
        |_| panic!("nothing was fetched to accept"),
        &mut |_| {},
    );
    let after = snapshot(root.path());
    writable(0o755).unwrap();
    let (refused, replacing) = (refused.unwrap_err(), replacing.unwrap_err());
    assert!(refused.why().contains("set aside"), "{refused:?}");
    assert_eq!(replacing.why(), refused.why());
    assert_eq!(after, before);
    // Once it can be put back, it is, as it was.
    assert_eq!(
        on_device(root.path()).copy_here().unwrap(),
        CopyHere::Started
    );
}
