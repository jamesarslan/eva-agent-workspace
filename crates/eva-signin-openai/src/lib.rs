//! "Sign in with ChatGPT", as OpenAI publishes it for open-source apps that run on a person's own
//! computer (developers.openai.com/siwc/token-sharing-open-source).
//!
//! Eva registers under her own name, in the browser of the person, and gets a token of her own for
//! the models of the ChatGPT plan. It is not the sign-in of Codex or of any other program, and Eva
//! never reads those. The token lies in one private file for each account, goes to OpenAI alone,
//! and ends when the person signs out.
#![forbid(unsafe_code)]

mod accounts;
mod browser;
mod files;
mod id_token;
mod models;
mod place;
mod sign_in;
mod trouble;
mod web;

pub use accounts::{ready, Account, Accounts, SignedOut};
pub use files::{Files, Folder, Held};
pub use models::PlanModel;
pub use place::Place;
pub use sign_in::{ReturnLink, Signed, Waiting};
pub use trouble::Trouble;
pub use web::{Clock, Said, SystemClock, Web, Wire};

/// The folder below Eva's data folder that holds the sign-ins. Nothing that leaves this computer
/// may take it along: no backup, no package, no export.
pub const FOLDER: &str = "chatgpt";
/// Where a person sees and limits what Eva uses of the plan.
pub const MANAGE_USAGE: &str = "https://chatgpt.com/settings/usage";
/// What the button says that begins the sign-in.
pub const CONTINUE: &str = "Continue with ChatGPT";
/// What stands beside a model that answers in this way.
pub const USING_PLAN: &str = "Using ChatGPT plan";
/// Said once, after the first sign-in.
pub const WELCOME: &str = "You're using your ChatGPT plan. What Eva Native asks these models counts towards your plan. See and limit it in ChatGPT's settings, under Usage.";

/// Eva's name at OpenAI, the same on every computer.
const NAME: &str = "Eva";
/// The permission to use the plan. The others are for the sign-in itself and for renewing it.
const PLAN: &str = "chatgpt.tokens.use.direct";
const SCOPES: &str = "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";

fn lock<T>(what: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    what.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 256 random bits as text.
fn random() -> Result<String, Trouble> {
    let bytes: [u8; 32] = random_bytes()?;
    Ok(encoded(&bytes))
}

fn random_bytes<const N: usize>() -> Result<[u8; N], Trouble>
where
    [u8; N]: ring::rand::RandomlyConstructable,
{
    ring::rand::generate(&ring::rand::SystemRandom::new()).map(|made| made.expose()).map_err(|_| Trouble::NoRandom)
}

fn encoded(bytes: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

fn sha256(text: &str) -> ring::digest::Digest {
    ring::digest::digest(&ring::digest::SHA256, text.as_bytes())
}
