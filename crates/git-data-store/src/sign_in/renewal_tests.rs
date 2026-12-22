// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A token good now: renewed in time, once, and kept before it is handed out,
//! whatever else happens to the sign-in while the server is asked.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Sender};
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
fn a_renewal_refused_for_the_refresh_token_itself_ends_the_sign_in() {
    for code in ["bad_refresh_token", "invalid_grant"] {
        let clock = clock();
        let keep = stale(&clock);
        let fake = Fake::start([error(code)]);
        let sign_in = fake.sign_in(keep.clone(), &clock);
        assert_eq!(sign_in.token(), ended(Ended::Refused(code)));
        assert_eq!(keep.load(), Ok(None));
        assert_eq!(sign_in.token(), ended(Ended::NotSignedIn));
        assert_eq!(fake.sent().len(), 1);
    }
}

#[test]
fn a_renewal_refused_for_anything_else_ends_nothing() {
    for refusal in [
        error("slow_down"),
        error("invalid_client"),
        // A release with a mistyped client id, which the next one corrects.
        error("incorrect_client_credentials"),
        error("invalid_request"),
        error("expired_token"),
        error("access_denied"),
        // A proxy's.
        error("blocked"),
        status(403, "{\"error\": \"blocked\"}"),
    ] {
        let clock = clock();
        let keep = stale(&clock);
        let fake = Fake::start([refusal, grant(2)]);
        let sign_in = fake.sign_in(keep.clone(), &clock);
        let refused = sign_in.token();
        assert!(
            matches!(refused, Err(SignInError::Refused(_))),
            "{refused:?}"
        );
        assert_eq!(refresh_token(&keep).as_deref(), Some("hush-refresh-1"));
        assert_eq!(sign_in.token(), answered("hush-access-2"));
    }
}

/// A refusal that lasts leaves the person a way on.
#[test]
fn signing_in_again_replaces_a_sign_in_the_server_will_not_renew() {
    let clock = clock();
    let keep = stale(&clock);
    let refusal = || error("incorrect_client_credentials");
    let fake = Fake::start([refusal(), refusal(), code(), grant(2)]);
    let sign_in = fake.sign_in(keep.clone(), &clock);
    for _ in 0..2 {
        let refused = Err(SignInError::Refused("incorrect_client_credentials"));
        assert_eq!(sign_in.token(), refused);
    }
    signs_in(&sign_in, &clock);
    assert_eq!(sign_in.token(), answered("hush-access-2"));
    assert_eq!(refresh_token(&keep).as_deref(), Some("hush-refresh-2"));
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

/// The clock here may be wrong: whether the refresh token has ended is the
/// server's to say.
#[test]
fn a_refresh_token_past_its_end_is_asked_about() {
    for still_good in [true, false] {
        let clock = clock();
        let mut unused = kept(&clock, -HOUR);
        unused.refresh_expires_at = Some(clock.now());
        let keep = keeps(unused);
        let answer = match still_good {
            true => grant(2),
            false => error("bad_refresh_token"),
        };
        let fake = Fake::start([answer]);
        let sign_in = fake.sign_in(keep.clone(), &clock);
        let expected = match still_good {
            true => answered("hush-access-2"),
            false => ended(Ended::Unused),
        };
        assert_eq!(sign_in.token(), expected);
        assert_eq!(keep.load().unwrap().is_some(), still_good);
        assert_eq!(fake.sent().len(), 1);
    }
}

#[test]
fn a_token_with_nothing_to_renew_it_is_given_until_it_ends() {
    let clock = clock();
    let mut never_renewed = kept(&clock, 60_000);
    never_renewed.refresh_token = None;
    let fake = Fake::start([]);
    let sign_in = fake.sign_in(keeps(never_renewed), &clock);
    clock.moves(59_999);
    assert_eq!(sign_in.token(), answered("hush-access-1"));
    clock.moves(1);
    assert_eq!(sign_in.token(), ended(Ended::Expired));
    // The clock was wrong, and is put right.
    clock.is_changed_by(-60_000);
    assert_eq!(sign_in.token(), answered("hush-access-1"));
    assert!(fake.sent().is_empty());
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

/// Neither the new token nor the old one is handed out until the new is kept,
/// and nobody is signed out by it. But a sign-out meanwhile is one, though the
/// keep would not forget the old sign-in, and takes what it is asked to later.
#[test]
fn a_renewed_token_not_yet_kept_is_handed_to_nobody_and_a_sign_out_drops_it() {
    for clears in [true, false] {
        let clock = clock();
        // Its token still has a minute, which is not to be used either.
        let keep = Failing {
            inner: keeps(kept(&clock, 60_000)),
            ..Failing::default()
        };
        set(&keep.saves, true);
        let fake = Fake::start([grant(2), code(), grant(3)]);
        let sign_in = fake.sign_in(keep.clone(), &clock);
        for _ in 0..2 {
            assert_eq!(sign_in.token(), Err(SignInError::NotNow));
        }
        assert_eq!(
            refresh_token(&keep.inner).as_deref(),
            Some("hush-refresh-1")
        );
        assert_eq!(fake.sent().len(), 1);

        set(&keep.clears, !clears);
        assert_eq!(sign_in.sign_out().is_ok(), clears);
        set(&keep.saves, false);
        assert_eq!(sign_in.token(), ended(Ended::NotSignedIn));
        assert_eq!(sign_in.signed_in(), Ok(None));
        assert_eq!(keep.inner.load().unwrap().is_none(), clears);
        signs_in(&sign_in, &clock);
        assert_eq!(sign_in.token(), answered("hush-access-3"));
        assert_eq!(fake.sent().len(), 3);
    }
}

/// The old refresh token is spent, so the new tokens are held until what is
/// kept can be read, which decides, and they can be kept.
#[test]
fn a_keep_that_fails_once_the_server_has_answered_loses_nothing() {
    let clock = clock();
    let keep = Failing::default();
    for fails in [&keep.loads, &keep.saves] {
        let held = || {
            keep.save(&kept(&clock, -HOUR)).unwrap();
            let failing = fails.clone();
            let fake = Fake::start([grant(2).after(move || set(&failing, true))]);
            let sign_in = fake.sign_in(keep.clone(), &clock);
            for _ in 0..2 {
                assert_eq!(sign_in.token(), Err(SignInError::NotNow));
            }
            set(fails, false);
            assert_eq!(
                refresh_token(&keep.inner).as_deref(),
                Some("hush-refresh-1")
            );
            (fake, sign_in)
        };
        // Signed out, renewed elsewhere, or another signed in, before they
        // could be kept: they are dropped.
        let (fake, sign_in) = held();
        sign_in.sign_out().unwrap();
        assert_eq!(sign_in.token(), ended(Ended::NotSignedIn));
        assert_eq!(fake.sent().len(), 1);
        let (fake, sign_in) = held();
        let mut elsewhere = kept(&clock, HOUR);
        elsewhere.access_token = Token::new("hush-access-3");
        elsewhere.refresh_token = Some(Token::new("hush-refresh-3"));
        keep.save(&elsewhere).unwrap();
        assert_eq!(sign_in.token(), answered("hush-access-3"));
        assert_eq!(fake.sent().len(), 1);
        let (fake, sign_in) = held();
        fake.answers(code());
        fake.answers(grant(4));
        signs_in(&sign_in, &clock);
        assert_eq!(sign_in.token(), answered("hush-access-4"));

        let (fake, sign_in) = held();
        assert_eq!(sign_in.token(), answered("hush-access-2"));
        assert_eq!(
            refresh_token(&keep.inner).as_deref(),
            Some("hush-refresh-2")
        );
        assert_eq!(fake.sent().len(), 1);

        // Held for longer than the new token lasts: renewed in its turn.
        let (fake, sign_in) = held();
        clock.moves(9 * HOUR);
        fake.answers(grant(3));
        assert_eq!(sign_in.token(), answered("hush-access-3"));
        assert_eq!(fake.sent()[1].1["refresh_token"], "hush-refresh-2");
    }
}

/// Whatever the host asks first once the keep works again: none goes by the
/// tokens that are spent, or keeps them again.
#[test]
fn every_use_of_the_keep_first_keeps_what_a_renewal_brought() {
    let uses: [fn(&SignIn) -> Result<()>; 5] = [
        |sign_in| sign_in.signed_in().map(|who| assert!(who.is_some())),
        |sign_in| sign_in.refused(&Token::new("hush-access-1")),
        |sign_in| sign_in.reaches(&Token::new("hush-access-1"), REPOSITORY),
        |sign_in| sign_in.signed_in_as(&Token::new("hush-access-1"), "amelia"),
        |sign_in| match sign_in.token_for("https://elsewhere.test/a.git") {
            Err(SignInError::NotForRepository) => Ok(()),
            other => other.map(|_| ()),
        },
    ];
    for (n, uses) in uses.into_iter().enumerate() {
        let clock = clock();
        let keep = Failing {
            inner: stale(&clock),
            ..Failing::default()
        };
        set(&keep.saves, true);
        let fake = Fake::start([grant(2)]);
        let sign_in = fake.sign_in(keep.clone(), &clock);
        assert_eq!(sign_in.token(), Err(SignInError::NotNow));
        assert_eq!(uses(&sign_in), Err(SignInError::NotNow), "use {n}");
        set(&keep.saves, false);
        assert_eq!(uses(&sign_in), Ok(()), "use {n}");
        let now_kept = refresh_token(&keep.inner);
        assert_eq!(now_kept.as_deref(), Some("hush-refresh-2"), "use {n}");
        assert_eq!(sign_in.token(), answered("hush-access-2"));
        assert_eq!(fake.sent().len(), 1);
    }
}

/// As one that failed.
#[test]
fn a_keep_that_panics_over_a_renewal_loses_nothing() {
    let clock = clock();
    let panics = Arc::new(AtomicBool::new(true));
    let panicking = panics.clone();
    let keep = OnSave(stale(&clock), move || {
        assert!(!panicking.load(Ordering::SeqCst), "the keep's own");
    });
    let fake = Fake::start([grant(2)]);
    let sign_in = fake.sign_in(keep, &clock);
    let asked = catch_unwind(AssertUnwindSafe(|| sign_in.token()));
    assert!(asked.is_err());
    set(&panics, false);
    assert_eq!(sign_in.token(), answered("hush-access-2"));
    assert_eq!(fake.sent().len(), 1);
}

/// A keep that puts what it is asked to keep in place and, while told to,
/// only then fails (it could not sync the directory, say) or panics.
#[derive(Clone)]
struct InPlace {
    inner: KeptInMemory,
    fails: Arc<AtomicBool>,
    panics: bool,
}

impl Keep for InPlace {
    fn load(&self) -> std::result::Result<Option<Kept>, NotKept> {
        self.inner.load()
    }
    fn save(&self, kept: &Kept) -> std::result::Result<(), NotKept> {
        self.inner.save(kept)?;
        match self.fails.load(Ordering::SeqCst) {
            true if self.panics => panic!("the keep's own"),
            true => Err(NotKept),
            false => Ok(()),
        }
    }
    fn clear(&self) -> std::result::Result<(), NotKept> {
        self.inner.clear()
    }
}

/// What is kept may not outlast a kill, as the keep said it had not kept it:
/// it is kept again before the token is handed out, and is no other sign-in's.
#[test]
fn renewed_tokens_in_place_that_the_keep_said_it_had_not_kept_are_kept_again() {
    let alone = || says(json!({ "access_token": "hush-access-2", "expires_in": 28800 }));
    let cases = [(false, true), (false, false), (true, true), (true, false)];
    for (panics, renews_both) in cases {
        let held = || {
            let clock = clock();
            let keep = InPlace {
                inner: stale(&clock),
                fails: Arc::new(AtomicBool::new(true)),
                panics,
            };
            let fake = Fake::start([if renews_both { grant(2) } else { alone() }]);
            let sign_in = fake.sign_in(keep.clone(), &clock);
            for _ in 0..3 {
                let asked = catch_unwind(AssertUnwindSafe(|| sign_in.token()));
                let given = asked.unwrap_or(Err(SignInError::NotNow));
                assert_eq!(given, Err(SignInError::NotNow), "panics: {panics}");
                let in_place = keep.load().unwrap().unwrap();
                assert_eq!(in_place.access_token, Token::new("hush-access-2"));
            }
            set(&keep.fails, false);
            (fake, sign_in, keep, clock)
        };

        // With what was noted meanwhile, as another process may.
        let (fake, sign_in, keep, _) = held();
        let mut noted = keep.load().unwrap().unwrap();
        noted.account = Some("amelia".to_string());
        keep.save(&noted).unwrap();
        assert_eq!(sign_in.token(), answered("hush-access-2"));
        assert_eq!(keep.load(), Ok(Some(noted)));
        // Found with the token before the renewal.
        let first = Token::new("hush-access-1");
        assert_eq!(sign_in.reaches(&first, REPOSITORY), Ok(()));
        assert_eq!(sign_in.token_for(REPOSITORY), answered("hush-access-2"));
        assert_eq!(fake.sent().len(), 1);

        // Signed out, or renewed again, in another process: they are dropped.
        let (_fake, sign_in, keep, _) = held();
        keep.clear().unwrap();
        assert_eq!(sign_in.token(), ended(Ended::NotSignedIn));
        assert_eq!(keep.load(), Ok(None));
        let (_fake, sign_in, keep, clock) = held();
        let mut elsewhere = kept(&clock, HOUR);
        elsewhere.access_token = Token::new("hush-access-3");
        elsewhere.refresh_token = Some(Token::new("hush-refresh-3"));
        keep.save(&elsewhere).unwrap();
        assert_eq!(sign_in.token(), answered("hush-access-3"));
        assert_eq!(keep.load(), Ok(Some(elsewhere)));
    }
}

/// No token changed, so nothing is lost by what is kept staying.
#[test]
fn a_repository_or_account_that_could_not_be_noted_signs_nobody_out() {
    let clock = clock();
    let before = kept(&clock, HOUR);
    let keep = Failing {
        inner: keeps(before.clone()),
        ..Failing::default()
    };
    let sign_in = Fake::start([]).sign_in(keep.clone(), &clock);
    let token = sign_in.token().unwrap();
    set(&keep.saves, true);
    let not_noted = Err(SignInError::NotNow);
    assert_eq!(sign_in.reaches(&token, REPOSITORY), not_noted);
    assert_eq!(sign_in.signed_in_as(&token, "amelia"), not_noted);
    assert_eq!(keep.inner.load(), Ok(Some(before)));
    assert_eq!(sign_in.token(), Ok(token.clone()));
    set(&keep.saves, false);
    sign_in.reaches(&token, REPOSITORY).unwrap();
    assert_eq!(sign_in.token_for(REPOSITORY), Ok(token));
}

/// What a host does with a token the server refuses: say so, and ask again.
#[test]
fn a_token_refused_is_renewed_at_the_next_ask_whatever_its_end() {
    let clock = clock();
    let mut good_for_hours = kept(&clock, 8 * HOUR);
    good_for_hours.repository = Some(REPOSITORY.to_string());
    let fake = Fake::start([hangs_up(), grant(2)]);
    let sign_in = fake.sign_in(keeps(good_for_hours), &clock);
    let first = sign_in.token_for(REPOSITORY).unwrap();
    assert_eq!(first, Token::new("hush-access-1"));

    sign_in.refused(&first).unwrap();
    // It is still refused once the server is reached again.
    let unreached = sign_in.token_for(REPOSITORY);
    assert!(
        matches!(unreached, Err(SignInError::OutOfReach(_))),
        "{unreached:?}"
    );
    let second = sign_in.token_for(REPOSITORY).unwrap();
    assert_eq!(second, Token::new("hush-access-2"));
    // Refused late to another caller, whose way on is the same: it was
    // renewed since, and is not again.
    sign_in.refused(&first).unwrap();
    assert_eq!(sign_in.token(), Ok(second.clone()));
    assert_eq!(fake.sent().len(), 2);
    // Nor does that undo what was said of the second.
    sign_in.refused(&second).unwrap();
    sign_in.refused(&first).unwrap();
    fake.answers(grant(3));
    assert_eq!(sign_in.token(), answered("hush-access-3"));
}

/// The refusal may have been about the repository, and nothing can be renewed.
#[test]
fn a_token_refused_with_nothing_to_renew_it_ends_nothing() {
    let clock = clock();
    let mut never_renewed = kept(&clock, HOUR);
    never_renewed.refresh_token = None;
    let fake = Fake::start([]);
    let sign_in = fake.sign_in(keeps(never_renewed), &clock);
    let token = sign_in.token().unwrap();
    sign_in.refused(&token).unwrap();
    assert_eq!(sign_in.token(), Ok(token));
    assert!(fake.sent().is_empty());
}

/// What was found with a token is of its sign-in, however often that was
/// renewed since; and of no other.
#[test]
fn what_was_found_is_noted_though_the_sign_in_was_renewed_meanwhile() {
    let clock = clock();
    let keep = keeps(kept(&clock, HOUR));
    let fake = Fake::start([]);
    for answer in [grant(2), grant(3), code(), grant(4), grant(5), grant(6)] {
        fake.answers(answer);
    }
    let sign_in = fake.sign_in(keep.clone(), &clock);
    let first = sign_in.token().unwrap();
    for _ in 0..2 {
        clock.moves(8 * HOUR);
        sign_in.token().unwrap();
    }
    sign_in.reaches(&first, REPOSITORY).unwrap();
    sign_in.signed_in_as(&first, "amelia").unwrap();
    assert_eq!(sign_in.token_for(REPOSITORY), answered("hush-access-3"));

    // Another signs in with no sign-out between, and is renewed too.
    signs_in(&sign_in, &clock);
    for _ in 0..2 {
        let late = sign_in.reaches(&first, REPOSITORY);
        assert_eq!(late, Err(SignInError::Changed));
        clock.moves(8 * HOUR);
        sign_in.token().unwrap();
    }
    // As does one in another process.
    let ours = sign_in.token().unwrap();
    let mut elsewhere = kept(&clock, HOUR);
    elsewhere.access_token = Token::new("hush-access-7");
    keep.save(&elsewhere).unwrap();
    let late = sign_in.reaches(&ours, REPOSITORY);
    assert_eq!(late, Err(SignInError::Changed));
}

/// As the store compares them.
#[test]
fn a_repository_is_the_same_however_its_address_is_written() {
    let clock = clock();
    let mut first = kept(&clock, -HOUR);
    first.repository = Some(REPOSITORY.to_string());
    let fake = Fake::start([grant(2)]);
    let sign_in = fake.sign_in(keeps(first), &clock);
    for address in [
        "https://example.test/amelia/logbook",
        "https://Example.test/amelia/logbook.git/",
    ] {
        assert_eq!(sign_in.token_for(address), answered("hush-access-2"));
    }
    let another = sign_in.token_for("https://example.test/Amelia/logbook");
    assert_eq!(another, Err(SignInError::NotForRepository));
}

/// A keep that tells of each load.
struct TellsOfLoads(Failing, Mutex<Sender<()>>);

impl Keep for TellsOfLoads {
    fn load(&self) -> std::result::Result<Option<Kept>, NotKept> {
        let _ = lock(&self.1).send(());
        self.0.load()
    }
    fn save(&self, kept: &Kept) -> std::result::Result<(), NotKept> {
        self.0.save(kept)
    }
    fn clear(&self) -> std::result::Result<(), NotKept> {
        self.0.clear()
    }
}

/// They do not each ask in turn, for as long as the server takes to fail.
#[test]
fn those_who_waited_for_a_renewal_get_what_it_came_to() {
    let brief = json!({
        "access_token": "hush-access-2", "expires_in": 60, "refresh_token": "hush-refresh-2",
    });
    for (answer, saves) in [
        (hangs_up(), true),
        (error("slow_down"), true),
        (error("bad_refresh_token"), true),
        (grant(2), false),
        (says(brief), true),
    ] {
        let clock = clock();
        let keep = Failing {
            inner: stale(&clock),
            ..Failing::default()
        };
        set(&keep.saves, !saves);
        let (loads, loaded) = channel();
        let fake = Fake::start([]);
        let keep = TellsOfLoads(keep, Mutex::new(loads));
        let sign_in = fake.sign_in(keep, &clock);
        let (asked, has_asked) = channel();
        // The server answers once each of the others has looked at the keep.
        fake.answers(answer.after(move || {
            while loaded.try_recv().is_ok() {}
            asked.send(()).unwrap();
            for _ in 0..3 {
                let _ = loaded.recv_timeout(Duration::from_secs(2));
            }
        }));
        let came_to = thread::scope(|threads| {
            let first = threads.spawn(|| sign_in.token());
            has_asked.recv().unwrap();
            let others = [(); 3].map(|()| threads.spawn(|| sign_in.token()));
            let first = first.join().unwrap();
            for other in others {
                assert_eq!(other.join().unwrap(), first);
            }
            first
        });
        assert_eq!(came_to.is_ok(), came_to == answered("hush-access-2"));
        assert_eq!(fake.sent().len(), 1, "{came_to:?}");
    }
}

#[test]
fn a_new_sign_ins_good_token_does_not_wait_for_the_old_ones_renewal() {
    let clock = clock();
    let fake = Fake::start([code()]);
    let sign_in = Arc::new(fake.sign_in(stale(&clock), &clock));
    let code = sign_in.begin().unwrap();
    clock.moves(5_000);
    let another = sign_in.clone();
    let (told, was_told) = channel();
    fake.answers(grant(2).after(move || {
        assert_eq!(another.step(&code), Ok(Step::SignedIn));
        let (given, is_given) = channel();
        thread::spawn(move || given.send(another.token()));
        let token = is_given.recv_timeout(Duration::from_secs(5));
        let _ = told.send(token.ok());
    }));
    fake.answers(grant(3));
    assert_eq!(sign_in.token(), answered("hush-access-3"));
    assert_eq!(was_told.recv().unwrap(), Some(answered("hush-access-3")));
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
        let elsewhere = format!("http://localhost:{port}");
        let within = format!("http://127.0.0.1:{}", fake.port);
        for to in [elsewhere, within] {
            fake.answers(raw(&format!(
                "HTTP/1.1 {code} Moved\r\nLocation: {to}/token\r\n\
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
