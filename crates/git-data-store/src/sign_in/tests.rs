// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Asking for a code, against a made-up server on this machine.

use serde_json::json;

use super::testing::*;
use super::*;
use crate::testing::thief;

#[test]
fn a_code_is_asked_for_and_shown() {
    let fake = Fake::start([code()]);
    let clock = clock();
    let code = fake.sign_in(&clock).begin().unwrap();
    assert_eq!(code.user_code, "hush-WDJB-MJHT");
    assert_eq!(code.verification_uri, WHERE);
    assert_eq!(code.expires_at, clock.now() + 900_000);
    let asked = form(&[("client_id", "client")]);
    assert_eq!(fake.sent(), [("/code".to_string(), asked)]);
}

#[test]
fn each_failure_is_told_by_its_kind() {
    let fails = |answer| Fake::start([answer]).sign_in(&clock()).begin().unwrap_err();
    // GitHub answers a refusal with a 200, and a code known is one whatever the status.
    for status_is in [200, 400, 503] {
        let refused = status(status_is, "{\"error\": \"device_flow_disabled\"}");
        let error = fails(refused);
        assert_eq!(error, SignInError::Refused("device_flow_disabled"));
    }
    let unknown = fails(says(json!({ "error": "hush-its own" })));
    assert!(matches!(unknown, SignInError::Refused(_)), "{unknown:?}");
    for unreached in [
        hangs_up(),
        status(503, "<html>Service Unavailable</html>"),
        // A gateway's own error is not the server refusing anything.
        status(502, "{\"error\": \"Bad Gateway\"}"),
        status(429, ""),
        status(200, "<html>Sign in to this network</html>"),
    ] {
        let error = fails(unreached);
        assert!(
            matches!(error, SignInError::OutOfReach(Error::Unreachable(_))),
            "{error:?}"
        );
    }
    for other in [status(403, "Forbidden"), says(json!({ "expires_in": 900 }))] {
        let error = fails(other);
        assert!(matches!(error, SignInError::Other(_)), "{error:?}");
    }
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
        Fake::start([answer]).sign_in(&clock()).begin()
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
        for (to, sent) in [(elsewhere, 1), (within, 2), (String::new(), 3)] {
            fake.answers(raw(&format!(
                "HTTP/1.1 {code_is} Moved\r\nLocation: {to}/token\r\n\
                 Content-Length: 0\r\nConnection: close\r\n\r\n"
            )));
            let begun = fake.sign_in(&clock()).begin();
            assert!(matches!(begun, Err(SignInError::Other(_))));
            assert_eq!(fake.sent().len(), sent);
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
fn no_failure_shows_a_code() {
    let failures = failures_that_repeat_a_secret();
    for (n, failure) in failures.into_iter().enumerate() {
        let error = Fake::start([failure]).sign_in(&clock()).begin();
        shows_no_secret(&format!("answer {n}"), &error.unwrap_err());
    }
    // And with nothing listening there.
    let gone = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let url = format!("http://127.0.0.1:{gone}/hush-path");
    let server = SignInServer::new("client", &url, &url).unwrap();
    let error = SignIn::new(server).begin().unwrap_err();
    assert!(matches!(error, SignInError::OutOfReach(_)), "{error:?}");
    shows_no_secret("nothing there", &error);
    no_secret_was_logged();
}

#[test]
fn no_debug_shows_a_code() {
    let sign_in = Fake::start([code()]).sign_in(&clock());
    let code = sign_in.begin().unwrap();
    let shown = format!("{code:?} {code:#?} {sign_in:?}");
    assert!(!shown.contains(SECRET), "{shown}");
}
