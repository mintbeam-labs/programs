//! The real Pyth receiver (`rec5EK…`) inside LiteSVM: its binary and the Wormhole
//! receiver's, dumped read-only from mainnet-beta, plus the three mainnet accounts
//! they read (receiver config, treasury 0, guardian set 1). The instruction builders
//! for `post_update`, `post_update_atomic` and `reclaim_rent` are shared with the
//! keeper and re-exported here.

use pyth_solana_receiver_sdk::pda::{get_config_address, get_treasury_address};

pub use mintbeam_keeper::instructions::pyth_receiver::*;

use crate::account_dumps::{load_account_dump, pyth_account_dump_path};
use crate::env::TestEnv;
use crate::fixtures::fixture_program_path;

/// Error numbers the deployed binaries return (read from their logs in LiteSVM).
pub const WORMHOLE_NO_QUORUM: u32 = 6515;
pub const WORMHOLE_INVALID_SIGNATURE: u32 = 10224;
pub const WORMHOLE_INVALID_GUARDIAN_KEY_RECOVERY: u32 = 7800;
pub const RECEIVER_INVALID_PRICE_UPDATE: u32 = 6002;

/// Load both real programs and the three mainnet accounts into `env`.
///
/// Example: `let mut env = TestEnv::new(); install_pyth_receiver(&mut env);`
pub fn install_pyth_receiver(env: &mut TestEnv) {
    env.add_program_file(
        pyth_solana_receiver_sdk::ID,
        fixture_program_path("pyth_solana_receiver"),
    );
    env.add_program_file(
        WORMHOLE_RECEIVER_ID,
        fixture_program_path("wormhole_receiver"),
    );
    for address in [
        get_config_address(),
        get_treasury_address(TREASURY_ID),
        GUARDIAN_SET_1,
    ] {
        let (dumped, account) = load_account_dump(&pyth_account_dump_path(&address));
        assert_eq!(dumped, address, "dump file of {address} holds {dumped}");
        env.svm
            .set_account(dumped, account)
            .expect("install mainnet account");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dumped_config_names_this_wormhole_receiver() {
        use anchor_lang::AccountDeserialize;
        let (_, account) = load_account_dump(&pyth_account_dump_path(&get_config_address()));
        let config =
            pyth_solana_receiver_sdk::config::Config::try_deserialize(&mut account.data.as_slice())
                .unwrap();
        assert_eq!(config.wormhole, WORMHOLE_RECEIVER_ID);
        assert_eq!(
            (
                config.single_update_fee_in_lamports,
                config.minimum_signatures
            ),
            (0, 3)
        );
    }
}
