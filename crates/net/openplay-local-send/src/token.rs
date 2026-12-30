//! The token: the secret a helper program must have. It is kept in a file of
//! its own, readable by its owner only, and never crosses the socket.

use std::fmt;
use std::io::{self, Read};
use std::path::Path;

use openplay_crypto::pairing::{random_hex, write_private};
use thiserror::Error;

/// Length of a token, in hex digits.
const TOKEN_DIGITS: usize = 64;

/// 32 random bytes in hex.
#[derive(Clone, PartialEq, Eq)]
pub struct Token(String);

// By hand: it is a secret.
impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(..)")
    }
}

/// Why there is no usable token. Never holds what was in the file.
#[derive(Debug, Error)]
pub enum TokenError {
    #[error("the token file does not hold a token")]
    Malformed,
    #[error("the token file could not be read")]
    Io(#[from] io::Error),
}

/// Whether `text` is exactly 64 hex digits, as a token and a nonce are.
pub(crate) fn is_hex_64(text: &str) -> bool {
    text.len() == TOKEN_DIGITS && text.bytes().all(|b| b.is_ascii_hexdigit())
}

impl Token {
    /// A new random token.
    pub fn generate() -> Self {
        Self(random_hex())
    }

    /// Reads a token a person pasted or a file holds: exactly 64 hex digits
    /// and nothing around them.
    pub fn parse(text: &str) -> Option<Self> {
        is_hex_64(text).then(|| Self(text.to_ascii_lowercase()))
    }

    /// The token in the file at `path`, or `None` if there is no file.
    /// Anything in it but one token is an error, never a weaker token.
    pub fn load(path: &Path) -> Result<Option<Self>, TokenError> {
        let file = match std::fs::File::open(path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let mut bytes = Vec::new();
        // One more than a token: enough to see that the file is too long.
        file.take(TOKEN_DIGITS as u64 + 1).read_to_end(&mut bytes)?;
        std::str::from_utf8(&bytes)
            .ok()
            .and_then(Self::parse)
            .map(Some)
            .ok_or(TokenError::Malformed)
    }

    /// Writes the token to `path`, in place of an older one.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        write_private(path, self.0.as_bytes())
    }

    /// The digits, to show or copy when the person asks, and for the proofs.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_exactly_64_hex_digits_are_a_token() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("local-send-token");
        assert!(Token::load(&path).unwrap().is_none());
        let good = Token::generate();
        for bad in [
            String::new(),
            "a".repeat(63),
            "a".repeat(65),
            "g".repeat(64),
            " ".repeat(64),
            format!("{}\n", good.expose()),
            "é".repeat(32),
        ] {
            std::fs::write(&path, &bad).unwrap();
            assert!(
                matches!(Token::load(&path), Err(TokenError::Malformed)),
                "{} bytes",
                bad.len()
            );
        }
        std::fs::write(&path, [0xff; 64]).unwrap();
        assert!(Token::load(&path).is_err());

        good.save(&path).unwrap();
        assert_eq!(Token::load(&path).unwrap(), Some(good.clone()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert_ne!(good, Token::generate());
        assert_eq!(format!("{good:?}"), "Token(..)");
    }
}
