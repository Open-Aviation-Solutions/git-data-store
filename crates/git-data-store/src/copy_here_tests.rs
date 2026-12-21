// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What the copy here is, as a host asks it (git-data-store#40).

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use tempfile::tempdir;

use crate::connect_tests::{empty, on_device, started};
use crate::testing::{fetched, git, refresh, stopped_at, store, Server, MAY_WRITE};
use crate::{CopyHere, Error};

const ALL: &str = "**";

/// What the copy under `root` is, to a store with no address and to one
/// with `url`: the same, whatever the settings name.
fn is(root: &Path, url: &str) -> CopyHere {
    let here = on_device(root).copy_here().unwrap();
    assert_eq!(store(root, url).copy_here().unwrap(), here);
    here
}

#[test]
fn each_answer_over_a_copy_made_for_it() {
    let server = Server::start();
    let url = server.url();

    let root = tempdir().unwrap();
    assert_eq!(is(root.path(), &url), CopyHere::None);

    on_device(root.path()).start().unwrap();
    assert_eq!(is(root.path(), &url), CopyHere::Started);

    fs::remove_file(root.path().join("copy").join(crate::KEEPS_SAVES)).unwrap();
    assert_eq!(is(root.path(), &url), CopyHere::Damaged);

    let (_, root) = fetched(&url);
    assert_eq!(is(root.path(), &url), CopyHere::Repository);
    // Another repository's is a repository's all the same.
    let elsewhere = url.replace("data.git", "elsewhere.git");
    assert_eq!(is(root.path(), &elsewhere), CopyHere::Repository);

    // Spelled so for a host.
    let spelled = [
        CopyHere::None,
        CopyHere::Repository,
        CopyHere::Started,
        CopyHere::Damaged,
    ]
    .map(|here| serde_json::to_string(&here).unwrap());
    assert_eq!(
        spelled,
        [
            r#""none""#,
            r#""repository""#,
            r#""started""#,
            r#""damaged""#
        ]
    );
}

/// Where `holds_repository` and `exists` say no copy can be used, what is
/// here is still told: a repository's copy with no commit yet, and a copy
/// started here whose branch can't be read.
#[test]
fn a_copy_that_cant_be_used_is_still_what_it_is() {
    let server = Server::start();
    let (url, _) = empty(&server);
    let root = tempdir().unwrap();
    let there = store(root.path(), &url);
    refresh(&there).unwrap();
    assert!(!there.exists() && !there.holds_repository());
    assert_eq!(is(root.path(), &url), CopyHere::Repository);

    let root = tempdir().unwrap();
    started(root.path());
    git(
        &root.path().join("copy"),
        &["update-ref", "-d", "refs/heads/main"],
    );
    let here = on_device(root.path());
    assert!(!here.exists() && !here.holds_repository());
    assert_eq!(is(root.path(), &url), CopyHere::Started);
}

/// A server's ref plainly on disk shows a repository's copy, though the packed
/// refs can't be read: each is read alone, and with no address and no
/// `waiting.json` that ref alone tells it.
#[test]
fn a_servers_ref_shows_a_repository_though_the_packed_refs_cant_be_read() {
    let server = Server::start();
    let url = server.url();
    let (_, root) = fetched(&url);
    let copy = root.path().join("copy");
    let at = git(&copy, &["rev-parse", "refs/remotes/origin/main"]);
    git(&copy, &["config", "--unset", "remote.origin.url"]);
    let _ = fs::remove_file(root.path().join("waiting.json"));
    let _ = fs::remove_file(copy.join("packed-refs"));
    fs::create_dir(copy.join("packed-refs")).unwrap();
    fs::create_dir_all(copy.join("refs/remotes/origin")).unwrap();
    fs::write(copy.join("refs/remotes/origin/main"), at).unwrap();
    assert_eq!(is(root.path(), &url), CopyHere::Repository);
}

/// Where the disk won't say whether a file is there (a link that leads to
/// itself), it is the error, and the file is not taken to be absent.
#[test]
fn a_disk_that_wont_say_is_an_error() {
    for file in ["copy/keeps-saves", "waiting.json"] {
        let root = tempdir().unwrap();
        started(root.path());
        let path = root.path().join(file);
        let _ = fs::remove_file(&path);
        std::os::unix::fs::symlink(&path, &path).unwrap();
        let answer = on_device(root.path()).copy_here();
        assert!(answer.is_err(), "{file}: {answer:?}");
    }
}

/// A copy whose connect was stopped once its journal was written is the
/// repository's, and a store with no address is told that repository's
/// address as a value, with which connecting again finishes it.
#[test]
fn a_connect_stopped_after_its_journal_answers_the_address_to_connect_again_with() {
    let server = Server::start();
    let (url, repo) = empty(&server);
    let root = tempdir().unwrap();
    let history = started(root.path());
    stopped_at("connect: journal written", || {
        store(root.path(), &url).connect(MAY_WRITE, &mut |_| {})
    });
    let here = on_device(root.path());
    assert_eq!(here.copy_here().unwrap(), CopyHere::Repository);
    let to = match here.read(ALL) {
        Err(Error::Connecting { url, .. }) => url,
        answer => panic!("{answer:?}"),
    };
    assert_eq!(to, url);

    let there = store(root.path(), &to);
    there.connect(MAY_WRITE, &mut |_| {}).unwrap();
    assert_eq!(there.copy_here().unwrap(), CopyHere::Repository);
    assert_eq!(there.read(ALL).unwrap().len(), 2);
    let on_server = git(&repo, &["rev-list", "--reverse", "main"]);
    assert_eq!(on_server.lines().collect::<Vec<_>>(), history);
    assert!(fs::read_to_string(root.path().join("waiting.json"))
        .is_ok_and(|waiting| !waiting.contains("journal")));
}

/// Until a disconnect has finished, the copy is still the repository's
/// (the rule's evidence is there to its last step), and once it has, one
/// started here.
#[test]
fn a_copy_part_way_through_a_disconnect_is_still_the_repositorys() {
    let server = Server::start();
    let url = server.url();
    let points = [
        "disconnect: journal written",
        "disconnect: server's refs removed",
        "disconnect: address removed",
    ];
    for point in points {
        let (there, root) = fetched(&url);
        stopped_at(point, || there.disconnect());
        assert_eq!(is(root.path(), &url), CopyHere::Repository, "{point}");
        there.disconnect().unwrap();
        assert_eq!(is(root.path(), &url), CopyHere::Started, "{point}");
    }
}

/// Asked from a refresh's `Progress`, which is called while the refresh holds
/// the copy, it is an error, and does not wait for the refresh for ever.
#[test]
fn asked_from_within_a_refresh_it_is_an_error_and_does_not_wait() {
    let server = Server::start();
    let url = server.url();
    let root = tempdir().unwrap();
    let path = root.path().to_path_buf();
    let (done, finished) = mpsc::channel();
    thread::spawn(move || {
        let there = store(&path, &url);
        let within = store(&path, &url);
        let mut answers = Vec::new();
        let refreshed = there.refresh(MAY_WRITE, &mut |_| answers.push(within.copy_here()));
        let _ = done.send((refreshed, answers));
    });
    let (refreshed, answers) = finished
        .recv_timeout(Duration::from_secs(60))
        .expect("it waited for the refresh");
    refreshed.unwrap();
    assert!(!answers.is_empty());
    for answer in answers {
        assert!(
            matches!(&answer, Err(Error::Other(why)) if why.contains("callback")),
            "{answer:?}"
        );
    }
    // Once the refresh is done, it answers.
    assert_eq!(is(root.path(), &server.url()), CopyHere::Repository);
}

/// A copy set aside by a refresh that was killed, which can't be put back
/// (the directory can't be written), is an error, and not taken for none;
/// and it is not removed.
#[test]
fn a_copy_set_aside_and_not_put_back_is_an_error_and_not_none() {
    let root = tempdir().unwrap();
    started(root.path());
    let (copy, aside) = (root.path().join("copy"), root.path().join("replaced"));
    fs::rename(&copy, &aside).unwrap();
    let writable = |mode| fs::set_permissions(root.path(), fs::Permissions::from_mode(mode));
    writable(0o555).unwrap();
    // As root, the directory is written all the same, and the copy put back.
    let as_root = fs::write(root.path().join("probe"), "").is_ok();
    let answer = on_device(root.path()).copy_here();
    let (there, back) = (aside.exists(), copy.exists());
    writable(0o755).unwrap();
    if as_root {
        eprintln!("skipped: run as root, which can write any directory");
        return;
    }
    assert!(answer.is_err(), "{answer:?}");
    assert!(there && !back);
    // Once it can be put back, it is.
    assert_eq!(
        on_device(root.path()).copy_here().unwrap(),
        CopyHere::Started
    );
    assert!(!aside.exists());
}
