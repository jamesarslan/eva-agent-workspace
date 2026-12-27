//! What an app writes when it says no to its key. A server often lists its tools without looking at
//! the key, so the first real call is what shows it.

/// What servers write when a key is wrong, out of date or missing.
const SAID: &[&str] = &[
    "api key is invalid", "invalid api key", "invalid_api_key", "invalid api_key", "api key not valid", "incorrect api key",
    "api key is not valid", "api key has expired", "api key expired", "invalid apikey", "token_invalid", "invalid token",
    "invalid_token", "token is invalid", "invalid access token", "token has expired", "token expired", "invalid key",
    "invalid credentials", "bad credentials", "invalid_auth", "unauthorized", "unauthenticated", "authentication failed",
];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum No {
    /// The key is wrong, out of date or missing.
    Key,
    /// 403: the key may be wrong, or it may not cover this.
    Maybe,
}

/// What an error says about the key. A refusal without a word about it (such as 422) can have any reason.
pub fn about_the_key(error: &str) -> Option<No> {
    let low = error.to_lowercase().replace('"', "");
    let words: Vec<&str> = low.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let answered = |code: &str| {
        words.iter().enumerate().any(|(i, word)| *word == code && (i == 0 || matches!(words[i - 1], "http" | "status" | "code" | "error")))
    };
    if answered("401") || SAID.iter().any(|words| low.contains(words)) {
        return Some(No::Key);
    }
    answered("403").then_some(No::Maybe)
}

#[cfg(test)]
mod tests {
    use super::{about_the_key, No};

    #[test]
    fn only_an_error_about_the_key_counts() {
        for refused in [
            "422 \n{\n \"error\": {\"detail\": \"The provided API key is invalid.\", \"code\": \"SUBSCRIPTION_TOKEN_INVALID\"}}",
            "HTTP 401 from the server", "Request failed with status code 401", "{\"error\":\"invalid_api_key\"}",
            "Unauthorized: check your token", "Bad credentials",
        ] {
            assert_eq!(about_the_key(refused), Some(No::Key), "{refused}");
        }
        for maybe in ["403 Forbidden", "Request failed with status code 403", "HTTP 403: this plan has no news search"] {
            assert_eq!(about_the_key(maybe), Some(No::Maybe), "{maybe}");
        }
        for other in [
            "422 Unprocessable: query is too long", "Rate limit reached", "The page has 401 rows and more was asked for than it can give to you right now in this one call",
            "Unknown key: count", "The primary key is missing",
        ] {
            assert_eq!(about_the_key(other), None, "{other}");
        }
    }
}
