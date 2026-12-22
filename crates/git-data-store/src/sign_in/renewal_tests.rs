// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A token good now: renewed in time, once, and kept before it is handed out,
//! whatever else happens to the sign-in while the server is asked.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc::channel;
use std::thread;

use serde_json::json;

use super::testing::*;
use super::*;
use crate::testing::thief;

/// A sign-in to renew: its token ended an hour ago.
fn stale(clock: &TestClock) -> KeptInMemory {
    keeps(kept(clock, -HOUR))
}

fn answered(token: &str) -> Result<Token> {
    Ok(Token::new(token))
}

fn ended<T>(why: Ended) -> Result<T> {
    Err(SignInError::Ended(why))
}

fn refresh_token(keep: &impl Keep) -> Option<String> {
    let token = keep.load().unwrap()?.refresh_token?;
    Some(token.secret().to_string())
}

/// Sign in with the server's next two answers.
fn signs_in(sign_in: &SignIn, clock: &TestClock) {
    let code = sign_in.begin().unwrap();
    clock.moves(5_000);
    assert_eq!(sign_in.step(&code), Ok(Step::SignedIn));
}

#[test]
fn a_token_is_renewed_before_it_ends_once_however_many_ask_and_the_next_kept() {
    let clock = clock();
    let keep = keeps(kept(&clock, 8 * HOUR));
    let fake = Fake::start([]);
    let sign_in = Arc::new(fake.sign_in(keep.clone(), &clock));
    assert_eq!(sign_in.token(), answered("hush-access-1"));
    // Five minutes before it ends, and not sooner.
    clock.moves(8 * HOUR - 5 * 60_000 - 1);
    assert_eq!(sign_in.token(), answered("hush-access-1"));
    assert!(fake.sent().is_empty());
    clock.moves(1);

    // The server answers the first only once a second has asked.
    let (asked, first_has_asked) = channel();
    let (second_asks, second_has_asked) = channel::<()>();
    fake.answers(grant(2).after(move || {
        asked.send(()).unwrap();
        second_has_asked.recv().unwrap();
    }));
    let ask = || {
        let sign_in = sign_in.clone();
        move || sign_in.token()
    };
    let first = thread::spawn(ask());
    first_has_asked.recv().unwrap();
    let again = ask();
    let second = thread::spawn(move || {
        second_asks.send(()).unwrap();
        again()
    });
    assert_eq!(first.join().unwrap(), answered("hush-access-2"));
    assert_eq!(second.join().unwrap(), answered("hush-access-2"));

    let renewal = form(&[
        ("client_id", "client"),
        ("grant_type", "refresh_token"),
        ("refresh_token", "hush-refresh-1"),
    ]);
    assert_eq!(fake.sent(), [("/token".to_string(), renewal)]);
    let kept = keep.load().unwrap().unwrap();
    assert_eq!(kept.refresh_token, Some(Token::new("hush-refresh-2")));
    assert_eq!(kept.expires_at, Some(clock.now() + 8 * HOUR));
    let six_months = 15_724_800 * 1000;
    assert_eq!(kept.refresh_expires_at, Some(clock.now() + six_months));
}

#[test]
fn a_renewal_out_of_reach_or_turned_down_ends_nothing() {
    let clock = clock();
    let keep = stale(&clock);
    let gateway = status(502, "{\"error\": \"Bad Gateway\"}");
    let fake = Fake::start([hangs_up(), gateway, status(403, ""), grant(2)]);
    let sign_in = fake.sign_in(keep.clone(), &clock);
    for _ in 0..2 {
        let error = sign_in.token().unwrap_err();
        assert!(
            matches!(error, SignInError::OutOfReach(Error::Unreachable(_))),
            "{error:?}"
        );
    }
    assert!(matches!(sign_in.token(), Err(SignInError::Other(_))));
    assert_eq!(refresh_token(&keep).as_deref(), Some("hush-refresh-1"));
    assert_eq!(sign_in.token(), answered("hush-access-2"));
}

#[test]
fn a_renewal_the_server_refuses_ends_the_sign_in() {
    let clock = clock();
    let keep = stale(&clock);
    // What GitHub answers to a refresh token used already.
    let fake = Fake::start([error("incorrect_client_credentials")]);
    let sign_in = fake.sign_in(keep.clone(), &clock);
    let refused = Ended::Refused("incorrect_client_credentials");
    assert_eq!(sign_in.token(), ended(refused));
    assert_eq!(keep.load(), Ok(None));
    assert_eq!(sign_in.token(), ended(Ended::NotSignedIn));
    assert_eq!(fake.sent().len(), 1);
}

/// As another process may, whatever the server then says to this one.
#[test]
fn a_refresh_token_used_first_elsewhere_is_not_the_end_of_the_sign_in() {
    for answer in [error("bad_refresh_token"), hangs_up(), grant(3)] {
        let clock = clock();
        let keep = stale(&clock);
        let mut elsewhere = kept(&clock, 8 * HOUR);
        elsewhere.access_token = Token::new("hush-access-2");
        elsewhere.refresh_token = Some(Token::new("hush-refresh-2"));
        let (renewed, there) = (elsewhere.clone(), keep.clone());
        let fake = Fake::start([answer.after(move || there.save(&renewed).unwrap())]);
        let sign_in = fake.sign_in(keep.clone(), &clock);
        assert_eq!(sign_in.token(), answered("hush-access-2"));
        assert_eq!(keep.load(), Ok(Some(elsewhere)));
        assert_eq!(fake.sent().len(), 1);
    }
}

/// What is kept by then is itself about to end: it is renewed in its turn.
#[test]
fn a_stale_sign_in_kept_meanwhile_is_renewed_with_its_own_refresh_token() {
    let clock = clock();
    let keep = stale(&clock);
    let mut other = kept(&clock, -HOUR);
    other.refresh_token = Some(Token::new("hush-refresh-other"));
    let there = keep.clone();
    let fake = Fake::start([
        grant(2).after(move || there.save(&other).unwrap()),
        grant(3),
    ]);
    let sign_in = fake.sign_in(keep.clone(), &clock);
    assert_eq!(sign_in.token(), answered("hush-access-3"));
    assert_eq!(fake.sent()[1].1["refresh_token"], "hush-refresh-other");
}

#[test]
fn a_sign_in_that_cannot_be_renewed_is_ended_without_asking_the_server() {
    let clock = clock();
    let mut unused = kept(&clock, -HOUR);
    unused.refresh_expires_at = Some(clock.now());
    let mut never_renewed = kept(&clock, -HOUR);
    never_renewed.refresh_token = None;
    for (kept, why) in [(unused, Ended::Unused), (never_renewed, Ended::Expired)] {
        let keep = keeps(kept);
        let fake = Fake::start([]);
        let sign_in = fake.sign_in(keep.clone(), &clock);
        assert_eq!(sign_in.token(), ended(why));
        assert_eq!(keep.load(), Ok(None));
        assert!(fake.sent().is_empty());
    }
}

#[test]
fn with_no_sign_in_there_is_no_token_and_one_with_no_end_is_not_renewed() {
    let clock = clock();
    let keep = KeptInMemory::default();
    let fake = Fake::start([]);
    let sign_in = fake.sign_in(keep.clone(), &clock);
    assert_eq!(sign_in.token(), ended(Ended::NotSignedIn));

    let mut lasting = kept(&clock, 0);
    (lasting.expires_at, lasting.refresh_token) = (None, None);
    keep.save(&lasting).unwrap();
    assert_eq!(sign_in.token(), answered("hush-access-1"));
    sign_in.sign_out().unwrap();
    assert_eq!(sign_in.token(), ended(Ended::NotSignedIn));
    assert!(fake.sent().is_empty());
}

#[test]
fn a_token_is_given_for_the_repository_the_sign_in_found_and_for_no_other() {
    let clock = clock();
    let fake = Fake::start([code(), grant(1), grant(2), code(), grant(3)]);
    let sign_in = fake.sign_in(KeptInMemory::default(), &clock);
    let not_for_it = Err(SignInError::NotForRepository);
    assert_eq!(sign_in.token_for(REPOSITORY), not_for_it);

    // Signed in, with no repository found yet: a token to ask with, and none
    // for a repository.
    signs_in(&sign_in, &clock);
    let first = sign_in.token().unwrap();
    assert_eq!(sign_in.token_for(REPOSITORY), not_for_it);
    sign_in.reaches(&first, REPOSITORY).unwrap();
    sign_in.signed_in_as(&first, "amelia").unwrap();
    assert_eq!(sign_in.token_for(REPOSITORY), answered("hush-access-1"));
    let elsewhere = "https://elsewhere.test/amelia/logbook.git";
    assert_eq!(sign_in.token_for(elsewhere), not_for_it);

    // A renewal keeps what the sign-in is for, and whose it is.
    clock.moves(8 * HOUR);
    assert_eq!(sign_in.token_for(REPOSITORY), answered("hush-access-2"));
    let amelias = SignedIn {
        repository: Some(REPOSITORY.to_string()),
        account: Some("amelia".to_string()),
    };
    assert_eq!(sign_in.signed_in(), Ok(Some(amelias)));

    // Another account signs in, and finds nothing: its token is not given for
    // the first one's repository, not even by what the first found late.
    sign_in.sign_out().unwrap();
    let late = sign_in.reaches(&first, REPOSITORY);
    assert_eq!(late, ended(Ended::NotSignedIn));
    signs_in(&sign_in, &clock);
    assert_eq!(sign_in.token(), answered("hush-access-3"));
    assert_eq!(sign_in.token_for(REPOSITORY), not_for_it);
    let late = sign_in.reaches(&first, REPOSITORY);
    assert_eq!(late, Err(SignInError::Changed));
    assert_eq!(sign_in.token_for(REPOSITORY), not_for_it);

    // And its token, once ended, is not renewed for it.
    clock.moves(9 * HOUR);
    let asked = fake.sent().len();
    assert_eq!(sign_in.token_for(REPOSITORY), not_for_it);
    assert_eq!(fake.sent().len(), asked);
}

/// Another account signs in while a token for the first one's repository is
/// renewed: it is not given that account's.
#[test]
fn a_sign_in_made_while_renewing_is_the_one_used_and_not_for_the_firsts_repository() {
    let clock = clock();
    let mut first = kept(&clock, -HOUR);
    first.repository = Some(REPOSITORY.to_string());
    for for_repository in [true, false] {
        let keep = keeps(first.clone());
        let fake = Fake::start([code()]);
        let sign_in = Arc::new(fake.sign_in(keep.clone(), &clock));
        let code = sign_in.begin().unwrap();
        clock.moves(5_000);
        let another = sign_in.clone();
        fake.answers(grant(2).after(move || {
            assert_eq!(another.step(&code), Ok(Step::SignedIn));
        }));
        fake.answers(grant(3));
        let answer = match for_repository {
            true => sign_in.token_for(REPOSITORY),
            false => sign_in.token(),
        };
        let expected = match for_repository {
            true => Err(SignInError::NotForRepository),
            false => answered("hush-access-3"),
        };
        assert_eq!(answer, expected);
        assert_eq!(refresh_token(&keep).as_deref(), Some("hush-refresh-3"));
    }
}

#[test]
fn signing_out_while_a_renewal_is_under_way_keeps_none_of_what_it_brings_back() {
    for answer in [grant(2), error("bad_refresh_token"), hangs_up()] {
        let clock = clock();
        let keep = stale(&clock);
        let fake = Fake::start([]);
        let sign_in = Arc::new(fake.sign_in(keep.clone(), &clock));
        let signing_out = sign_in.clone();
        // It answers before the server does: it does not wait for the renewal.
        fake.answers(answer.after(move || signing_out.sign_out().unwrap()));
        assert_eq!(sign_in.token(), ended(Ended::NotSignedIn));
        assert_eq!(keep.load(), Ok(None));
        assert_eq!(sign_in.signed_in(), Ok(None));
        assert_eq!(fake.sent().len(), 1);
    }
}

#[test]
fn a_renewal_does_not_undo_the_repository_or_the_account_found_meanwhile() {
    let clock = clock();
    let keep = stale(&clock);
    let fake = Fake::start([]);
    let sign_in = Arc::new(fake.sign_in(keep, &clock));
    let finding = sign_in.clone();
    fake.answers(grant(2).after(move || {
        let token = Token::new("hush-access-1");
        finding.reaches(&token, REPOSITORY).unwrap();
        finding.signed_in_as(&token, "amelia").unwrap();
    }));
    assert_eq!(sign_in.token(), answered("hush-access-2"));
    let signed_in = sign_in.signed_in().unwrap().unwrap();
    assert_eq!(signed_in.repository.as_deref(), Some(REPOSITORY));
    assert_eq!(signed_in.account.as_deref(), Some("amelia"));
}

/// The old refresh token is spent, and the new one would be lost: neither the
/// new token nor the old one is handed out, whether or not the keep can be
/// cleared of the old.
#[test]
fn a_renewed_token_that_could_not_be_kept_is_handed_to_nobody() {
    for clears in [true, false] {
        let clock = clock();
        // Its token still has a minute, which is not to be used either.
        let keep = Failing {
            inner: keeps(kept(&clock, 60_000)),
            ..Failing::default()
        };
        set(&keep.saves, true);
        set(&keep.clears, !clears);
        let fake = Fake::start([grant(2)]);
        let sign_in = fake.sign_in(keep.clone(), &clock);
        assert_eq!(sign_in.token(), Err(SignInError::NotKept));
        assert_eq!(sign_in.token(), ended(Ended::NotSignedIn));
        assert_eq!(keep.inner.load().unwrap().is_none(), clears);
        assert_eq!(fake.sent().len(), 1);
    }
}

/// What is kept decides, and it can't be read: nothing is kept over it.
#[test]
fn a_keep_that_fails_to_load_once_the_server_has_answered_hands_out_nothing() {
    let clock = clock();
    let keep = Failing {
        inner: stale(&clock),
        ..Failing::default()
    };
    let loads = keep.loads.clone();
    let fake = Fake::start([
        grant(2).after(move || set(&loads, true)),
        error("bad_refresh_token"),
    ]);
    let sign_in = fake.sign_in(keep.clone(), &clock);
    assert_eq!(sign_in.token(), Err(SignInError::NotKept));
    assert_eq!(
        refresh_token(&keep.inner).as_deref(),
        Some("hush-refresh-1")
    );
    set(&keep.loads, false);
    let refused = Ended::Refused("bad_refresh_token");
    assert_eq!(sign_in.token(), ended(refused));
}

/// RFC 6749, section 6: a server may give no new refresh token, and the old
/// one is then still good.
#[test]
fn a_renewal_with_no_new_refresh_token_keeps_the_old_one() {
    let clock = clock();
    let keep = stale(&clock);
    let before = keep.load().unwrap().unwrap();
    let alone = json!({ "access_token": "hush-access-2", "expires_in": 60 });
    let fake = Fake::start([says(alone)]);
    let sign_in = fake.sign_in(keep.clone(), &clock);
    assert_eq!(sign_in.token(), answered("hush-access-2"));
    let kept = keep.load().unwrap().unwrap();
    assert_eq!(kept.refresh_token, before.refresh_token);
    assert_eq!(kept.refresh_expires_at, before.refresh_expires_at);
}

/// A keep the application is killed in, before or after it has kept.
struct Killed(KeptInMemory, bool);

impl Keep for Killed {
    fn load(&self) -> std::result::Result<Option<Kept>, NotKept> {
        self.0.load()
    }
    fn save(&self, kept: &Kept) -> std::result::Result<(), NotKept> {
        if self.1 {
            self.0.save(kept)?;
        }
        panic!("killed")
    }
    fn clear(&self) -> std::result::Result<(), NotKept> {
        self.0.clear()
    }
}

/// Killed once the server has renewed, before the new tokens are kept: the
/// refresh token kept is spent, and the person signs in again. After, nothing
/// is lost.
#[test]
fn an_app_killed_while_renewing_is_signed_out_only_if_it_had_not_kept() {
    for had_kept in [false, true] {
        let clock = clock();
        let keep = stale(&clock);
        let fake = Fake::start([grant(2)]);
        let sign_in = fake.sign_in(Killed(keep.clone(), had_kept), &clock);
        let killed = catch_unwind(AssertUnwindSafe(|| sign_in.token()));
        assert!(killed.is_err());

        // The application starts again.
        let sign_in = fake.sign_in(keep.clone(), &clock);
        if had_kept {
            assert_eq!(sign_in.token(), answered("hush-access-2"));
            assert_eq!(fake.sent().len(), 1);
        } else {
            fake.answers(error("bad_refresh_token"));
            let refused = Ended::Refused("bad_refresh_token");
            assert_eq!(sign_in.token(), ended(refused));
            assert_eq!(keep.load(), Ok(None));
        }
    }
}

#[test]
fn a_renewal_follows_no_redirect() {
    let (port, heard) = thief();
    for code in [301, 302, 303, 307, 308] {
        let clock = clock();
        let keep = stale(&clock);
        let fake = Fake::start([]);
        for to in [port, fake.port] {
            fake.answers(raw(&format!(
                "HTTP/1.1 {code} Moved\r\nLocation: http://localhost:{to}/token\r\n\
                 Content-Length: 0\r\nConnection: close\r\n\r\n"
            )));
        }
        let sign_in = fake.sign_in(keep.clone(), &clock);
        for asked in [1, 2] {
            assert!(matches!(sign_in.token(), Err(SignInError::Other(_))));
            assert_eq!(fake.sent().len(), asked);
        }
        assert_eq!(refresh_token(&keep).as_deref(), Some("hush-refresh-1"));
    }
    assert!(heard.lock().unwrap().is_empty());
}

#[test]
fn no_failed_renewal_shows_a_token() {
    let clock = clock();
    for (n, failure) in failures_that_repeat_a_secret().into_iter().enumerate() {
        let sign_in = Fake::start([failure]).sign_in(stale(&clock), &clock);
        shows_no_secret(&format!("answer {n}"), &sign_in.token().unwrap_err());
    }
    let ends = [Ended::NotSignedIn, Ended::Expired, Ended::Unused];
    for error in ends.map(SignInError::Ended) {
        assert!(!error.to_string().is_empty());
    }
    no_secret_was_logged();
}
