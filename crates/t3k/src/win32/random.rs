//! Random bytes of the system, for what must not be guessed.

use windows::Win32::Security::Cryptography::ProcessPrng;

use t3k_core::alerts::{TOKEN_BYTES, Token};
use t3k_core::transfer::far::Nonce;

/// A new secret from the generator of the system; `None` if it gives none,
/// which it is documented not to do.
pub fn token() -> Option<Token> {
    let mut bytes = [0u8; TOKEN_BYTES];
    // SAFETY: the call writes exactly the slice, and keeps nothing of it.
    let filled = unsafe { ProcessPrng(&mut bytes) };
    filled.as_bool().then(|| Token::from_random(bytes))
}

/// What tells the replies of one send from all other output; `None` as for
/// [`token`].
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the application does not send files yet")
)]
pub fn nonce() -> Option<Nonce> {
    let mut bytes = [0u8; 6];
    // SAFETY: the call writes exactly the slice, and keeps nothing of it.
    let filled = unsafe { ProcessPrng(&mut bytes) };
    filled.as_bool().then_some(Nonce(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_token_is_new() {
        let (first, second) = (token().expect("a token"), token().expect("a token"));
        assert_eq!(first.as_str().len(), 2 * TOKEN_BYTES);
        assert!(first != second);
    }

    #[test]
    fn every_nonce_is_new() {
        assert_ne!(nonce().expect("a nonce"), nonce().expect("a nonce"));
    }
}
