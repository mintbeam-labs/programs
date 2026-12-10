//! The deployed `mintbeam_feeds` as the upgradeable loader records it: that it exists at
//! this build's id, and who may upgrade it (read from its programdata account).

use anchor_lang::prelude::{pubkey, Pubkey};

use crate::chain::{ChainAccount, SolanaRpc};

/// The upgradeable BPF loader (v3), owner of both accounts of a deployed program.
pub const UPGRADEABLE_LOADER: Pubkey = pubkey!("BPFLoaderUpgradeab1e11111111111111111111111");
/// `UpgradeableLoaderState::Program` and `::ProgramData` tags (u32 little-endian).
const PROGRAM_TAG: u32 = 2;
const PROGRAMDATA_TAG: u32 = 3;
/// Program account: tag, then the programdata address.
const PROGRAMDATA_ADDRESS_AT: usize = 4;
/// Programdata account: tag, slot (u64), then `Option<Pubkey>` (one tag byte, 32 bytes).
const AUTHORITY_OPTION_AT: usize = 12;

/// The upgrade authority of the Feeds program at `mintbeam_feeds::ID`; `None` when it was
/// made immutable. Refuses a missing program or one the upgradeable loader does not own.
///
/// Example: `feeds_upgrade_authority(&rpc)? == Some(owner_authority)`.
pub fn feeds_upgrade_authority(rpc: &dyn SolanaRpc) -> Result<Option<Pubkey>, String> {
    let id = mintbeam_feeds::ID;
    let program = loader_account(rpc, &id, PROGRAM_TAG, "program")?;
    let programdata = key_at(&program.data, PROGRAMDATA_ADDRESS_AT)
        .ok_or_else(|| format!("program {id} has {} bytes, expected 36", program.data.len()))?;
    let data = loader_account(rpc, &programdata, PROGRAMDATA_TAG, "programdata")?.data;
    authority_of(&data)
        .ok_or_else(|| format!("programdata {programdata} is truncated, expected 45+ bytes"))
}

fn loader_account(
    rpc: &dyn SolanaRpc,
    address: &Pubkey,
    tag: u32,
    role: &str,
) -> Result<ChainAccount, String> {
    let found = rpc.accounts(&[*address]).map_err(|e| e.to_string())?;
    let Some(Some(account)) = found.into_iter().next() else {
        return Err(format!(
            "{role} {address} not found, expected Feeds deployed (scripts/deploy-mainnet.sh)"
        ));
    };
    let actual = account
        .data
        .get(..4)
        .map(|b| u32::from_le_bytes(b.try_into().expect("4 bytes")));
    if account.owner != UPGRADEABLE_LOADER || actual != Some(tag) {
        return Err(format!(
            "{role} {address} owner={} tag={actual:?}, expected {UPGRADEABLE_LOADER} tag {tag}",
            account.owner
        ));
    }
    Ok(account)
}

fn key_at(data: &[u8], offset: usize) -> Option<Pubkey> {
    let bytes: [u8; 32] = data.get(offset..offset + 32)?.try_into().ok()?;
    Some(Pubkey::new_from_array(bytes))
}

/// `Some(authority)` or `Some(None)` for an immutable program; `None` for short data.
fn authority_of(programdata: &[u8]) -> Option<Option<Pubkey>> {
    match programdata.get(AUTHORITY_OPTION_AT)? {
        0 => Some(None),
        _ => key_at(programdata, AUTHORITY_OPTION_AT + 1).map(Some),
    }
}

/// Loader accounts as a deployed Feeds has them, for tests of commands that check it.
#[cfg(test)]
pub mod test_support {
    use super::*;
    use crate::chain::fakes::FakeSolanaRpc;

    /// An account of the upgradeable loader with `tag` followed by `rest`.
    pub fn loader(tag: u32, rest: &[u8]) -> ChainAccount {
        let mut data = tag.to_le_bytes().to_vec();
        data.extend_from_slice(rest);
        ChainAccount {
            lamports: 1,
            owner: UPGRADEABLE_LOADER,
            data,
        }
    }

    /// Feeds deployed at `mintbeam_feeds::ID` under `authority` (`None`: immutable).
    pub fn deployed(rpc: &FakeSolanaRpc, authority: Option<Pubkey>) {
        let programdata = Pubkey::new_unique();
        rpc.put(
            mintbeam_feeds::ID,
            loader(PROGRAM_TAG, programdata.as_ref()),
        );
        let mut header = 7u64.to_le_bytes().to_vec();
        match authority {
            Some(key) => header.extend([&[1u8][..], key.as_ref()].concat()),
            None => header.push(0),
        }
        header.extend([0u8; 64]);
        rpc.put(programdata, loader(PROGRAMDATA_TAG, &header));
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;
    use crate::chain::fakes::FakeSolanaRpc;

    #[test]
    fn the_authority_is_read_from_the_programdata_account() {
        let rpc = FakeSolanaRpc::default();
        let authority = Pubkey::new_unique();
        deployed(&rpc, Some(authority));
        assert_eq!(feeds_upgrade_authority(&rpc), Ok(Some(authority)));
        let frozen = FakeSolanaRpc::default();
        deployed(&frozen, None);
        assert_eq!(feeds_upgrade_authority(&frozen), Ok(None));
    }

    #[test]
    fn a_missing_or_foreign_program_is_refused() {
        let rpc = FakeSolanaRpc::default();
        assert!(feeds_upgrade_authority(&rpc)
            .unwrap_err()
            .contains("not found"));
        let mut foreign = loader(PROGRAM_TAG, &[0; 32]);
        foreign.owner = Pubkey::new_unique();
        rpc.put(mintbeam_feeds::ID, foreign);
        let refused = feeds_upgrade_authority(&rpc).unwrap_err();
        assert!(
            refused.contains(&UPGRADEABLE_LOADER.to_string()),
            "{refused}"
        );
    }
}
