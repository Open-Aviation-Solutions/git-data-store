// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What a sign-in to GitHub reaches, asked of a made-up server on this machine.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread::sleep;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::github::{server, Account, Api, Installation, Repository, Visibility};
use super::testing::*;
use super::*;
use crate::testing::thief;
use crate::transport::{post_form, TEST_WAIT};

fn api(fake: &Fake) -> Api {
    Api::at(&format!("http://127.0.0.1:{}", fake.port)).unwrap()
}

fn token() -> Token {
    Token::new("hush-access-1")
}

fn installations(total: usize, installations: &[Value]) -> Answer {
    says(json!({ "total_count": total, "installations": installations }))
}

fn on(id: u64, login: &str) -> Value {
    json!({ "id": id, "account": { "login": login, "id": 42 }, "suspended_at": null })
}

/// A page of so many repositories in all, each of them private.
fn repositories(total: usize, names: &[&str]) -> Answer {
    let repository = |name: &&str| {
        let id = name
            .bytes()
            .fold(0, |id, byte| id * 31 % 1_000_003 + u64::from(byte));
        json!({
            "id": id,
            "full_name": name,
            "clone_url": format!("https://github.com/{name}.git"),
            "private": true,
            "default_branch": "main",
        })
    };
    let repositories: Vec<Value> = names.iter().map(repository).collect();
    says(json!({ "total_count": total, "repositories": repositories }))
}

fn installed(account: &str, names: &[&str]) -> Installation {
    let repository = |name: &&str| Repository {
        full_name: name.to_string(),
        url: format!("https://github.com/{name}.git"),
        visibility: Visibility::Private,
    };
    Installation {
        account: Some(account.to_string()),
        suspended: false,
        unreadable: false,
        repositories: names.iter().map(repository).collect(),
    }
}

/// A 403 of GitHub's with one more header.
fn forbidden(header: &str) -> Answer {
    let body = "{\"message\": \"Forbidden\"}";
    let length = body.len();
    raw(&format!(
        "HTTP/1.1 403 Forbidden\r\n{header}\r\nContent-Length: {length}\r\n\r\n{body}"
    ))
}

/// Every way GitHub says that it was asked too often, of those it documents or
/// did.
fn limits() -> Vec<Answer> {
    let mut limits = vec![
        status(429, ""),
        forbidden("X-RateLimit-Remaining: 0"),
        forbidden("Retry-After: 60"),
    ];
    let guide = "https://docs.github.com/rest/using-the-rest-api/rate-limits-for-the-rest-api";
    for said in [
        json!({ "message": "You have exceeded a secondary rate limit" }),
        json!({ "message": "Secondary Rate Limit exceeded" }),
        json!({ "message": "You have triggered an abuse detection mechanism" }),
        json!({ "message": "Slow down", "documentation_url": guide }),
    ] {
        limits.push(status(403, &said.to_string()));
    }
    limits
}

fn paths(fake: &Fake) -> Vec<String> {
    fake.sent().into_iter().map(|(path, _)| path).collect()
}

#[test]
fn the_account_is_who_signed_in_with_an_email_only_where_it_is_shown() {
    let fake = Fake::start([
        says(json!({ "login": "amelia", "id": 42, "name": "Amelia Example", "email": null })),
        says(json!({ "login": "amelia", "id": 42, "name": null, "email": "amelia@example.test" })),
    ]);
    let hidden = Account {
        login: "amelia".to_string(),
        id: 42,
        name: Some("Amelia Example".to_string()),
        email: None,
    };
    let shown = Account {
        name: None,
        email: Some("amelia@example.test".to_string()),
        ..hidden.clone()
    };
    assert_eq!(api(&fake).account(&token()), Ok(hidden));
    assert_eq!(api(&fake).account(&token()), Ok(shown));

    let head = &fake.heads()[0];
    for line in [
        "get /user http/1.1\r\n",
        "authorization: bearer hush-access-1\r\n",
        "accept: application/vnd.github+json\r\n",
        "x-github-api-version: 2026-03-10\r\n",
        "user-agent: git-data-store\r\n",
    ] {
        assert!(head.contains(line), "{line:?} is not in {head}");
    }
    // Once: not git's name beside it.
    assert_eq!(head.matches("user-agent:").count(), 1, "{head}");
}

#[test]
fn installed_nowhere_is_none_and_no_error() {
    let fake = Fake::start([installations(0, &[])]);
    assert_eq!(api(&fake).installations(&token()), Ok(vec![]));
    assert_eq!(paths(&fake), ["/user/installations?per_page=100&page=1"]);
}

#[test]
fn each_repository_is_with_the_account_its_installation_is_on() {
    let fake = Fake::start([
        installations(
            3,
            &[on(7, "amelia"), on(8, "example-school"), on(9, "empty")],
        ),
        repositories(1, &["amelia/my-flying"]),
        repositories(2, &["example-school/rosters", "example-school/records"]),
        repositories(0, &[]),
    ]);
    let found = api(&fake).installations(&token());
    let expected = vec![
        installed("amelia", &["amelia/my-flying"]),
        installed(
            "example-school",
            &["example-school/rosters", "example-school/records"],
        ),
        installed("empty", &[]),
    ];
    assert_eq!(found, Ok(expected));
    assert_eq!(
        paths(&fake)[1..],
        [7, 8, 9].map(|id| format!("/user/installations/{id}/repositories?per_page=100&page=1"))
    );
}

/// `private` says it, and `visibility` can only make it less than private or
/// public.
#[test]
fn a_repository_is_private_only_where_all_that_github_says_agrees() {
    use Visibility::*;
    let said = [
        (json!({ "private": true }), Private),
        (json!({ "private": true, "visibility": null }), Private),
        (json!({ "private": true, "visibility": "private" }), Private),
        (
            json!({ "private": true, "visibility": "internal" }),
            Internal,
        ),
        (json!({ "private": false }), Public),
        (json!({ "private": false, "visibility": null }), Public),
        (json!({ "private": false, "visibility": "public" }), Public),
        (json!({}), NotSaid),
        (json!({ "private": null }), NotSaid),
        (json!({ "visibility": "private" }), NotSaid),
        (json!({ "private": null, "visibility": "private" }), NotSaid),
        (json!({ "visibility": "internal" }), NotSaid),
        (json!({ "visibility": "public" }), NotSaid),
        (json!({ "private": true, "visibility": "public" }), NotSaid),
        (
            json!({ "private": false, "visibility": "private" }),
            NotSaid,
        ),
        (
            json!({ "private": false, "visibility": "internal" }),
            NotSaid,
        ),
        (json!({ "private": true, "visibility": "secret" }), NotSaid),
        (json!({ "private": false, "visibility": "secret" }), NotSaid),
        (json!({ "private": true, "visibility": "" }), NotSaid),
    ];
    let listed = said.iter().zip(1..).map(|((says, _), id)| {
        let mut repository = says.clone();
        repository["id"] = json!(id);
        repository["full_name"] = json!(format!("amelia/{id}"));
        repository["clone_url"] = json!(format!("https://github.com/amelia/{id}.git"));
        repository
    });
    let listed: Vec<Value> = listed.collect();
    let fake = Fake::start([
        installations(1, &[on(7, "amelia")]),
        says(json!({ "total_count": listed.len(), "repositories": listed })),
    ]);
    let found = api(&fake).installations(&token()).unwrap();
    assert_eq!(found[0].repositories.len(), said.len());
    for (found, (says, expected)) in found[0].repositories.iter().zip(said) {
        assert_eq!(found.visibility, expected, "{says}");
    }
}

#[test]
fn a_suspended_installation_is_said_and_its_repositories_not_asked_for() {
    let suspended = json!({
        "id": 7, "account": { "login": "amelia" }, "suspended_at": "2026-12-01T00:00:00Z",
    });
    let enterprise = json!({ "id": 8, "account": { "slug": "example" } });
    let unnamed = json!({ "id": 9, "account": null });
    let fake = Fake::start([
        installations(3, &[suspended, enterprise, unnamed]),
        repositories(0, &[]),
        repositories(0, &[]),
    ]);
    let found = api(&fake).installations(&token()).unwrap();
    let expected = [
        Installation {
            suspended: true,
            ..installed("amelia", &[])
        },
        installed("example", &[]),
        Installation {
            account: None,
            ..installed("", &[])
        },
    ];
    assert_eq!(found, expected);
    assert_eq!(fake.sent().len(), 3);
}

/// An organisation that lets in no sign-in without its own, or only some
/// networks, or an installation removed since: the others are still found.
#[test]
fn an_installation_github_refuses_to_list_hides_no_other() {
    let words = "{\"message\": \"hush-why\"}";
    let refusals = || {
        [
            status(403, words),
            forbidden("X-GitHub-SSO: required; url=https://example.test/hush-sso"),
            status(404, words),
        ]
    };
    for n in 0..refusals().len() {
        let refusal = || refusals().into_iter().nth(n).unwrap();
        let fake = Fake::start([
            installations(3, &[on(7, "strict"), on(8, "part"), on(9, "amelia")]),
            refusal(),
            repositories(2, &["part/a"]),
            refusal(),
            repositories(1, &["amelia/my-flying"]),
        ]);
        let unreadable = |account| Installation {
            unreadable: true,
            ..installed(account, &[])
        };
        let expected = vec![
            unreadable("strict"),
            unreadable("part"),
            installed("amelia", &["amelia/my-flying"]),
        ];
        let found = api(&fake).installations(&token());
        assert!(!format!("{found:?}").contains(SECRET), "{found:?}");
        assert_eq!(found, Ok(expected), "{n}");

        // Of the installations themselves, it leaves nothing to answer.
        let error = api(&Fake::start([refusal()])).installations(&token());
        assert!(matches!(error, Err(Error::Other(_))), "{n}: {error:?}");
    }
}

/// What is about the token, or the asking, is not taken for one
/// installation's.
#[test]
fn a_limit_as_an_installation_is_read_fails_the_call() {
    for (n, limit) in limits().into_iter().enumerate() {
        let fake = Fake::start([installations(1, &[on(7, "amelia")]), limit]);
        let found = api(&fake).installations(&token());
        assert!(
            matches!(found, Err(Error::Unreachable(_))),
            "{n}: {found:?}"
        );
    }
}

/// A proxy's page, say. It would be answered for the next installation too.
#[test]
fn a_refusal_that_is_not_githubs_fails_the_call() {
    for body in [
        "",
        "<html>Blocked</html>",
        "{\"message\": \"Not Fou",
        "[\"message\"]",
        "{}",
        "{\"message\": null}",
        &format!("{{\"message\": \"{}\"}}", "x".repeat(5 * 1024 * 1024)),
    ] {
        for code in [403, 404] {
            let refusal = || status(code, body);
            let fake = Fake::start([installations(1, &[on(7, "amelia")]), refusal()]);
            let start = &body[..body.len().min(30)];
            for error in [
                api(&fake).installations(&token()).map(|_| ()),
                api(&Fake::start([refusal()])).account(&token()).map(|_| ()),
            ] {
                assert!(
                    matches!(error, Err(Error::Unreachable(_))),
                    "{code} {start:?}: {error:?}"
                );
            }
        }
    }
}

/// Of installations and of repositories, and however short a page is.
#[test]
fn every_page_of_a_list_is_read() {
    let names: Vec<String> = (0..250).map(|n| format!("amelia/{n}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let reversed: Vec<&str> = names[..100].iter().rev().copied().collect();
    let fake = Fake::start([
        installations(2, &[on(7, "amelia")]),
        installations(2, &[on(8, "example-school")]),
        installations(2, &[on(7, "amelia")]),
        repositories(250, &names[..100]),
        repositories(250, &names[100..190]),
        repositories(250, &names[190..]),
        // Again, all but the last: the order within one says nothing.
        repositories(250, &reversed),
        repositories(250, &names[100..190]),
        repositories(1, &["example-school/records"]),
    ]);
    let found = api(&fake).installations(&token());
    let expected = vec![
        installed("amelia", &names),
        installed("example-school", &["example-school/records"]),
    ];
    assert_eq!(found, Ok(expected));
    let asked = paths(&fake);
    assert_eq!(asked[1], "/user/installations?per_page=100&page=2");
    let pages = [1, 2, 3, 1, 2];
    assert_eq!(
        asked[3..8],
        pages.map(|n| format!("/user/installations/7/repositories?per_page=100&page={n}"))
    );
}

#[test]
fn a_part_of_a_list_is_never_answered_as_the_whole() {
    let two = ["amelia/a", "amelia/b"];
    for (what, second) in [
        ("lost", hangs_up()),
        ("failed", status(502, "{\"message\": \"Server Error\"}")),
        ("one was removed", repositories(2, &["amelia/c"])),
        ("one was added", repositories(4, &["amelia/c"])),
        ("no more came", repositories(3, &[])),
        ("too many came", repositories(3, &two)),
        ("too long", status(200, &"x".repeat(5 * 1024 * 1024))),
    ] {
        let fake = Fake::start([
            installations(1, &[on(7, "amelia")]),
            repositories(3, &two),
            second,
        ]);
        let found = api(&fake).installations(&token());
        assert!(
            matches!(found, Err(Error::Unreachable(_))),
            "{what}: {found:?}"
        );
        assert_eq!(fake.sent().len(), 3, "{what}");
    }
}

/// One removed and one added as the list is read, of a, b, c, d and e in pages
/// of two: there are as many as before, and as many come.
#[test]
fn a_list_that_changed_and_kept_its_length_is_not_answered() {
    for (what, pages) in [
        (
            "b went from page 1, so c was passed over",
            ["a b", "d e", "f", "a c", "d e"],
        ),
        (
            "c went from page 2, so e was passed over",
            ["a b", "c d", "f", "a b", "d e"],
        ),
        (
            "one came first, so b came twice",
            ["a b", "b c", "d", "f a", "b c"],
        ),
    ] {
        let page = |names: &str| repositories(5, &names.split(' ').collect::<Vec<_>>());
        let fake = Fake::start([installations(1, &[on(7, "amelia")])]);
        for names in pages {
            fake.answers(page(names));
        }
        let found = api(&fake).installations(&token());
        assert!(
            matches!(found, Err(Error::Unreachable(_))),
            "{what}: {found:?}"
        );
    }
}

/// As many come as GitHub says there are, but one of them twice, so another was
/// passed over: on the last page, which is not read again, or within the only one.
#[test]
fn a_repository_listed_twice_is_not_answered() {
    let one = |id: u64, private: bool| {
        json!({
            "id": id,
            "full_name": format!("amelia/{id}"),
            "clone_url": format!("https://github.com/amelia/{id}.git"),
            "private": private,
        })
    };
    let page = |listed: &[Value]| says(json!({ "total_count": 3, "repositories": listed }));
    let (first, second) = ([one(1, true)], [one(2, true)]);
    let across = vec![
        page(&first),
        page(&second),
        page(&[one(1, false)]),
        page(&first),
        page(&second),
    ];
    let within = vec![page(&[one(1, true), one(2, true), one(1, false)])];
    for (what, pages) in [("across pages", across), ("within one", within)] {
        let fake = Fake::start([installations(1, &[on(7, "amelia")])]);
        for page in pages {
            fake.answers(page);
        }
        let found = api(&fake).installations(&token());
        assert!(
            matches!(found, Err(Error::Unreachable(_))),
            "{what}: {found:?}"
        );
    }
}

/// The first page of two is read again, and one thing GitHub says of its
/// repository is another by then. Only what is answered of it counts.
#[test]
fn a_repository_that_changed_as_the_list_was_read_is_not_answered_as_it_was() {
    let before = json!({
        "id": 1,
        "full_name": "amelia/a",
        "clone_url": "https://github.com/amelia/a.git",
        "private": true,
        "stargazers_count": 0,
    });
    let page = |one: &Value| says(json!({ "total_count": 2, "repositories": [one] }));
    for (field, now, stands) in [
        ("private", json!(false), false),
        ("private", json!(null), false),
        ("visibility", json!("internal"), false),
        ("full_name", json!("amelia/b"), false),
        ("clone_url", json!("https://github.com/amelia/b.git"), false),
        ("stargazers_count", json!(1), true),
    ] {
        let mut after = before.clone();
        after[field] = now;
        let fake = Fake::start([
            installations(1, &[on(7, "amelia")]),
            page(&before),
            repositories(2, &["amelia/last"]),
            page(&after),
        ]);
        let found = api(&fake).installations(&token());
        if stands {
            assert_eq!(
                found,
                Ok(vec![installed("amelia", &["amelia/a", "amelia/last"])])
            );
        } else {
            assert!(
                matches!(found, Err(Error::Unreachable(_))),
                "{after}: {found:?}"
            );
        }
        assert_eq!(fake.sent().len(), 4, "{after}");
    }
}

/// An answer that takes longer than a wait, but never stops for as long, is
/// read. One that stops is given up, and so is one to a sign-in, which is short.
#[test]
fn a_slow_answer_is_given_time() {
    const WAIT: Duration = Duration::from_secs(1);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for (n, stream) in listener.incoming().flatten().enumerate() {
            std::thread::spawn(move || {
                let mut stream = stream;
                let _ = stream.read(&mut [0; 4096]);
                let body = json!({ "login": "amelia", "id": 42 }).to_string();
                let length = body.len();
                let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\n\r\n");
                let _ = stream.write_all(head.as_bytes());
                for part in body.as_bytes().chunks(length.div_ceil(6)) {
                    // The second stops there.
                    sleep(if n == 1 { 5 * WAIT } else { WAIT / 4 });
                    let _ = stream.write_all(part);
                }
            });
        }
    });
    TEST_WAIT.set(WAIT);
    let api = Api::at(&url).unwrap();
    let start = Instant::now();
    assert_eq!(api.account(&token()).unwrap().login, "amelia");
    assert!(start.elapsed() > WAIT, "too fast to show anything");

    let stopped = api.account(&token());
    assert!(matches!(stopped, Err(Error::Unreachable(_))), "{stopped:?}");
    let form = post_form(&url.parse().unwrap(), &[]);
    assert!(matches!(form, Err(Error::Unreachable(_))), "{form:?}");
}

/// Another caller's renewal ends the token as the list is read. What a host
/// does then finds everything again with the new one, and notes it.
#[test]
fn a_token_renewed_part_way_is_refused_and_the_next_one_finds_it_all() {
    let clock = clock();
    let keep = keeps(kept(&clock, HOUR));
    let fake = Fake::start([
        installations(1, &[on(7, "amelia")]),
        status(401, "{\"message\": \"Bad credentials\"}"),
        grant(2),
        installations(1, &[on(7, "amelia")]),
        repositories(1, &["amelia/my-flying"]),
    ]);
    let sign_in = fake.sign_in(keep.clone(), &clock);
    let api = api(&fake);

    let first = sign_in.token().unwrap();
    let refused = api.installations(&first);
    assert!(
        matches!(refused, Err(Error::TokenRefused(_))),
        "{refused:?}"
    );
    sign_in.refused(&first).unwrap();
    let second = sign_in.token().unwrap();
    let found = api.installations(&second).unwrap();
    assert_eq!(found, [installed("amelia", &["amelia/my-flying"])]);
    let url = &found[0].repositories[0].url;
    sign_in.reaches(&second, url).unwrap();
    assert_eq!(sign_in.token_for(url), Ok(second));
    let bearers = |head: &String| head.contains("bearer hush-access-2");
    assert_eq!(
        fake.heads().iter().map(bearers).collect::<Vec<_>>(),
        [false, false, false, true, true]
    );
}

#[test]
fn a_refusal_is_told_from_a_limit_and_from_a_failure() {
    let asks = |answer| api(&Fake::start([answer])).account(&token()).unwrap_err();
    assert!(matches!(asks(status(401, "")), Error::TokenRefused(_)));
    let failures = [
        status(503, "<html>Unicorn!</html>"),
        status(200, "<html>Sign in to this network</html>"),
        hangs_up(),
    ];
    for again_later in limits().into_iter().chain(failures) {
        let error = asks(again_later);
        assert!(matches!(error, Error::Unreachable(_)), "{error:?}");
    }
    for other in [
        forbidden("X-RateLimit-Remaining: 4999"),
        status(404, "{\"message\": \"Not Found\"}"),
        status(410, "{\"message\": \"That version is gone\"}"),
        says(json!({ "login": "amelia" })),
    ] {
        let error = asks(other);
        assert!(matches!(error, Error::Other(_)), "{error:?}");
    }
}

/// A list with one thing in it that can't be read is not a list without it.
#[test]
fn an_answer_that_is_not_githubs_is_an_error() {
    let with = |url: &str| {
        let repository = json!({ "id": 1, "full_name": "amelia/hush-", "clone_url": url });
        says(json!({ "total_count": 1, "repositories": [repository] }))
    };
    let saying = |private: Value, visibility: Value| {
        says(json!({ "total_count": 1, "repositories": [{
            "id": 1,
            "full_name": "hush-",
            "clone_url": "https://github.com/hush-.git",
            "private": private,
            "visibility": visibility,
        }] }))
    };
    for answer in [
        says(json!({ "repositories": [] })),
        says(json!({ "total_count": 0 })),
        says(json!({ "total_count": 1, "repositories": [{ "id": 1, "full_name": "hush-" }] })),
        with("http://example.test/hush-.git"),
        with("https://user:hush-password@example.test/a.git"),
        with("hush-not an address"),
        saying(json!("hush-true"), json!("private")),
        saying(json!(true), json!(["hush-private"])),
    ] {
        let fake = Fake::start([installations(1, &[on(7, "amelia")]), answer]);
        let error = api(&fake).installations(&token()).unwrap_err();
        assert!(matches!(error, Error::Other(_)), "{error:?}");
        shows_no_secret("an answer", &SignInError::OutOfReach(error));
    }
}

/// Neither to another server nor within this one.
#[test]
fn no_redirect_is_followed_and_the_token_goes_nowhere_else() {
    let (port, heard) = thief();
    let fake = Fake::start([]);
    for to in [
        format!("http://localhost:{port}/user"),
        "/user/1".to_string(),
    ] {
        fake.answers(raw(&format!(
            "HTTP/1.1 301 Moved\r\nLocation: {to}\r\nContent-Length: 0\r\n\r\n"
        )));
        let answer = api(&fake).account(&token());
        assert!(matches!(answer, Err(Error::Other(_))), "{answer:?}");
    }
    assert_eq!(fake.sent().len(), 2);
    assert!(heard.lock().unwrap().is_empty());
}

#[test]
fn no_failure_shows_the_token() {
    let count = failures_that_repeat_a_secret().len();
    for n in 0..count {
        let failure = || failures_that_repeat_a_secret().remove(n);
        let fake = Fake::start([
            failure(),
            failure(),
            installations(1, &[on(7, "amelia")]),
            failure(),
        ]);
        let api = api(&fake);
        // None is a refusal in GitHub's shape, so the third fails too.
        for error in [
            api.account(&token()).unwrap_err(),
            api.installations(&token()).unwrap_err(),
            api.installations(&token()).unwrap_err(),
        ] {
            shows_no_secret(&format!("answer {n}"), &SignInError::OutOfReach(error));
        }
        assert_eq!(fake.sent().len(), 4);
    }
    // One that can't be sent at all, and nothing listening there.
    let unsendable = Token::new("hush-access\n1");
    let error = api(&Fake::start([])).account(&unsendable).unwrap_err();
    shows_no_secret("unsendable", &SignInError::OutOfReach(error));
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let gone = format!("http://{}/hush-path", listener.local_addr().unwrap());
    drop(listener);
    let error = Api::at(&gone).unwrap().account(&token()).unwrap_err();
    assert!(matches!(error, Error::Unreachable(_)), "{error:?}");
    shows_no_secret("nothing there", &SignInError::OutOfReach(error));
    no_secret_was_logged();
}

#[test]
fn githubs_addresses_are_its_own_and_another_may_be_given() {
    let shown = format!("{:?} {:?}", server("a-client"), Api::default());
    for part in [
        "a-client",
        "github.com",
        "/login/device/code",
        "api.github.com",
    ] {
        assert!(shown.contains(part), "{part} is not in {shown}");
    }
    assert!(shown.contains("/login/oauth/access_token"), "{shown}");

    let fake = Fake::start([installations(0, &[])]);
    let below = format!("http://127.0.0.1:{}/api/v3/", fake.port);
    Api::at(&below).unwrap().installations(&token()).unwrap();
    assert_eq!(
        paths(&fake),
        ["/api/v3/user/installations?per_page=100&page=1"]
    );
    for url in ["http://api.example.test", "https://a:hush-b@example.test"] {
        let error = Api::at(url).unwrap_err();
        shows_no_secret(url, &SignInError::OutOfReach(error));
    }
}
