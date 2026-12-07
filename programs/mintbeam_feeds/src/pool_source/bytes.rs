//! Bounds-checked little-endian fields. Missing optional trailing fields mean zero,
//! but partially present fields fail rather than silently changing the price.
use crate::{errors::FeedsError, guard::ensure};
use anchor_lang::prelude::*;

/// Read a fixed field. Example: `field::<8>(bytes, 8)?`.
pub fn field<const N: usize>(bytes: &[u8], offset: usize) -> Result<[u8; N]> {
    bytes
        .get(offset..offset.saturating_add(N))
        .and_then(|part| part.try_into().ok())
        .ok_or_else(|| {
            crate::guard::log_rejection(&format!(
                "length={} offset={offset}, expected {N} field bytes",
                bytes.len()
            ));
            error!(FeedsError::UndecodableSource)
        })
}

/// Read a pubkey field. Example: `key(bytes, 43)?`.
pub fn key(bytes: &[u8], offset: usize) -> Result<Pubkey> {
    let raw: [u8; 32] = field(bytes, offset)?;
    Ok(Pubkey::new_from_array(raw))
}

/// Read a reserve. Example: `amount(bytes, 8)?`.
pub fn amount(bytes: &[u8], offset: usize) -> Result<u64> {
    let raw: [u8; 8] = field(bytes, offset)?;
    Ok(u64::from_le_bytes(raw))
}

/// Read a field appended by an upgrade. Example: `optional::<16>(bytes, 245)?`.
pub fn optional<const N: usize>(bytes: &[u8], offset: usize) -> Result<[u8; N]> {
    if bytes.len() <= offset {
        return Ok([0; N]);
    }
    field(bytes, offset)
}

/// Distinguish accounts of the same program. Example: `discriminator(bytes, EXPECTED)?`.
pub fn discriminator(bytes: &[u8], expected: [u8; 8]) -> Result<()> {
    let actual: [u8; 8] = field(bytes, 0)?;
    ensure(actual == expected, FeedsError::UndecodableSource, || {
        format!("discriminator={actual:?}, expected {expected:?}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fields_are_bounded_and_optional_only_when_absent() {
        assert_eq!(amount(&[3; 8], 0).unwrap(), u64::from_le_bytes([3; 8]));
        assert_eq!(key(&[4; 32], 0).unwrap(), Pubkey::new_from_array([4; 32]));
        assert!(field::<8>(&[0; 7], 0).is_err());
        assert_eq!(optional::<8>(&[], 0).unwrap(), [0; 8]);
        assert!(optional::<8>(&[0], 0).is_err());
        assert!(discriminator(&[1; 8], [2; 8]).is_err());
        assert!(discriminator(&[1; 8], [1; 8]).is_ok());
    }
}
