mod provider;

use std::sync::{Arc, Barrier};
use std::thread;
use std::time::Duration;

use eva_signin_openai::{Accounts, Clock, Folder, Place, PlanModel, SignedOut, SystemClock, Trouble};
use provider::{env, Answer, FakeClock, FakeWire, Provider};
use serde_json::json;

const TOKEN: &str = "/api/accounts/oauth/token";
const REVOKE: &str = "/api/accounts/oauth/revoke";

#[test]
fn token_renewal_respects_freshness_early_window_and_earliest_refresh_at() {
    let (clock, p, files, accounts) = env();
    p.cfg(|c| c.earliest_refresh_at = Some(1_700_003_400));
    let id = p.sign_in(&accounts, None, false, "oaiapp_t").account.id;
    p.clear_requests();
    let t1 = accounts.token(&id, None).unwrap();
    clock.set(1_700_003_300);
    assert_eq!(accounts.token(&id, None).unwrap(), t1);
    assert!(p.requests().is_empty());
    clock.set(1_700_003_400);
    assert_ne!(accounts.token(&id, None).unwrap(), t1);
    assert!(files.text(&id).contains("ref-secret-2") && !files.text(&id).contains("ref-secret-1"));

    p.cfg(|c| c.earliest_refresh_at = None);
    let id2 = p.sign_in(&accounts, None, false, "oaiapp_t2").account.id;
    let first = accounts.token(&id2, None).unwrap();
    p.clear_requests();
    clock.advance(3299);
    assert_eq!(accounts.token(&id2, None).unwrap(), first);
    assert!(p.requests().is_empty());
    clock.advance(1);
    assert_ne!(accounts.token(&id2, None).unwrap(), first);
    assert_eq!(p.count(TOKEN), 1);
}

#[test]
fn service_unavailable_keeps_tokens_and_falls_back_while_valid() {
    let (clock, p, files, accounts) = env();
    let id = p.sign_in(&accounts, None, false, "oaiapp_503").account.id;
    let (first, before) = (accounts.token(&id, None).unwrap(), files.files());
    p.queue(TOKEN, Answer::Json(503, json!({"error": "unavailable"})));
    clock.advance(3400);
    assert_eq!(accounts.token(&id, None).unwrap(), first);
    assert_eq!(files.files(), before);
    p.queue(TOKEN, Answer::Json(503, json!({"error": "unavailable"})));
    clock.advance(200);
    assert_eq!(accounts.token(&id, None).unwrap_err(), Trouble::Away);
    assert_eq!(files.files(), before);
}

#[test]
fn ended_error_codes_clear_tokens_and_invalid_client_clears_nothing() {
    for code in ["invalid_grant", "invalid_refresh_token", "token_expired", "refresh_token_expired", "refresh_token_invalidated", "refresh_token_reused"] {
        let (clock, p, files, accounts) = env();
        let id = p.sign_in(&accounts, None, false, "oaiapp_end").account.id;
        p.queue(TOKEN, Answer::Json(400, json!({"error": code})));
        clock.advance(3400);
        assert_eq!(accounts.token(&id, None).unwrap_err(), Trouble::SignIn, "code={code}");
        assert!(!accounts.list().unwrap()[0].signed_in);
        let saved = files.text(&id);
        assert!(saved.contains("oaiapp_end") && !saved.contains("acc-secret") && !saved.contains("ref-secret"));
    }
    let (clock, p, files, accounts) = env();
    let id = p.sign_in(&accounts, None, false, "oaiapp_ic").account.id;
    let before = files.files();
    p.queue(TOKEN, Answer::Json(400, json!({"error": "invalid_client"})));
    clock.advance(3400);
    assert_eq!(accounts.token(&id, None).unwrap_err(), Trouble::Registration);
    assert_eq!(files.files(), before);
}

#[test]
fn two_accounts_and_eight_threads_renew_once() {
    let clock = FakeClock::new(1_700_000_000);
    let (p, dir) = (Provider::start(clock.clone()), tempfile::tempdir().unwrap());
    let (a1, a2) = (p.accounts(Folder::new(dir.path())), p.accounts(Folder::new(dir.path())));
    let id = p.sign_in(&a1, None, false, "oaiapp_race").account.id;
    p.clear_requests();
    p.cfg(|c| c.token_pause = Duration::from_millis(80));
    clock.advance(3400);
    let bar = Arc::new(Barrier::new(8));
    let got: Vec<String> = (0..8).map(|i| {
        let (acc, id, bar) = (Arc::clone(if i % 2 == 0 { &a1 } else { &a2 }), id.clone(), Arc::clone(&bar));
        thread::spawn(move || { bar.wait(); acc.token(&id, None).unwrap() })
    }).collect::<Vec<_>>().into_iter().map(|h| h.join().unwrap()).collect();
    assert!(got.iter().all(|t| t == "acc-secret-2") && p.count(TOKEN) == 1);
}

#[test]
fn failed_disk_write_loses_nothing_and_never_revives_signed_out() {
    let (clock, p, files, a1) = env();
    let a2 = p.accounts(files.clone());
    let id = p.sign_in(&a1, None, false, "oaiapp_disk").account.id;
    files.fail_writes(true);
    clock.advance(3400);
    assert_eq!(a1.token(&id, None).unwrap(), "acc-secret-2");
    files.fail_writes(false);
    assert_eq!(a1.token(&id, None).unwrap(), "acc-secret-2");
    assert!(files.text(&id).contains("ref-secret-2"));
    clock.advance(3400);
    assert_eq!(a1.token(&id, None).unwrap(), "acc-secret-3");

    files.fail_writes(true);
    clock.advance(3400);
    assert_eq!(a1.token(&id, None).unwrap(), "acc-secret-4");
    files.fail_writes(false);
    assert_eq!(a2.sign_out(&id).unwrap(), SignedOut::Everywhere);
    assert_eq!(a1.token(&id, None).unwrap_err(), Trouble::SignIn);
    assert!(!a1.list().unwrap()[0].signed_in);
}

#[test]
fn two_failed_disk_writes_in_a_row_lose_nothing() {
    let (clock, p, files, accounts) = env();
    let id = p.sign_in(&accounts, None, false, "oaiapp_disk2").account.id;
    files.fail_writes(true);
    clock.advance(3400);
    assert_eq!(accounts.token(&id, None).unwrap(), "acc-secret-2");
    clock.advance(3400);
    assert_eq!(accounts.token(&id, None).unwrap(), "acc-secret-3");
    files.fail_writes(false);
    assert_eq!(accounts.token(&id, None).unwrap(), "acc-secret-3");
    assert!(files.text(&id).contains("ref-secret-3"));
}

#[test]
fn refused_token_renews_once() {
    let (_, p, _, accounts) = env();
    let id = p.sign_in(&accounts, None, false, "oaiapp_ref").account.id;
    let first = accounts.token(&id, None).unwrap();
    p.clear_requests();
    let second = accounts.token(&id, Some(&first)).unwrap();
    assert_ne!(second, first);
    assert_eq!(accounts.token(&id, Some(&first)).unwrap(), second);
    assert_eq!(p.count(TOKEN), 1);
}

#[test]
fn sign_out_revokes_retries_when_away_and_clears_tokens() {
    let (clock, p, files, accounts) = env();
    let id = p.sign_in(&accounts, None, false, "oaiapp_out").account.id;
    p.clear_requests();
    assert_eq!(accounts.sign_out(&id).unwrap(), SignedOut::Everywhere);
    let rev = p.requests().into_iter().find(|r| r.path == REVOKE).unwrap();
    assert_eq!((rev.form["token"].as_str(), rev.form["token_type_hint"].as_str(), rev.form["client_id"].as_str()), ("ref-secret-1", "refresh_token", "oaiapp_out"));
    assert!(files.text(&id).contains("oaiapp_out") && !files.text(&id).contains("ref-secret") && !files.text(&id).contains("acc-secret"));
    p.sign_in(&accounts, Some(&id), false, "oaiapp_out");
    p.clear_requests();
    for _ in 0..3 { p.queue(REVOKE, Answer::Close); }
    assert_eq!(accounts.sign_out(&id).unwrap(), SignedOut::HereOnly);
    assert_eq!((p.count(REVOKE), clock.sleeps()), (3, vec![Duration::from_secs(1), Duration::from_secs(2)]));
    assert!(!files.text(&id).contains("ref-secret") && !files.text(&id).contains("acc-secret"));
}

#[test]
fn revocation_endpoint_on_another_host_is_ignored() {
    let (clock, p, _, accounts) = env();
    let other = Provider::start(clock);
    let id = p.sign_in(&accounts, None, false, "oaiapp_host").account.id;
    for _ in 0..3 { p.queue("/.well-known/openid-configuration", Answer::Json(200, json!({"revocation_endpoint": format!("{}{REVOKE}", other.address())}))); }
    assert_eq!(accounts.sign_out(&id).unwrap(), SignedOut::HereOnly);
    assert!(other.requests().is_empty());
}

#[test]
fn remove_deletes_file_and_unix_permissions_are_private() {
    let (p, parent) = (Provider::start(FakeClock::new(SystemClock.now())), tempfile::tempdir().unwrap());
    let folder = parent.path().join("chatgpt");
    let accounts = Accounts::new(&folder, p.place());
    let id = p.sign_in(&accounts, None, false, "oaiapp_perm").account.id;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&folder).unwrap().permissions().mode() & 0o777, 0o700);
        for e in std::fs::read_dir(&folder).unwrap() { assert_eq!(e.unwrap().metadata().unwrap().permissions().mode() & 0o777, 0o600); }
    }
    assert_eq!(accounts.remove(&id).unwrap(), SignedOut::Everywhere);
    assert!(!folder.join(format!("{id}.json")).exists() && accounts.list().unwrap().is_empty());
}

#[test]
fn account_from_another_issuer_is_hidden_and_silent() {
    let (clock, p1, files, a1) = env();
    let (p2, wire) = (Provider::start(clock.clone()), FakeWire::default());
    let id = p1.sign_in(&a1, None, false, "oaiapp_iss").account.id;
    let a2 = Accounts::with(p2.place(), Box::new(wire.clone()), Box::new(clock), Box::new(files));
    assert!(a2.list().unwrap().is_empty() && a2.token(&id, None) == Err(Trouble::UnknownAccount));
    assert!(wire.calls().is_empty() && p2.requests().is_empty());
}

#[test]
fn debug_and_trouble_hold_no_token() {
    let (_, p, _, accounts) = env();
    let signed = p.sign_in(&accounts, None, false, "oaiapp_dbg");
    let token = accounts.token(&signed.account.id, None).unwrap();
    let all = [
        Trouble::SignIn, Trouble::PlanOff, Trouble::Declined, Trouble::Stopped, Trouble::TooLate, Trouble::AnotherAccount,
        Trouble::UnknownAccount, Trouble::NotProven("bad"), Trouble::Registration, Trouble::Away, Trouble::Refused(418), Trouble::Computer("disk".into()), Trouble::NoRandom,
    ];
    let text = all.iter().fold(format!("{signed:?} {:?} {:?}", signed.account, Place::openai()), |a, t| format!("{a} {t} {t:?}"));
    assert!(!text.contains(&token) && !text.contains("acc-secret") && !text.contains("ref-secret"));
}

#[test]
fn models_lists_in_order_and_renews_once_on_unauthorized() {
    let (_, p, _, accounts) = env();
    p.cfg(|c| c.models = json!({"models": [
        {"slug": "hidden", "display_name": "Hidden", "visibility": "hide"},
        {"slug": "m-full", "display_name": "Model Full", "visibility": "list", "context_window": 128000, "default_reasoning_level": "medium", "supported_reasoning_levels": [{"effort": "low"}, {"effort": "high"}], "input_modalities": ["text", "image"]},
        {"slug": "m-min", "display_name": " ", "visibility": "list"},
        {"slug": "no-vis", "display_name": "No Vis"}
    ]}));
    let id = p.sign_in(&accounts, None, false, "oaiapp_m").account.id;
    p.clear_requests();
    p.queue("/v1/models", Answer::Json(401, json!({"error": "expired"})));
    assert_eq!(accounts.models(&id).unwrap(), vec![
        PlanModel { id: "m-full".into(), label: "Model Full".into(), context: Some(128000), efforts: Some(vec!["low".into(), "high".into()]), default_effort: "medium".into(), images: Some(true) },
        PlanModel { id: "m-min".into(), label: "m-min".into(), context: None, efforts: None, default_effort: String::new(), images: None },
    ]);
    let reqs = p.requests();
    assert_eq!(reqs.iter().map(|r| r.path.as_str()).collect::<Vec<_>>(), ["/v1/models", TOKEN, "/v1/models"]);
    assert_eq!((reqs[0].headers["authorization"].as_str(), reqs[2].headers["authorization"].as_str()), ("Bearer acc-secret-1", "Bearer acc-secret-2"));
    p.clear_requests();
    for _ in 0..2 { p.queue("/v1/models", Answer::Json(401, json!({}))); }
    assert_eq!(accounts.models(&id).unwrap_err(), Trouble::Refused(401));
    assert_eq!(p.count(TOKEN), 1);
}

#[test]
fn redirect_to_another_port_does_not_send_token() {
    let (clock, p, _, accounts) = env();
    let trap = Provider::start(clock);
    let id = p.sign_in(&accounts, None, false, "oaiapp_302").account.id;
    p.queue("/v1/models", Answer::Redirect(302, format!("{}/v1/models", trap.address())));
    assert_eq!(accounts.models(&id).unwrap_err(), Trouble::Refused(302));
    assert!(trap.requests().is_empty());
}
