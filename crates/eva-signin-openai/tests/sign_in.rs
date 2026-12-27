mod provider;

use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use eva_signin_openai::{Folder, Trouble};
use provider::{browser, browser_with, env, query, run_browser, FakeClock, Provider, FULL_SCOPE, NO_PLAN_SCOPE};
use ring::digest::{digest, SHA256};

#[test]
fn first_address_has_exact_fields_and_matching_pkce() {
    let (_, p, _, accounts) = env();
    let w = accounts.begin(None, false).unwrap();
    let url = w.address().to_string();
    assert!(!url.contains("localhost") && !url.contains("person@example.com") && !url.contains("acc-secret"));
    let q = query(&url);
    assert_eq!(q.keys().map(String::as_str).collect::<Vec<_>>(), ["agent_name_hint", "client_id", "code_challenge", "code_challenge_method", "ext_agent_host_id", "nonce", "redirect_uri", "resource", "response_type", "scope", "state"]);
    assert_eq!((q["client_id"].as_str(), q["agent_name_hint"].as_str(), q["response_type"].as_str(), q["code_challenge_method"].as_str()), ("dynamic_agent_client", "Eva", "code", "S256"));
    assert_eq!((q["scope"].as_str(), q["resource"].as_str()), (FULL_SCOPE, format!("{}/v1", p.address()).as_str()));
    assert_eq!(q["redirect_uri"], format!("http://127.0.0.1:{}/auth/callback", w.port()));
    assert!(q["ext_agent_host_id"].starts_with("urn:uuid:") && q["ext_agent_host_id"].len() == 45);
    let (signed, status) = run_browser(w, "oaiapp_first", &[]);
    assert_eq!(status, 200);
    assert!(signed.unwrap().first);
    let req = p.requests().into_iter().find(|r| r.path == "/api/accounts/oauth/token").unwrap();
    assert_eq!(URL_SAFE_NO_PAD.encode(digest(&SHA256, req.form["code_verifier"].as_bytes()).as_ref()), q["code_challenge"]);
}

#[test]
fn second_sign_in_uses_issued_client_id_and_keeps_host_id() {
    let (p, dir) = (Provider::start(FakeClock::new(1_700_000_000)), tempfile::tempdir().unwrap());
    let w1 = p.accounts(Folder::new(dir.path())).begin(None, false).unwrap();
    let host1 = query(w1.address())["ext_agent_host_id"].clone();
    let (s1, st1) = run_browser(w1, "oaiapp_saved", &[]);
    assert_eq!(st1, 200);
    let w2 = p.accounts(Folder::new(dir.path())).begin(Some(&s1.unwrap().account.id), false).unwrap();
    let q2 = query(w2.address());
    assert_eq!((q2["client_id"].as_str(), q2["ext_agent_host_id"].as_str()), ("oaiapp_saved", host1.as_str()));
    for absent in ["agent_name_hint", "login_hint", "id_token_hint", "prompt"] { assert!(!q2.contains_key(absent), "{absent}"); }
    assert!(!w2.address().contains("person@example.com") && !w2.address().contains("acc-secret") && !w2.address().contains("ref-secret"));
    let (s2, st2) = run_browser(w2, "oaiapp_saved", &[]);
    assert_eq!((st2, s2.unwrap().first), (200, false));
}

#[test]
fn another_state_changes_nothing() {
    let (_, _p, _, accounts) = env();
    let w = accounts.begin(None, false).unwrap();
    let url = w.address().to_string();
    let t = thread::spawn(move || (browser_with(&url, "oaiapp_1", &[("state", Some("other"))]).0, browser(&url, "oaiapp_1").0));
    assert!(w.finish(Duration::from_secs(5), &AtomicBool::new(false)).unwrap().account.signed_in);
    assert_eq!(t.join().unwrap(), (400, 200));
}

#[test]
fn silent_connection_does_not_block_callback() {
    let (_, _p, _, accounts) = env();
    let w = accounts.begin(None, false).unwrap();
    let (_silent, start) = (TcpStream::connect(("127.0.0.1", w.port())).unwrap(), Instant::now());
    let (res, st) = run_browser(w, "oaiapp_q", &[]);
    assert!(st == 200 && res.unwrap().account.signed_in && start.elapsed() < Duration::from_secs(2));
}

#[test]
fn access_denied_saves_nothing_and_sends_no_code() {
    let (_, p, _, accounts) = env();
    let (res, st) = run_browser(accounts.begin(None, false).unwrap(), "oaiapp_1", &[("error", Some("access_denied")), ("code", None)]);
    assert_eq!((res.unwrap_err(), st), (Trouble::Declined, 200));
    assert!(accounts.list().unwrap().is_empty() && p.requests().is_empty());
}

#[test]
fn new_registration_without_client_id_fails() {
    let (_, p, _, accounts) = env();
    for ov in [[("client_id", None)], [("client_id", Some("dynamic_agent_client"))]] {
        assert!(matches!(run_browser(accounts.begin(None, false).unwrap(), "", &ov).0, Err(Trouble::NotProven(_))));
    }
    assert!(accounts.list().unwrap().is_empty() && p.requests().is_empty());
}

#[test]
fn another_client_id_or_subject_changes_nothing() {
    let (_, p, files, accounts) = env();
    let id = p.sign_in(&accounts, None, false, "oaiapp_mine").account.id;
    let before = files.files();
    for (cid, sub) in [("oaiapp_other", "user-1"), ("oaiapp_mine", "user-2")] {
        p.cfg(|c| c.sub = sub.into());
        assert_eq!(run_browser(accounts.begin(Some(&id), false).unwrap(), cid, &[]).0.unwrap_err(), Trouble::AnotherAccount);
        assert_eq!(files.files(), before);
    }
}

#[test]
fn missing_permission_turns_plan_off_until_consent() {
    let (_, p, _, accounts) = env();
    p.cfg(|c| c.scope = NO_PLAN_SCOPE.into());
    let s1 = p.sign_in(&accounts, None, false, "oaiapp_np");
    assert!(s1.account.signed_in && !s1.account.uses_plan && !s1.first);
    assert_eq!(accounts.token(&s1.account.id, None).unwrap_err(), Trouble::PlanOff);

    p.cfg(|c| c.scope = FULL_SCOPE.into());
    let w = accounts.begin(Some(&s1.account.id), true).unwrap();
    assert_eq!(query(w.address()).get("prompt").map(String::as_str), Some("consent"));
    assert!(!w.address().contains("person@example.com") && !w.address().contains("acc-secret"));
    let (s2, st) = run_browser(w, "oaiapp_np", &[]);
    let s2 = s2.unwrap();
    assert!(st == 200 && s2.account.uses_plan && s2.first && accounts.token(&s2.account.id, None).is_ok());
}

#[test]
fn stop_and_time_limit_end_sign_in() {
    let (_, _p, _, accounts) = env();
    let stop = Arc::new(AtomicBool::new(false));
    let (w, s2) = (accounts.begin(None, false).unwrap(), Arc::clone(&stop));
    let t = thread::spawn(move || { thread::sleep(Duration::from_millis(40)); s2.store(true, Ordering::Relaxed); });
    assert_eq!(w.finish(Duration::from_secs(5), &stop).unwrap_err(), Trouble::Stopped);
    t.join().unwrap();
    assert_eq!(accounts.begin(None, false).unwrap().finish(Duration::from_millis(50), &AtomicBool::new(false)).unwrap_err(), Trouble::TooLate);
}

#[test]
fn two_accounts_with_same_email_get_two_labels() {
    let (clock, p, _, accounts) = env();
    p.sign_in(&accounts, None, false, "oaiapp_a");
    clock.advance(10);
    p.sign_in(&accounts, None, false, "oaiapp_b");
    assert_eq!(accounts.list().unwrap().into_iter().map(|a| a.label).collect::<Vec<_>>(), ["person@example.com", "person@example.com (2)"]);
}
