//! Failing with context. Error messages should carry the offending value and the
//! expected shape; Anchor error codes are static, so the detail is written
//! to the program log right before the error is returned.

use anchor_lang::prelude::*;

/// Return `error`, after logging `detail()`, when `condition` is false.
///
/// Example:
/// `ensure(price > 0, FeedsError::NonPositivePrice, || format!("price={price}, expected > 0"))?;`
pub fn ensure<E>(condition: bool, error: E, detail: impl FnOnce() -> String) -> Result<()>
where
    E: Into<anchor_lang::error::Error> + core::fmt::Display,
{
    if condition {
        return Ok(());
    }
    log_rejection(&format!("{}: {}", error, detail()));
    Err(error.into())
}

/// Structured diagnostics; host tools reserve stdout for their one JSON result.
/// Example: `log_rejection("reserve=0, expected > 0")`.
pub fn log_rejection(detail: &str) {
    #[cfg(target_os = "solana")]
    msg!("{{\"rejected\":{:?}}}", detail);
    #[cfg(not(target_os = "solana"))]
    eprintln!("{{\"rejected\":{:?}}}", detail);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::errors::FeedsError;

    #[test]
    fn ensure_passes_when_condition_holds() {
        assert!(ensure(true, FeedsError::NonPositivePrice, || "unused".into()).is_ok());
    }

    #[test]
    fn ensure_returns_the_given_error_when_condition_fails() {
        let result = ensure(false, FeedsError::NonPositivePrice, || "price=0".into());
        assert_eq!(result.unwrap_err(), FeedsError::NonPositivePrice.into());
    }
}
