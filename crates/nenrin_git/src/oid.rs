//! The hashes that identify objects.

use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};

/// The number of bytes of a SHA-256 hash, the longest hash of Git.
const MAX_LENGTH: usize = 32;
/// The number of bytes of a SHA-1 hash.
const SHA_1_LENGTH: usize = 20;
/// The number of digits of an abbreviated hash.
const SHORT_LENGTH: usize = 8;

/// The hash of a commit, a tree, or a file.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Oid {
    bytes: [u8; MAX_LENGTH],
    length: u8,
}

/// The text is not a complete hash.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the text is not the hash of an object")]
pub struct ParseOidError;

impl Oid {
    /// Returns the first digits, which identify the object in most repositories.
    pub fn short(self) -> String {
        let mut text = self.to_string();
        text.truncate(SHORT_LENGTH);
        text
    }

    /// Returns whether all digits are zero. Git uses this hash for "no object".
    pub fn is_zero(self) -> bool {
        self.bytes == [0; MAX_LENGTH]
    }
}

impl FromStr for Oid {
    type Err = ParseOidError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let digits = text.as_bytes();
        let length = digits.len() / 2;
        if digits.len() % 2 != 0 || ![SHA_1_LENGTH, MAX_LENGTH].contains(&length) {
            return Err(ParseOidError);
        }
        let digit = |byte: u8| char::from(byte).to_digit(16).ok_or(ParseOidError);
        let mut bytes = [0; MAX_LENGTH];
        for (byte, &[high, low]) in bytes.iter_mut().zip(digits.as_chunks().0) {
            // Two hexadecimal digits always fit into a byte.
            *byte = (digit(high)? << 4 | digit(low)?) as u8;
        }
        Ok(Self {
            bytes,
            length: length as u8,
        })
    }
}

impl TryFrom<String> for Oid {
    type Error = ParseOidError;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

impl From<Oid> for String {
    fn from(id: Oid) -> Self {
        id.to_string()
    }
}

impl fmt::Display for Oid {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.bytes[..usize::from(self.length)]
            .iter()
            .try_for_each(|byte| write!(formatter, "{byte:02x}"))
    }
}

impl fmt::Debug for Oid {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Oid({self})")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hash_keeps_its_text() {
        let sha_1 = "0123456789abcdef0123456789abcdef01234567";
        let id: Oid = sha_1.parse().unwrap();
        assert_eq!(id.to_string(), sha_1);
        assert_eq!(id.short(), "01234567");
        assert!(!id.is_zero());
        let sha_256 = "ab".repeat(32);
        assert_eq!(sha_256.parse::<Oid>().unwrap().to_string(), sha_256);
        assert!("0".repeat(40).parse::<Oid>().unwrap().is_zero());
    }

    #[test]
    fn an_incomplete_hash_is_an_error() {
        for text in ["", "0123", "zz", &"g".repeat(40), &"a".repeat(41)] {
            assert_eq!(text.parse::<Oid>(), Err(ParseOidError), "{text}");
        }
    }
}
