mod provider;

use eva_signin_openai::Trouble;
use provider::{b64_json, env, jwk, query, run_browser, sign_hs256_with_pub, sign_rs256, Answer, Provider, FULL_SCOPE, KEY_DER, OTHER_KEY_DER};
use serde_json::{json, Value};

fn attack(make_token: impl FnOnce(&Provider, &str, &str) -> String) {
    let (_, p, files, accounts) = env();
    let w = accounts.begin(None, false).unwrap();
    let nonce = query(w.address())["nonce"].clone();
    let id_token = make_token(&p, "oaiapp_atk", &nonce);
    p.queue("/api/accounts/oauth/token", Answer::Json(200, json!({"access_token": "acc-atk", "refresh_token": "ref-atk", "expires_in": 3600, "scope": FULL_SCOPE, "id_token": id_token})));
    assert!(matches!(run_browser(w, "oaiapp_atk", &[]).0, Err(Trouble::NotProven(_))));
    assert!(accounts.list().unwrap().is_empty() && files.files().keys().all(|k| k == "host"));
}

fn rs256(p: &Provider, client: &str, nonce: &str, edit: impl FnOnce(&mut Value)) -> String {
    let mut c = p.claims(client, nonce);
    edit(&mut c);
    sign_rs256(&json!({"alg": "RS256", "kid": "k1"}), &c, KEY_DER)
}

#[test]
fn id_token_with_alg_none_is_rejected() {
    attack(|p, c, n| format!("{}.{}.", b64_json(&json!({"alg": "none"})), b64_json(&p.claims(c, n))));
}
#[test]
fn id_token_with_hs256_public_key_is_rejected() {
    attack(|p, c, n| sign_hs256_with_pub(&json!({"alg": "HS256", "kid": "k1"}), &p.claims(c, n)));
}
#[test]
fn id_token_with_unknown_kid_is_rejected() {
    attack(|p, c, n| sign_rs256(&json!({"alg": "RS256", "kid": "unknown"}), &p.claims(c, n), KEY_DER));
}
#[test]
fn id_token_signed_with_other_key_is_rejected() {
    attack(|p, c, n| sign_rs256(&json!({"alg": "RS256", "kid": "k1"}), &p.claims(c, n), OTHER_KEY_DER));
}
#[test]
fn id_token_with_changed_payload_is_rejected() {
    attack(|p, c, n| {
        let tok = sign_rs256(&json!({"alg": "RS256", "kid": "k1"}), &p.claims(c, n), KEY_DER);
        let parts: Vec<&str> = tok.split('.').collect();
        let mut tampered = p.claims(c, n);
        tampered["sub"] = json!("user-evil");
        format!("{}.{}.{}", parts[0], b64_json(&tampered), parts[2])
    });
}
#[test]
fn id_token_with_wrong_issuer_audience_or_nonce_is_rejected() {
    attack(|p, c, n| rs256(p, c, n, |v| v["iss"] = json!("https://example.com")));
    attack(|p, c, n| rs256(p, c, n, |v| v["aud"] = json!("oaiapp_other")));
    attack(|p, c, n| rs256(p, c, n, |v| v["nonce"] = json!("other-nonce")));
}
#[test]
fn id_token_with_bad_exp_or_future_nbf_is_rejected() {
    attack(|p, c, n| rs256(p, c, n, |v| { v.as_object_mut().unwrap().remove("exp"); }));
    attack(|p, c, n| rs256(p, c, n, |v| v["exp"] = json!("1700003600")));
    attack(|p, c, n| rs256(p, c, n, |v| v["exp"] = json!(1_700_000_000 - 120)));
    attack(|p, c, n| rs256(p, c, n, |v| v["nbf"] = json!(1_700_000_000 + 120)));
}
#[test]
fn id_token_with_duplicate_kid_in_jwks_is_rejected() {
    attack(|p, c, n| {
        p.cfg(|cfg| cfg.jwks = Some(json!({"keys": [jwk("k1", KEY_DER), jwk("k1", OTHER_KEY_DER)]})));
        sign_rs256(&json!({"alg": "RS256", "kid": "k1"}), &p.claims(c, n), KEY_DER)
    });
}
