//! Text that many copies of a message share.

use std::fmt;
use std::ops::{Deref, DerefMut};
use std::sync::Arc;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// The words of a message. A step copies the whole conversation several times to change a few lines
/// of it, and holds the copies while the model works. The words are in memory once: a clone shares
/// them, and only a copy that is changed gets words of its own.
#[derive(Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Text(Arc<String>);

impl Text {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The words as a string of its own, without a copy when nobody shares them.
    pub fn into_string(self) -> String {
        Arc::try_unwrap(self.0).unwrap_or_else(|shared| shared.as_ref().clone())
    }
}

impl Deref for Text {
    type Target = String;

    fn deref(&self) -> &String {
        &self.0
    }
}

impl DerefMut for Text {
    fn deref_mut(&mut self) -> &mut String {
        Arc::make_mut(&mut self.0)
    }
}

impl From<String> for Text {
    fn from(mut text: String) -> Self {
        // A message stays for the whole conversation, with nothing added to it.
        text.shrink_to_fit();
        Self(Arc::new(text))
    }
}

impl From<&str> for Text {
    fn from(text: &str) -> Self {
        text.to_owned().into()
    }
}

impl From<&String> for Text {
    fn from(text: &String) -> Self {
        text.as_str().into()
    }
}

impl From<Text> for String {
    fn from(text: Text) -> Self {
        text.into_string()
    }
}

impl From<&Text> for String {
    fn from(text: &Text) -> Self {
        text.as_str().to_owned()
    }
}

impl AsRef<str> for Text {
    fn as_ref(&self) -> &str {
        self
    }
}

impl PartialEq<str> for Text {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for Text {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl PartialEq<String> for Text {
    fn eq(&self, other: &String) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<Text> for String {
    fn eq(&self, other: &Text) -> bool {
        self == other.as_str()
    }
}

impl fmt::Debug for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), f)
    }
}

impl fmt::Display for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self)
    }
}

impl Serialize for Text {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        to.serialize_str(self)
    }
}

impl<'de> Deserialize<'de> for Text {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        String::deserialize(from).map(Self::from)
    }
}

#[cfg(test)]
mod tests {
    use crate::message::Message;

    #[test]
    fn copies_share_their_words_until_one_is_changed() {
        let message = Message::tool_result("1", "read_file", "a long file", false);
        let mut copy = message.clone();
        let words = |message: &Message| match message {
            Message::Tool { content, .. } => content.as_ptr(),
            _ => unreachable!(),
        };
        assert_eq!(words(&message), words(&copy));
        if let Message::Tool { content, .. } = &mut copy {
            content.push_str(", and more");
        }
        assert_ne!(words(&message), words(&copy));
        assert_eq!(serde_json::to_value(&message).unwrap()["content"], "a long file");
        assert_eq!(serde_json::to_value(&copy).unwrap()["content"], "a long file, and more");
        assert_eq!(serde_json::from_value::<Message>(serde_json::to_value(&copy).unwrap()).unwrap(), copy);
    }
}
