// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Signing in, step by step and waited for, and what is kept of it, against a
//! made-up server on this machine.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc::channel;
use std::thread;

use serde_json::json;

use super::testing::*;
use super::*;
use crate::testing::thief;

/// Take a step once its time has come.
fn next_step(sign_in: &SignIn, code: &DeviceCode, clock: &TestClock) -> Result<Step> {
    if let Step::Pending { again_in } | Step::OutOfReach { again_in, .. } = sign_in.step(code)? {
        clock.moves(again_in.as_millis() as i64);
    }
    sign_in.step(code)
}

fn seconds(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

#[test]
fn signing_in_polls_until_the_code_is_entered_slowing_down_when_told_to() {
    let fake = Fake::start([
        code(),
        error("authorization_pending"),
        hangs_up(),
        error("slow_down"),
        grant(1),
    ]);
    let (keep, clock) = (KeptInMemory::default(), clock());
    let sign_in = fake.sign_in(keep.clone(), &clock);

    let code = sign_in.begin().unwrap();
    assert_eq!(code.user_code, "hush-WDJB-MJHT");
    assert_eq!(code.verification_uri, WHERE);
    assert_eq!(code.expires_at, clock.now() + 900_000);
    let mut told = Vec::new();
    sign_in
        .wait(&code, &mut |why| told.push(why.cloned()))
        .unwrap();
    // Once each way, not at every poll.
    assert!(
        matches!(told[..], [Some(Error::Unreachable(_)), None]),
        "{told:?}"
    );

    assert_eq!(*clock.paused.lock().unwrap(), [5, 5, 5, 10].map(seconds));
    let sent = fake.sent();
    assert_eq!(
        sent[0],
        ("/code".to_string(), form(&[("client_id", "client")]))
    );
    let poll = form(&[
        ("client_id", "client"),
        ("device_code", "hush-device"),
        ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
    ]);
    assert_eq!(sent[4], ("/token".to_string(), poll));
    let kept = keep.load().unwrap().unwrap();
    assert_eq!(kept.access_token.secret(), "hush-access-1");
    assert_eq!(kept.refresh_token.unwrap().secret(), "hush-refresh-1");
    assert_eq!(kept.expires_at, Some(clock.now() + 8 * HOUR));
    assert_eq!(
        kept.refresh_expires_at,
        Some(clock.now() + 15_724_800 * 1000)
    );
    let nobody_yet = SignedIn {
        repository: None,
        account: None,
    };
    assert_eq!(sign_in.signed_in(), Ok(Some(nobody_yet)));
}

#[test]
fn a_code_refused_run_out_or_stopped_signs_nobody_in() {
    // How the wait ends when the last poll is answered so, with the code's
    // time run out or not.
    let ends = |answer, run_out| {
        let (keep, clock) = (KeptInMemory::default(), clock());
        let fake = Fake::start([code(), answer]);
        let sign_in = fake.sign_in(keep.clone(), &clock);
        let code = sign_in.begin().unwrap();
        if run_out {
            clock.moves(900_000);
        }
        let ended = sign_in.wait(&code, &mut |_| {}).unwrap_err();
        assert_eq!(keep.load(), Ok(None));
        ended
    };
    assert_eq!(ends(error("access_denied"), false), SignInError::Denied);
    assert_eq!(
        ends(error("expired_token"), false),
        SignInError::CodeExpired
    );
    // Its time runs out here with the server still waiting.
    for waits in ["authorization_pending", "slow_down"] {
        assert_eq!(ends(error(waits), true), SignInError::CodeExpired);
    }
    // It runs out with the server not reached: whether it was entered is not known.
    let unreached = ends(hangs_up(), true);
    assert!(
        matches!(unreached, SignInError::OutOfReach(Error::Unreachable(_))),
        "{unreached:?}"
    );
    assert_eq!(
        ends(error("device_flow_disabled"), false),
        SignInError::Refused("device_flow_disabled")
    );

    let fake = Fake::start([code()]);
    let sign_in = fake.sign_in(KeptInMemory::default(), &clock());
    let code = sign_in.begin().unwrap();
    code.stop();
    let stopped = sign_in.wait(&code, &mut |_| {});
    assert_eq!(stopped, Err(SignInError::Stopped));
    assert_eq!(fake.sent().len(), 1, "a code stopped is not polled for");
}

/// Approved in time, and asked about after: the server is the one that knows.
#[test]
fn a_code_entered_in_time_signs_in_after_its_time() {
    let clock = clock();
    let fake = Fake::start([code(), grant(1)]);
    let sign_in = fake.sign_in(KeptInMemory::default(), &clock);
    let code = sign_in.begin().unwrap();
    clock.moves(1_000_000);
    assert_eq!(sign_in.step(&code), Ok(Step::SignedIn));
}

#[test]
fn a_request_turned_down_ends_the_wait_and_a_gateways_failure_or_page_does_not() {
    let clock = clock();
    let fake = Fake::start([code(), status(403, "Forbidden")]);
    let sign_in = fake.sign_in(KeptInMemory::default(), &clock);
    let first = sign_in.begin().unwrap();
    let ended = sign_in.wait(&first, &mut |_| {}).unwrap_err();
    assert!(matches!(&ended, SignInError::Other(why) if why.contains("403")));
    assert_eq!(fake.sent().len(), 2);

    for answer in [
        code(),
        status(503, "<html>Service Unavailable</html>"),
        // A gateway's own error is not the server refusing anything.
        status(502, "{\"error\": \"Bad Gateway\"}"),
        status(429, ""),
        status(200, "<html>Sign in to this network</html>"),
        grant(1),
    ] {
        fake.answers(answer);
    }
    let second = sign_in.begin().unwrap();
    let mut told = Vec::new();
    sign_in
        .wait(&second, &mut |why| told.push(why.unwrap().to_string()))
        .unwrap();
    assert_eq!(told, ["the server could not answer (HTTP status 503)"]);
}

#[test]
fn stopped_while_the_poll_that_brings_the_token_is_under_way_nobody_is_signed_in() {
    let (keep, clock) = (KeptInMemory::default(), clock());
    let fake = Fake::start([code()]);
    let sign_in = fake.sign_in(keep.clone(), &clock);
    let code = Arc::new(sign_in.begin().unwrap());
    let stopping = code.clone();
    // It answers while the poll holds the code: it does not wait for the server.
    fake.answers(grant(1).after(move || stopping.stop()));
    let stopped = sign_in.wait(&code, &mut |_| {});
    assert_eq!(stopped, Err(SignInError::Stopped));
    assert_eq!(keep.load(), Ok(None));
    assert_eq!(sign_in.step(&code), Err(SignInError::Stopped));
}

/// Whether the code was asked for already, not answered yet, or polled with.
#[test]
fn signing_out_stops_every_wait_begun_before_it() {
    let clock = clock();
    let keep = KeptInMemory::default();
    let fake = Fake::start([]);
    let sign_in = Arc::new(fake.sign_in(keep.clone(), &clock));
    let stopped = Err(SignInError::Stopped);
    let signing_out = || {
        let sign_in = sign_in.clone();
        move || sign_in.sign_out().unwrap()
    };

    fake.answers(code());
    let polled = sign_in.begin().unwrap();
    fake.answers(grant(1).after(signing_out()));
    assert_eq!(next_step(&sign_in, &polled, &clock), stopped);
    assert_eq!(keep.load(), Ok(None));

    fake.answers(code());
    let waiting = sign_in.begin().unwrap();
    sign_in.sign_out().unwrap();
    fake.answers(code().after(signing_out()));
    let asked_for = sign_in.begin().unwrap();
    let sent = fake.sent().len();
    clock.moves(5_000);
    for code in [&polled, &waiting, &asked_for] {
        assert_eq!(sign_in.step(code), stopped);
    }
    assert_eq!(fake.sent().len(), sent);

    // One begun after it is another.
    fake.answers(code());
    fake.answers(grant(2));
    let after = sign_in.begin().unwrap();
    assert_eq!(next_step(&sign_in, &after, &clock), Ok(Step::SignedIn));
}

#[test]
fn how_a_wait_ended_is_answered_to_every_later_step_with_no_server_asked() {
    for (answer, takes_its_time, saves) in [
        (error("access_denied"), 0, true),
        (error("expired_token"), 0, true),
        (error("incorrect_device_code"), 0, true),
        (status(403, "Forbidden"), 0, true),
        (says(json!({ "nothing": "here" })), 0, true),
        (error("authorization_pending"), 900_000, true),
        (hangs_up(), 900_000, true),
        (grant(1), 0, false),
    ] {
        let clock = clock();
        let keep = Failing::default();
        set(&keep.saves, !saves);
        // The next would sign them in.
        let fake = Fake::start([code(), answer, grant(2)]);
        let sign_in = fake.sign_in(keep.clone(), &clock);
        let code = sign_in.begin().unwrap();
        clock.moves(5_000 + takes_its_time);
        let ended = sign_in.step(&code).unwrap_err();
        set(&keep.saves, false);
        code.stop();
        clock.moves(5_000);
        assert_eq!(sign_in.step(&code), Err(ended.clone()));
        assert_eq!(sign_in.wait(&code, &mut |_| {}), Err(ended));
        assert_eq!(fake.sent().len(), 2);
        assert_eq!(keep.load(), Ok(None));
    }
}

/// A page's thread may be the one the keep needs. A stop that comes as the
/// sign-in is kept comes after it.
#[test]
fn a_stop_does_not_wait_for_the_keep() {
    let clock = clock();
    let shared = Arc::new(Mutex::new(None::<Arc<DeviceCode>>));
    let stopping = shared.clone();
    let keep = OnSave(KeptInMemory::default(), move || {
        let code = stopping.lock().unwrap().clone().unwrap();
        let (stopped, has_stopped) = channel();
        thread::spawn(move || {
            code.stop();
            stopped.send(())
        });
        let stopped = has_stopped.recv_timeout(seconds(5));
        assert!(stopped.is_ok(), "the stop waits for the keep");
    });
    let fake = Fake::start([code(), grant(1)]);
    let sign_in = fake.sign_in(keep, &clock);
    let code = Arc::new(sign_in.begin().unwrap());
    *shared.lock().unwrap() = Some(code.clone());
    assert_eq!(next_step(&sign_in, &code, &clock), Ok(Step::SignedIn));
    assert_eq!(sign_in.step(&code), Ok(Step::SignedIn));
    assert!(sign_in.signed_in().unwrap().is_some());
}

/// The older sign-in is there still, and is not used.
#[test]
fn a_keep_that_panics_is_one_that_failed() {
    let clock = clock();
    let older = keeps(kept(&clock, HOUR));
    let keep = OnSave(older.clone(), || panic!("the keep's own"));
    let fake = Fake::start([code(), grant(2)]);
    let sign_in = fake.sign_in(keep, &clock);
    let code = sign_in.begin().unwrap();
    clock.moves(5_000);
    let step = catch_unwind(AssertUnwindSafe(|| sign_in.step(&code)));
    assert!(step.is_err());
    assert!(older.load().unwrap().is_some());
    assert_eq!(sign_in.signed_in(), Ok(None));
    clock.moves(5_000);
    assert_eq!(sign_in.step(&code), Err(SignInError::NotKept));
    assert_eq!(fake.sent().len(), 2);
}

#[test]
fn a_clock_put_forward_ends_no_code() {
    let clock = clock();
    let fake = Fake::start([code(), error("authorization_pending"), grant(1)]);
    let sign_in = fake.sign_in(KeptInMemory::default(), &clock);
    let code = sign_in.begin().unwrap();
    clock.is_changed_by(9 * HOUR);
    clock.moves(5_000);
    let again_in = seconds(5);
    assert_eq!(sign_in.step(&code), Ok(Step::Pending { again_in }));
    assert_eq!(next_step(&sign_in, &code, &clock), Ok(Step::SignedIn));
}

/// By the system's own clock, which nothing else here waits on: the interval
/// is an hour, and the wait ends at once.
#[test]
fn stopping_wakes_a_wait() {
    let fake = Fake::start([code_every(json!(3600))]);
    let sign_in = SignIn::new(fake.server(), KeptInMemory::default());
    let code = sign_in.begin().unwrap();
    thread::scope(|threads| {
        let waiting = threads.spawn(|| sign_in.wait(&code, &mut |_| {}));
        code.stop();
        assert_eq!(waiting.join().unwrap(), Err(SignInError::Stopped));
    });
}

#[test]
fn a_step_asks_the_server_only_once_its_interval_has_passed() {
    let clock = clock();
    let fake = Fake::start([code(), hangs_up(), error("slow_down"), grant(1)]);
    let sign_in = fake.sign_in(KeptInMemory::default(), &clock);
    let code = sign_in.begin().unwrap();
    let pending = |again_in| {
        Ok(Step::Pending {
            again_in: seconds(again_in),
        })
    };

    assert_eq!(sign_in.step(&code), pending(5));
    clock.moves(3_000);
    assert_eq!(sign_in.step(&code), pending(2));
    assert_eq!(fake.sent().len(), 1);

    // Not reached, and said so until the server is asked again.
    clock.moves(2_000);
    for again in [5, 4] {
        let step = sign_in.step(&code).unwrap();
        assert!(
            matches!(&step, Step::OutOfReach { again_in, .. } if *again_in == seconds(again)),
            "{step:?}"
        );
        clock.moves(1_000);
    }
    assert_eq!(fake.sent().len(), 2);
    clock.moves(3_000);
    assert_eq!(sign_in.step(&code), pending(10));

    // The clock put back or forward is neither hours more to wait nor none.
    for change in [-9 * HOUR, 90 * HOUR] {
        clock.is_changed_by(change);
        assert_eq!(sign_in.step(&code), pending(10));
    }
    clock.moves(10_000);
    assert_eq!(sign_in.step(&code), Ok(Step::SignedIn));
    // Asked again, as by a page that lost the answer, it asks no server.
    assert_eq!(sign_in.step(&code), Ok(Step::SignedIn));
    assert_eq!(fake.sent().len(), 4);
}

#[test]
fn the_interval_is_read_as_a_number() {
    for (interval, milliseconds) in [
        (json!(0.05), 50),
        (json!(7), 7_000),
        // RFC 8628: five seconds where the server names none.
        (json!(null), 5_000),
        (json!(0), 5_000),
        (json!("7"), 5_000),
    ] {
        let fake = Fake::start([code_every(interval)]);
        let sign_in = fake.sign_in(KeptInMemory::default(), &clock());
        let code = sign_in.begin().unwrap();
        let again_in = Duration::from_millis(milliseconds);
        assert_eq!(sign_in.step(&code), Ok(Step::Pending { again_in }));
    }
    // A number of any size is waited for, and is no panic.
    let fake = Fake::start([code_every(json!(1e300))]);
    let sign_in = fake.sign_in(KeptInMemory::default(), &clock());
    let code = sign_in.begin().unwrap();
    assert!(matches!(sign_in.step(&code), Ok(Step::Pending { .. })));
}

#[test]
fn signing_out_leaves_no_sign_in() {
    let clock = clock();
    let mut before = kept(&clock, HOUR);
    before.repository = Some(REPOSITORY.to_string());
    before.account = Some("amelia".to_string());
    let keep = keeps(before);
    let sign_in = Fake::start([]).sign_in(keep.clone(), &clock);
    let signed_in = sign_in.signed_in().unwrap().unwrap();
    assert_eq!(signed_in.repository.as_deref(), Some(REPOSITORY));
    assert_eq!(signed_in.account.as_deref(), Some("amelia"));
    sign_in.sign_out().unwrap();
    assert_eq!(sign_in.signed_in(), Ok(None));
    assert_eq!(keep.load(), Ok(None));
    sign_in.sign_out().unwrap();
}

#[test]
fn a_keep_that_fails_to_load_says_so_and_ends_nothing() {
    let clock = clock();
    let keep = Failing {
        inner: keeps(kept(&clock, HOUR)),
        ..Failing::default()
    };
    let sign_in = Fake::start([]).sign_in(keep.clone(), &clock);
    set(&keep.loads, true);
    assert_eq!(sign_in.signed_in(), Err(SignInError::NotKept));
    set(&keep.loads, false);
    assert!(sign_in.signed_in().unwrap().is_some());
}

/// The keep still holds an older sign-in, as it could not be cleared either:
/// it is not used, and the next sign-in the keep takes is.
#[test]
fn a_sign_in_that_could_not_be_kept_is_a_sign_out() {
    let clock = clock();
    let older = kept(&clock, HOUR);
    let keep = Failing {
        inner: keeps(older.clone()),
        ..Failing::default()
    };
    let fake = Fake::start([code(), grant(2), code(), grant(3)]);
    let sign_in = fake.sign_in(keep.clone(), &clock);
    set(&keep.saves, true);
    set(&keep.clears, true);
    let code = sign_in.begin().unwrap();
    assert_eq!(
        next_step(&sign_in, &code, &clock),
        Err(SignInError::NotKept)
    );
    assert_eq!(keep.inner.load(), Ok(Some(older)));
    assert_eq!(sign_in.signed_in(), Ok(None));

    set(&keep.saves, false);
    let code = sign_in.begin().unwrap();
    assert_eq!(next_step(&sign_in, &code, &clock), Ok(Step::SignedIn));
    let kept = keep.inner.load().unwrap().unwrap();
    assert_eq!(kept.access_token.secret(), "hush-access-3");
    assert!(sign_in.signed_in().unwrap().is_some());
}

/// Where the keep can be cleared, the older sign-in is not there to be found
/// when the application starts again.
#[test]
fn a_sign_in_that_could_not_be_kept_leaves_none_in_the_keep() {
    let clock = clock();
    let keep = Failing {
        inner: keeps(kept(&clock, HOUR)),
        ..Failing::default()
    };
    set(&keep.saves, true);
    let fake = Fake::start([code(), grant(2)]);
    let sign_in = fake.sign_in(keep.clone(), &clock);
    let code = sign_in.begin().unwrap();
    assert_eq!(
        next_step(&sign_in, &code, &clock),
        Err(SignInError::NotKept)
    );
    assert_eq!(keep.inner.load(), Ok(None));
}

#[test]
fn a_sign_out_the_keep_would_not_make_is_said_and_is_one_here() {
    let clock = clock();
    let keep = Failing {
        inner: keeps(kept(&clock, HOUR)),
        ..Failing::default()
    };
    let sign_in = Fake::start([]).sign_in(keep.clone(), &clock);
    set(&keep.clears, true);
    assert_eq!(sign_in.sign_out(), Err(SignInError::NotKept));
    assert_eq!(sign_in.signed_in(), Ok(None));
    set(&keep.clears, false);
    sign_in.sign_out().unwrap();
    assert_eq!(keep.inner.load(), Ok(None));
}

/// A page may open it as it is.
#[test]
fn a_code_is_entered_over_https_or_on_this_machine_and_nowhere_else() {
    let begun = |address: &str| {
        let answer = says(json!({
            "device_code": "hush-device",
            "user_code": "hush-WDJB-MJHT",
            "verification_uri": address,
            "expires_in": 900,
        }));
        Fake::start([answer])
            .sign_in(KeptInMemory::default(), &clock())
            .begin()
    };
    for address in [WHERE, "http://localhost:8080/device", "http://127.0.0.1/a"] {
        assert_eq!(begun(address).unwrap().verification_uri, address);
    }
    for address in [
        "javascript:alert('hush-')",
        "http://example.test/hush-device",
        "file:///hush-device",
        "https://user:hush-password@example.test/device",
        "hush-not an address",
    ] {
        let error = begun(address).unwrap_err();
        assert!(matches!(error, SignInError::Other(_)), "{error:?}");
        shows_no_secret(address, &error);
    }
}

/// Neither to another server nor within this one: one request is sent each time.
#[test]
fn no_redirect_is_followed() {
    let (port, heard) = thief();
    for code_is in [301, 302, 303, 307, 308] {
        let fake = Fake::start([]);
        let elsewhere = format!("http://localhost:{port}");
        let within = format!("http://127.0.0.1:{}", fake.port);
        for to in [elsewhere, within, String::new()] {
            let redirect = || {
                raw(&format!(
                    "HTTP/1.1 {code_is} Moved\r\nLocation: {to}/token\r\n\
                     Content-Length: 0\r\nConnection: close\r\n\r\n"
                ))
            };
            let clock = clock();
            let sign_in = fake.sign_in(KeptInMemory::default(), &clock);
            let before = fake.sent().len();
            fake.answers(redirect());
            assert!(matches!(sign_in.begin(), Err(SignInError::Other(_))));
            fake.answers(code());
            fake.answers(redirect());
            let code = sign_in.begin().unwrap();
            let step = next_step(&sign_in, &code, &clock);
            assert!(matches!(step, Err(SignInError::Other(_))), "{step:?}");
            assert_eq!(fake.sent().len(), before + 3);
        }
    }
    assert!(heard.lock().unwrap().is_empty());
}

#[test]
fn a_code_or_token_goes_over_http_to_this_machine_alone() {
    let good = "https://example.test/token";
    for url in [good, "http://localhost:8080/token", "http://127.0.0.1/a"] {
        assert!(SignInServer::new("client", url, url).is_ok(), "{url}");
    }
    for url in [
        "http://example.test/token",
        "http://localhost.example.test/token",
        "https://user:hush-password@example.test/token",
        "hush-not an address",
    ] {
        for (code_url, token_url) in [(url, good), (good, url)] {
            let error = SignInServer::new("client", code_url, token_url).unwrap_err();
            assert!(matches!(error, SignInError::Other(_)), "{error:?}");
            shows_no_secret(url, &error);
        }
    }
}

#[test]
fn no_failure_shows_a_code_or_a_token() {
    let clock = clock();
    let count = failures_that_repeat_a_secret().len();
    for n in 0..count {
        let failure = || failures_that_repeat_a_secret().remove(n);
        let fake = Fake::start([failure(), code(), failure()]);
        let sign_in = fake.sign_in(KeptInMemory::default(), &clock);
        shows_no_secret(
            &format!("a code, answer {n}"),
            &sign_in.begin().unwrap_err(),
        );
        let code = sign_in.begin().unwrap();
        let polled = match next_step(&sign_in, &code, &clock) {
            Ok(Step::OutOfReach { why, .. }) => SignInError::OutOfReach(why),
            Err(error) => error,
            other => panic!("answer {n}: {other:?}"),
        };
        shows_no_secret(&format!("a poll, answer {n}"), &polled);
    }
    // And with nothing listening there.
    let gone = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let url = format!("http://127.0.0.1:{gone}/hush-path");
    let server = SignInServer::new("client", &url, &url).unwrap();
    let error = SignIn::new(server, KeptInMemory::default())
        .begin()
        .unwrap_err();
    assert!(matches!(error, SignInError::OutOfReach(_)), "{error:?}");
    shows_no_secret("nothing there", &error);
    no_secret_was_logged();
}

#[test]
fn no_debug_shows_a_code_or_a_token() {
    let clock = clock();
    let keep = keeps(kept(&clock, HOUR));
    let sign_in = Fake::start([code()]).sign_in(keep.clone(), &clock);
    let code = sign_in.begin().unwrap();
    let kept = keep.load().unwrap();
    for shown in [
        format!("{:?} {code:#?}", code),
        format!("{:?} {sign_in:#?}", sign_in),
        format!("{:?} {keep:#?}", keep),
        format!("{:?} {kept:#?}", kept),
    ] {
        assert!(!shown.contains(SECRET), "{shown}");
    }
}

/// Tauri runs a command as a task of tokio's, where a runtime can't be waited
/// on.
#[test]
fn a_sign_in_can_be_made_within_tokio() {
    let runtime = tokio::runtime::Builder::new_multi_thread().build().unwrap();
    let command = async {
        let clock = clock();
        let fake = Fake::start([code(), grant(1)]);
        let sign_in = fake.sign_in(KeptInMemory::default(), &clock);
        let code = sign_in.begin().unwrap();
        next_step(&sign_in, &code, &clock)
    };
    let step = runtime.block_on(runtime.spawn(command)).unwrap();
    assert_eq!(step, Ok(Step::SignedIn));
}
