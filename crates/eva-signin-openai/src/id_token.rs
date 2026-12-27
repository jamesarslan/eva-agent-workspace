//! Checks the ID token, which says who signed in. The signature is checked by `ring`; this file
//! only takes the token apart and compares what stands in it.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use ring::signature::{RsaPublicKeyComponents, RSA_PKCS1_2048_8192_SHA256};
use serde_json::Value;

use crate::Trouble;

/// How far the clock of this computer may be wrong.
const LEEWAY: u64 = 60;

/// What the token has to say.
pub(crate) struct Wanted<'a> {
    pub issuer: &'a str,
    pub client: &'a str,
    pub nonce: &'a str,
    pub now: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Person {
    pub subject: String,
    pub email: String,
}

/// Who signed in. `keys` are the ones that the issuer publishes, never any that the token names.
pub(crate) fn checked(token: &str, keys: &Value, wanted: &Wanted) -> Result<Person, Trouble> {
    let not = |what| Trouble::NotProven(what);
    let broken = || not("OpenAI's answer about the account could not be read");
    let (signed, signature) = token.rsplit_once('.').ok_or_else(broken)?;
    let (head, claims) = signed.split_once('.').ok_or_else(broken)?;
    let head = part(head).ok_or_else(broken)?;
    if head["alg"] != "RS256" || head.get("crit").is_some() {
        return Err(not("the answer about the account is signed in a way that Eva does not accept"));
    }
    let key = key(keys, head["kid"].as_str().unwrap_or_default()).ok_or_else(|| not("the key for the answer about the account is not among OpenAI's"))?;
    let signature = URL_SAFE_NO_PAD.decode(signature).map_err(|_| broken())?;
    let key = RsaPublicKeyComponents { n: &key.0, e: &key.1 };
    if key.verify(&RSA_PKCS1_2048_8192_SHA256, signed.as_bytes(), &signature).is_err() {
        return Err(not("the signature of the answer about the account is wrong"));
    }
    let claims = part(claims).ok_or_else(broken)?;
    if claims["iss"] != wanted.issuer {
        return Err(not("the answer about the account does not come from OpenAI"));
    }
    if !is_for(&claims, wanted.client) {
        return Err(not("the answer about the account is for another app"));
    }
    if claims["nonce"] != wanted.nonce {
        return Err(not("the answer about the account belongs to another sign-in"));
    }
    // A time that is missing or is not a number counts as wrong.
    let ends = claims["exp"].as_u64().is_some_and(|end| end + LEEWAY > wanted.now);
    let begun = ["iat", "nbf"].iter().all(|name| claims.get(*name).is_none_or(|at| at.as_u64().is_some_and(|at| at <= wanted.now + LEEWAY)));
    if !ends || !begun {
        return Err(not("the answer about the account is not valid now. Check the clock of this computer"));
    }
    let subject = claims["sub"].as_str().filter(|sub| !sub.is_empty()).ok_or_else(broken)?;
    Ok(Person { subject: subject.into(), email: claims["email"].as_str().unwrap_or_default().into() })
}

fn is_for(claims: &Value, client: &str) -> bool {
    match &claims["aud"] {
        Value::String(one) => one == client,
        // With several it also has to say that this app asked.
        Value::Array(all) => all.iter().any(|one| one == client) && (all.len() == 1 || claims["azp"] == client),
        _ => false,
    }
}

fn part(text: &str) -> Option<Value> {
    let value: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(text).ok()?).ok()?;
    value.is_object().then_some(value)
}

/// The one RSA key for signatures that has this name.
fn key(keys: &Value, name: &str) -> Option<(Vec<u8>, Vec<u8>)> {
    let says = |key: &Value, field: &str, value: &str| key.get(field).is_none_or(|own| own == value);
    let mut fitting = keys["keys"].as_array()?.iter().filter(|key| {
        !name.is_empty() && key["kid"] == name && key["kty"] == "RSA" && says(key, "alg", "RS256") && says(key, "use", "sig")
    });
    let key = fitting.next()?;
    if fitting.next().is_some() {
        return None;
    }
    let number = |field: &str| URL_SAFE_NO_PAD.decode(key[field].as_str()?).ok();
    Some((number("n")?, number("e")?))
}
