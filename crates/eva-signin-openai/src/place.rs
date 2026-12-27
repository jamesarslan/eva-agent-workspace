//! Where the sign-in and the models are.

/// The addresses of OpenAI. They are fixed: nothing on the computer can send a token elsewhere.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    /// Stands in every saved sign-in too, and one that came from elsewhere is not used here.
    pub(crate) issuer: String,
    pub(crate) authorize: String,
    pub(crate) token: String,
    pub(crate) keys: String,
    pub(crate) about: String,
    api: String,
}

impl Place {
    pub fn openai() -> Self {
        Self::of("https://auth.openai.com", "https://api.openai.com/v1")
    }

    /// A made-up provider on this computer, for tests. `None` for any other address.
    pub fn made_up(address: &str) -> Option<Self> {
        let port = address.strip_prefix("http://127.0.0.1:")?;
        port.parse::<u16>().ok()?;
        Some(Self::of(address, &format!("{address}/v1")))
    }

    fn of(issuer: &str, api: &str) -> Self {
        Self {
            issuer: issuer.into(),
            authorize: format!("{issuer}/api/accounts/authorize"),
            token: format!("{issuer}/api/accounts/oauth/token"),
            keys: format!("{issuer}/.well-known/jwks.json"),
            about: format!("{issuer}/.well-known/openid-configuration"),
            api: api.into(),
        }
    }

    /// The address of the models, and what the token is for.
    pub fn api(&self) -> &str {
        &self.api
    }
}
