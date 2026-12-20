// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A copy started on the device connected to a repository, and its history
//! sent there (git-data-store#38).

use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use tempfile::tempdir;

use crate::testing::{
    git, in_parts_of, keep, stopped_at, store, when_at, writes, Server, MAY_WRITE,
};
use crate::{Error, GitStore, Settings};

const ALL: &str = "**";

/// The store with no repository in its settings.
pub(crate) fn on_device(root: &Path) -> GitStore {
    GitStore::new(
        root,
        Settings {
            repo_url: None,
            author_name: "Made Up".to_string(),
            author_email: "made-up@example.invalid".to_string(),
        },
    )
}

/// A copy started here with four saves of two files, the same in both, one
/// changed and changed back: its commits, oldest first.
pub(crate) fn started(root: &Path) -> Vec<String> {
    let store = on_device(root);
    store.start().unwrap();
    let saves = [
        ("a/one.json", "{}"),
        ("b.json", "{}"),
        ("a/one.json", "[]"),
        ("a/one.json", "{}"),
    ];
    for (path, text) in saves {
        keep(&store, None, &writes(&[(path, text)]), "Saved", "", None).unwrap();
    }
    history(&root.join("copy"), "main")
}

/// A repository's commits, oldest first.
fn history(repo: &Path, at: &str) -> Vec<String> {
    let commits = git(repo, &["rev-list", "--reverse", at]);
    commits.lines().map(str::to_string).collect()
}

/// The server's `empty.git`: its address, and where it is.
pub(crate) fn empty(server: &Server) -> (String, std::path::PathBuf) {
    let url = server.url().replace("data.git", "empty.git");
    let repo = server.repo().with_file_name("empty.git");
    // As GitHub does, every object sent is checked.
    git(&repo, &["config", "receive.fsckObjects", "true"]);
    (url, repo)
}

/// The copy is the repository's, as a clone would have left it, with every
/// commit of `history` on the server, nothing waiting, and nothing beside it
/// that a clone would not have.
fn is_connected(root: &Path, url: &str, server: &Path, history: &[String]) {
    let copy = root.join("copy");
    let tip = history.last().unwrap();
    assert_eq!(self::history(server, "main"), history);
    assert_eq!(git(server, &["fsck", "--strict", "--no-dangling"]), "");
    let refs = git(
        &copy,
        &["for-each-ref", "--format=%(refname) %(objectname)"],
    );
    assert_eq!(
        refs,
        format!("refs/heads/main {tip}\nrefs/remotes/origin/main {tip}")
    );
    assert_eq!(git(&copy, &["config", "remote.origin.url"]), url);
    let store = store(root, url);
    assert!(store.holds_repository());
    assert_eq!(store.read(ALL).unwrap().len(), 2);
    let waiting = store.waiting().unwrap();
    assert!(waiting.saves.is_empty() && waiting.disagreement.is_none());
    assert!(waiting.fetched.is_some() && waiting.backed_up.is_some());
    assert!(!waiting.in_doubt);
    let mut beside: Vec<_> = fs::read_dir(root).unwrap().flatten().collect();
    beside.sort_by_key(|entry| entry.file_name());
    let beside: Vec<_> = beside.iter().map(|entry| entry.file_name()).collect();
    assert_eq!(beside, ["copy", "waiting.json"]);
}

/// Whether any file under `directory` holds the token.
fn holds_the_token(directory: &Path) -> bool {
    fs::read_dir(directory).unwrap().flatten().any(|entry| {
        let path = entry.path();
        match entry.file_type().unwrap().is_dir() {
            true => holds_the_token(&path),
            false => {
                let data = fs::read(&path).unwrap();
                data.windows(MAY_WRITE.len())
                    .any(|w| w == MAY_WRITE.as_bytes())
            }
        }
    })
}

/// The copy is still one started here, as it was.
fn is_started_here(root: &Path, history: &[String]) {
    let copy = root.join("copy");
    assert_eq!(self::history(&copy, "main"), history);
    assert!(!git(&copy, &["config", "--list", "--local"]).contains("remote."));
    assert!(!root.join("waiting.json").exists());
    let store = on_device(root);
    assert!(store.holds_repository());
    assert_eq!(store.read(ALL).unwrap().len(), 2);
}

#[test]
fn a_copy_started_here_sends_its_history_to_an_empty_repository() {
    let server = Server::start();
    let (url, repo) = empty(&server);
    let root = tempdir().unwrap();
    let history = started(root.path());
    let store = store(root.path(), &url);
    let mut told = Vec::new();
    store
        .connect(MAY_WRITE, &mut |said| told.push(said.to_string()))
        .unwrap();
    let total = history.len();
    assert_eq!(
        told,
        [
            format!("Sending commits: 0 of {total}"),
            format!("Sending commits: {total} of {total}"),
        ],
        "{told:?}"
    );
    is_connected(root.path(), &url, &repo, &history);
    assert!(!holds_the_token(root.path()));
    // Done already: nothing more is sent, and nothing is said.
    let mut told = Vec::new();
    store
        .connect(MAY_WRITE, &mut |said| told.push(said.to_string()))
        .unwrap();
    assert!(told.is_empty(), "{told:?}");
    is_connected(root.path(), &url, &repo, &history);

    // A save made afterwards is sent at once, and one with no token waits
    // until it is sent.
    let sent = keep(
        &store,
        Some(MAY_WRITE),
        &writes(&[("c.json", "{}")]),
        "Third",
        "",
        None,
    );
    assert_eq!(sent.as_ref().unwrap().not_sent, None);
    assert_eq!(git(&repo, &["rev-parse", "main"]), sent.unwrap().commit);
    let kept = keep(
        &store,
        None,
        &writes(&[("d.json", "{}")]),
        "Fourth",
        "",
        None,
    )
    .unwrap();
    assert_eq!(store.waiting().unwrap().saves.len(), 1);
    store.send(MAY_WRITE).unwrap();
    assert!(store.waiting().unwrap().saves.is_empty());
    assert_eq!(git(&repo, &["rev-parse", "main"]), kept.commit);
    assert_eq!(git(&repo, &["fsck", "--strict", "--no-dangling"]), "");
    assert!(!holds_the_token(root.path()));
}

#[test]
fn a_copy_whose_history_is_partly_on_the_server_sends_the_rest() {
    let server = Server::start();
    let (url, repo) = empty(&server);
    let root = tempdir().unwrap();
    let history = started(root.path());
    let copy = root.path().join("copy");
    let first = format!("{}:refs/heads/main", history[2]);
    git(&copy, &["push", "--quiet", repo.to_str().unwrap(), &first]);
    store(root.path(), &url)
        .connect(MAY_WRITE, &mut |_| {})
        .unwrap();
    is_connected(root.path(), &url, &repo, &history);
}

#[test]
fn a_repository_with_a_history_of_its_own_is_refused() {
    let server = Server::start();
    let (url, repo) = empty(&server);
    // One with commits on its branch, and one with only another branch.
    Server::move_on(&repo);
    let on_another = server.url().replace("data.git", "another.git");
    let another = server.repo().with_file_name("another.git");
    git(
        &another,
        &["init", "--quiet", "--bare", "--initial-branch=main"],
    );
    git(&another, &["config", "http.receivepack", "true"]);
    Server::move_on(&another);
    git(&another, &["branch", "--quiet", "-m", "main", "elsewhere"]);
    for (url, repo, branch) in [(&url, &repo, "main"), (&on_another, &another, "elsewhere")] {
        let root = tempdir().unwrap();
        let history = started(root.path());
        let theirs = git(repo, &["rev-parse", branch]);
        let refused = store(root.path(), url).connect(MAY_WRITE, &mut |_| {});
        assert!(
            matches!(refused, Err(Error::HasOtherHistory(_))),
            "{refused:?}"
        );
        assert_eq!(
            git(repo, &["for-each-ref", "--format=%(objectname)"]),
            theirs
        );
        is_started_here(root.path(), &history);
    }
}

#[test]
fn a_connect_killed_at_each_step_is_connected_by_the_next_with_the_history_sent_once() {
    let points = [
        "connect: pushed",
        "connect: journal written",
        "connect: address written",
        "connect: origin moved",
    ];
    for point in points {
        let server = Server::start();
        let (url, repo) = empty(&server);
        let root = tempdir().unwrap();
        let history = started(root.path());
        stopped_at(point, || {
            store(root.path(), &url).connect(MAY_WRITE, &mut |_| {})
        });
        assert_eq!(self::history(&repo, "main"), history, "{point}");

        // What the app does when it starts again: before the journal, the
        // copy is one started here; after it, the repository's.
        let store = store(root.path(), &url);
        match point {
            "connect: pushed" => is_started_here(root.path(), &history),
            _ => {
                // The store the app keeps until `connect` answers, with no
                // address, is told to connect again, and changes nothing.
                let on_device = on_device(root.path());
                let told = |answer: Result<_, Error>| match answer {
                    Err(Error::Connecting { url: to, why }) => {
                        assert_eq!(to, url, "{point}");
                        assert!(why.contains(&url), "{why}");
                    }
                    answer => panic!("{point}: {answer:?}"),
                };
                told(on_device.read(ALL).map(drop));
                told(on_device.start());
                told(keep(&on_device, None, &writes(&[("c.json", "{}")]), "", "", None).map(drop));
                assert!(!on_device.holds_repository());
                assert_eq!(store.read(ALL).unwrap().len(), 2, "{point}");
                assert!(store.waiting().unwrap().disagreement.is_none(), "{point}");
            }
        }
        let pushed = Arc::new(AtomicBool::new(false));
        let noted = pushed.clone();
        server.before_next_push(move || {
            noted.store(true, Ordering::Relaxed);
            true
        });
        store.connect(MAY_WRITE, &mut |_| {}).unwrap();
        assert!(!pushed.load(Ordering::Relaxed), "sent twice after {point}");
        is_connected(root.path(), &url, &repo, &history);
    }
}

#[test]
fn a_push_cut_off_part_way_is_connected_by_the_next_whether_it_was_taken_or_not() {
    for taken in [false, true] {
        let server = Server::start();
        let (url, repo) = empty(&server);
        let root = tempdir().unwrap();
        let history = started(root.path());
        match taken {
            true => server.take_next_push_unanswered(),
            false => server.before_next_push(|| false),
        }
        let store = store(root.path(), &url);
        assert!(store.connect(MAY_WRITE, &mut |_| {}).is_err());
        let there = git(&repo, &["for-each-ref", "--format=%(objectname)"]);
        assert_eq!(there.is_empty(), !taken);
        is_started_here(root.path(), &history);
        store.connect(MAY_WRITE, &mut |_| {}).unwrap();
        is_connected(root.path(), &url, &repo, &history);
    }
}

#[test]
fn only_a_copy_started_here_is_connected_and_only_to_the_settings_repository() {
    let server = Server::start();
    let (url, _) = empty(&server);
    let root = tempdir().unwrap();
    let refused = on_device(root.path()).connect(MAY_WRITE, &mut |_| {});
    assert!(
        matches!(refused, Err(Error::NoRepository(_))),
        "{refused:?}"
    );
    // No copy.
    assert!(store(root.path(), &url)
        .connect(MAY_WRITE, &mut |_| {})
        .is_err());
    assert!(fs::read_dir(root.path()).unwrap().next().is_none());
    // Another repository's copy is neither sent nor changed.
    let other = tempdir().unwrap();
    crate::testing::refresh(&store(other.path(), &server.url())).unwrap();
    let refused = store(other.path(), &url).connect(MAY_WRITE, &mut |_| {});
    assert!(matches!(refused, Err(Error::Other(_))), "{refused:?}");
    assert!(git(
        &server.repo().with_file_name("empty.git"),
        &["for-each-ref"]
    )
    .is_empty());
}

/// The server's refs, as git says them.
fn refs_of(repo: &Path) -> String {
    git(repo, &["for-each-ref", "--format=%(refname) %(objectname)"])
}

#[test]
fn a_branch_made_on_the_server_during_a_connect_is_the_copys_or_another_history() {
    // Made before the push is told where the branches are: `main` at the
    // copy's tip (an earlier push of it, landing late), or at another
    // history, or only another branch. Then made once its pack is there,
    // before git looks at it: `main` at another history.
    for case in ["late", "other", "another branch", "other, after the pack"] {
        let server = Server::start();
        let (url, repo) = empty(&server);
        let root = tempdir().unwrap();
        let history = started(root.path());
        let (copy, there) = (root.path().join("copy"), repo.clone());
        let tip = format!("{}:refs/heads/main", history.last().unwrap());
        match case {
            "late" => server.before_next_push_refs(move || {
                git(&copy, &["push", "--quiet", there.to_str().unwrap(), &tip]);
            }),
            "other" => server.before_next_push_refs(move || {
                Server::move_on(&there);
            }),
            "another branch" => server.before_next_push_refs(move || {
                Server::move_on(&there);
                git(&there, &["branch", "--quiet", "-m", "main", "elsewhere"]);
            }),
            _ => server.before_next_push(move || {
                Server::move_on(&there);
                true
            }),
        }
        let connected = store(root.path(), &url).connect(MAY_WRITE, &mut |_| {});
        if case == "late" {
            connected.unwrap();
            is_connected(root.path(), &url, &repo, &history);
            continue;
        }
        assert!(
            matches!(connected, Err(Error::HasOtherHistory(_))),
            "{case}: {connected:?}"
        );
        let refs = refs_of(&repo);
        assert_eq!(refs.lines().count(), 1, "{case}: {refs}");
        assert!(!refs.contains(history.last().unwrap()), "{case}");
        is_started_here(root.path(), &history);
    }
}

#[test]
fn a_copy_whose_configuration_would_not_make_it_the_repositorys_is_refused_before_anything_is_sent()
{
    let server = Server::start();
    let (url, repo) = empty(&server);
    let cases: [&dyn Fn(&Path); 3] = [
        &|copy| fs::write(copy.join("config"), "[core\n\tbare = ").unwrap(),
        &|copy| {
            git(
                copy,
                &["config", "url.https://elsewhere.invalid/.insteadOf", &url],
            );
        },
        &|copy| {
            git(
                copy,
                &[
                    "config",
                    "url.https://elsewhere.invalid/.pushInsteadOf",
                    &url,
                ],
            );
        },
    ];
    for (case, made) in cases.iter().enumerate() {
        let root = tempdir().unwrap();
        started(root.path());
        let copy = root.path().join("copy");
        made(&copy);
        let config = fs::read(copy.join("config")).unwrap();
        let refused = store(root.path(), &url).connect(MAY_WRITE, &mut |_| {});
        assert!(refused.is_err(), "{case}");
        assert_eq!(refs_of(&repo), "", "{case}");
        assert!(!root.path().join("waiting.json").exists(), "{case}");
        assert_eq!(fs::read(copy.join("config")).unwrap(), config, "{case}");
        assert!(!copy.join("refs/remotes").exists(), "{case}");
    }
}

/// Where each push left the server's branch, oldest first: its reflog, which
/// git keeps once `logged` has it do so.
fn pushed_to(repo: &Path) -> Vec<String> {
    let mut moves: Vec<_> = git(repo, &["reflog", "show", "--format=%H", "main"])
        .lines()
        .map(str::to_string)
        .collect();
    moves.reverse();
    moves
}

/// Have the server's git note where each push leaves its branch.
fn logged(repo: &Path) {
    git(repo, &["config", "core.logAllRefUpdates", "true"]);
}

/// Connect, and answer what it said through its `Progress`.
fn connect_saying(store: &GitStore) -> (Result<(), Error>, Vec<String>) {
    let mut told = Vec::new();
    let connected = store.connect(MAY_WRITE, &mut |said| told.push(said.to_string()));
    (connected, told)
}

/// The lines a connect says of so many commits, a part of two at a time.
fn said_in_twos(total: usize) -> Vec<String> {
    let mut sent: Vec<_> = (0..total).step_by(2).collect();
    sent.push(total);
    let said = sent
        .iter()
        .map(|sent| format!("Sending commits: {sent} of {total}"));
    said.collect()
}

#[test]
fn a_history_of_several_parts_is_sent_in_as_many_pushes() {
    // Two commits to a part, in place of a hundred, so that a history of
    // five is three parts.
    in_parts_of(2);
    let server = Server::start();
    let (url, repo) = empty(&server);
    logged(&repo);
    let root = tempdir().unwrap();
    let history = started(root.path());
    let (connected, told) = connect_saying(&store(root.path(), &url));
    connected.unwrap();
    assert_eq!(told, said_in_twos(5));
    // Each push made the branch, or moved it on from where the last left it,
    // to the end of its part.
    assert_eq!(pushed_to(&repo), [&*history[1], &history[3], &history[4]]);
    is_connected(root.path(), &url, &repo, &history);
}

#[test]
fn a_connect_killed_between_parts_sends_only_the_rest_when_connected_again() {
    in_parts_of(2);
    let server = Server::start();
    let (url, repo) = empty(&server);
    logged(&repo);
    let root = tempdir().unwrap();
    let history = started(root.path());
    stopped_at("connect: part pushed", || {
        store(root.path(), &url).connect(MAY_WRITE, &mut |_| {})
    });
    assert_eq!(pushed_to(&repo), [&*history[1]]);
    is_started_here(root.path(), &history);

    let (connected, told) = connect_saying(&store(root.path(), &url));
    connected.unwrap();
    assert_eq!(told, said_in_twos(3));
    assert_eq!(pushed_to(&repo), [&*history[1], &history[3], &history[4]]);
    is_connected(root.path(), &url, &repo, &history);
}

#[test]
fn a_branch_moved_by_another_between_parts_is_another_history() {
    in_parts_of(2);
    let server = Server::start();
    let (url, repo) = empty(&server);
    let root = tempdir().unwrap();
    let history = started(root.path());
    let there = repo.clone();
    when_at("connect: part pushed", move || {
        Server::move_on(&there);
    });
    let (connected, told) = connect_saying(&store(root.path(), &url));
    assert!(
        matches!(connected, Err(Error::HasOtherHistory(_))),
        "{connected:?}"
    );
    assert_eq!(told, said_in_twos(5)[..2]);
    // The server keeps the other's commit, on the first part, and nothing
    // more of this copy's.
    let theirs = git(&repo, &["rev-parse", "main"]);
    assert_eq!(git(&repo, &["rev-parse", "main^"]), history[1]);
    assert_eq!(refs_of(&repo), format!("refs/heads/main {theirs}"));
    is_started_here(root.path(), &history);
}
