//! Sends the setup steps still missing, then checks that nothing is missing any more.

use solana_keypair::Keypair;
use solana_signer::Signer;

use crate::action_log::{ActionEntry, ActionLog};
use crate::chain::sender::TransactionSender;
use crate::chain::SolanaRpc;
use crate::config::SeriesSpec;
use crate::instructions::token::MINT_ACCOUNT_LEN;
use crate::posting_keys::collateral_mint_keypair;
use crate::setup::{
    plan_setup, setup_addresses, setup_instructions, setup_targets, SetupStep, SetupTargets,
};

/// Make sure the collateral, the feeds and the series of `specs` exist for `keeper`.
///
/// Example: `let targets = run_setup(&rpc, &sender, &keeper, &specs, &log)?;`
pub fn run_setup(
    rpc: &dyn SolanaRpc,
    sender: &TransactionSender,
    keeper: &Keypair,
    specs: &[SeriesSpec],
    log: &dyn ActionLog,
) -> Result<SetupTargets, String> {
    let mint = collateral_mint_keypair(keeper);
    let targets = setup_targets(&keeper.pubkey(), &mint.pubkey(), specs);
    let mint_rent = rpc
        .rent_minimum(MINT_ACCOUNT_LEN)
        .map_err(|e| e.to_string())?;
    for step in plan_setup(&targets, &existence(rpc, &targets)?) {
        let signers: Vec<&Keypair> = match step {
            SetupStep::CreateCollateral { mint_missing: true } => vec![&mint],
            _ => vec![],
        };
        let instructions = setup_instructions(&step, &targets, mint_rent);
        let outcome = sender.send(&instructions, &signers, &[keeper.pubkey()]);
        let entry = ActionEntry {
            action: step_name(&step),
            series: String::new(),
            ..Default::default()
        }
        .with_send(&outcome);
        log.record(&entry);
        outcome.map_err(|e| format!("setup step {step:?} failed: {e}"))?;
    }
    check_complete(rpc, &targets)
}

/// Example: `step_name(&SetupStep::RegisterFeed { index: 0 }) == "setup_register_feed"`.
pub fn step_name(step: &SetupStep) -> &'static str {
    match step {
        SetupStep::CreateCollateral { .. } => "setup_collateral",
        SetupStep::RegisterFeed { .. } => "setup_register_feed",
        SetupStep::CreateSeries { .. } => "setup_create_series",
    }
}

fn existence(rpc: &dyn SolanaRpc, targets: &SetupTargets) -> Result<Vec<bool>, String> {
    let accounts = rpc
        .accounts(&setup_addresses(targets))
        .map_err(|e| e.to_string())?;
    Ok(accounts.iter().map(Option::is_some).collect())
}

fn check_complete(rpc: &dyn SolanaRpc, targets: &SetupTargets) -> Result<SetupTargets, String> {
    let remaining = plan_setup(targets, &existence(rpc, targets)?);
    if !remaining.is_empty() {
        return Err(format!(
            "setup sent every step but still misses {remaining:?}, expected none"
        ));
    }
    Ok(targets.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action_log::MemoryLog;
    use crate::chain::fakes::{FakeSolanaRpc, NoWait};
    use crate::chain::ChainAccount;
    use crate::config::parse_series_spec;

    fn exists() -> ChainAccount {
        ChainAccount {
            lamports: 1,
            owner: Default::default(),
            data: vec![],
        }
    }

    #[test]
    fn a_complete_setup_sends_nothing() {
        let (keeper, rpc, log) = (
            Keypair::new(),
            FakeSolanaRpc::default(),
            MemoryLog::default(),
        );
        let specs = [parse_series_spec("BTC/USD:300").unwrap()];
        let targets = setup_targets(
            &keeper.pubkey(),
            &collateral_mint_keypair(&keeper).pubkey(),
            &specs,
        );
        for address in setup_addresses(&targets) {
            rpc.put(address, exists());
        }
        let sender = TransactionSender::new(&rpc, &NoWait, &keeper);
        assert_eq!(run_setup(&rpc, &sender, &keeper, &specs, &log), Ok(targets));
        assert!(rpc.sent().is_empty());
    }

    #[test]
    fn steps_that_do_not_create_their_accounts_are_reported() {
        let (keeper, rpc, log) = (
            Keypair::new(),
            FakeSolanaRpc::default(),
            MemoryLog::default(),
        );
        let specs = [parse_series_spec("BTC/USD:300").unwrap()];
        let sender = TransactionSender::new(&rpc, &NoWait, &keeper);
        // The fake records sends but creates no accounts, so the final check fails.
        let error = run_setup(&rpc, &sender, &keeper, &specs, &log).unwrap_err();
        assert!(error.contains("still misses"), "{error}");
        assert_eq!(rpc.sent().len(), 5, "collateral, three feeds, one series");
        let mint = collateral_mint_keypair(&keeper).pubkey();
        assert!(
            rpc.sent()[0].message.account_keys[..2].contains(&mint),
            "the mint signs its creation"
        );
    }

    #[test]
    fn a_refused_step_stops_the_setup() {
        let (keeper, rpc, log) = (
            Keypair::new(),
            FakeSolanaRpc::default(),
            MemoryLog::default(),
        );
        rpc.refuse_next_send("insufficient funds");
        let sender = TransactionSender::new(&rpc, &NoWait, &keeper);
        let specs = [parse_series_spec("BTC/USD:300").unwrap()];
        let error = run_setup(&rpc, &sender, &keeper, &specs, &log).unwrap_err();
        assert!(
            error.contains("CreateCollateral") && error.contains("insufficient funds"),
            "{error}"
        );
        assert_eq!(log.entries.borrow()[0].status, "failed");
    }
}
