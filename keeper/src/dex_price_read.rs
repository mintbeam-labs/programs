//! `read-dex`: simulate `read_price` with exactly the accounts of a `dex_feeds` entry, so
//! nothing is signed or sent, and describe the result as the JSON a client reproduces.

use anchor_lang::{prelude::Pubkey, AnchorDeserialize, Space};
use mintbeam_feeds::ObservedPrice;
use serde_json::{json, Value};
use solana_message::Message;
use solana_transaction::Transaction;

use crate::chain::{Simulation, SolanaRpc};
use crate::dex_deployment::{DexFeedEntry, DexReadKeys};
use crate::instructions::dex_feeds::read_dex_ix;
use crate::pool_output::{decimal_text, major_price, pool_price, price_json, UNIT_PRICE};
use crate::pool_snapshot::{fetch_pool, FoundPool};

/// Simulated read of `entry`, paid (never charged) by the existing account `fee_payer`.
///
/// Example: `read_dex_feed(&rpc, &entry, &keeper)?["usd_price"]`.
pub fn read_dex_feed(
    rpc: &dyn SolanaRpc,
    entry: &DexFeedEntry,
    fee_payer: &Pubkey,
) -> Result<Value, String> {
    let keys: DexReadKeys = entry.read_keys()?;
    let simulation = simulate_read(rpc, &keys, fee_payer)?;
    let onchain = observed_from_return(simulation.return_data.as_deref())?;
    let accounts = &keys.accounts;
    let pool = fetch_pool(
        rpc,
        keys.layout,
        &accounts.pool,
        &accounts.token,
        &accounts.paired,
    )?
    .ok_or_else(|| format!("pool {} absent, expected the entry's pool", accounts.pool))?;
    let major = major_price(rpc, &accounts.paired, &keys.major_price)?;
    reference_json(entry, &pool, major, onchain, &simulation)
}

/// Simulate `read_price` with the entry's accounts; a refusal carries the program's log.
///
/// Example: `simulate_read(rpc, &entry.read_keys()?, &keeper)?.compute_units`.
pub fn simulate_read(
    rpc: &dyn SolanaRpc,
    keys: &DexReadKeys,
    fee_payer: &Pubkey,
) -> Result<Simulation, String> {
    let ix = read_dex_ix(&keys.feed, &keys.accounts, &keys.major_price);
    let transaction = Transaction::new_unsigned(Message::new(&[ix], Some(fee_payer)));
    let simulation = rpc
        .simulate_transaction(&transaction)
        .map_err(|e| e.to_string())?;
    let Some(error) = &simulation.error else {
        return Ok(simulation);
    };
    let telling: Vec<&String> = simulation
        .logs
        .iter()
        .filter(|line| line.contains("expected") || line.contains("Error"))
        .collect();
    Err(format!(
        "read_price of {} would fail: {error} {telling:?}",
        keys.feed
    ))
}

/// Decode `read_price`'s return data, restoring the trailing zero bytes the cluster trims.
///
/// Example: `observed_from_return(simulation.return_data.as_deref())?.price`.
pub fn observed_from_return(bytes: Option<&[u8]>) -> Result<ObservedPrice, String> {
    let bytes = bytes.ok_or("read_price returned no data, expected an ObservedPrice")?;
    let size = ObservedPrice::INIT_SPACE;
    if bytes.len() > size {
        return Err(format!(
            "{} return bytes, expected at most {size}",
            bytes.len()
        ));
    }
    let mut padded = bytes.to_vec();
    padded.resize(size, 0);
    ObservedPrice::try_from_slice(&padded)
        .map_err(|e| format!("return data {bytes:?}: {e}, expected an ObservedPrice"))
}

fn reference_json(
    entry: &DexFeedEntry,
    pool: &FoundPool,
    major: ObservedPrice,
    onchain: ObservedPrice,
    simulation: &Simulation,
) -> Result<Value, String> {
    let reserves = &pool.reserves;
    Ok(json!({
        "symbol": entry.symbol, "feed": entry.address, "token_mint": entry.token_mint,
        "pool": entry.pool, "layout": entry.layout, "paired_mint": entry.paired_mint,
        "reserves": {"token": reserves.token.to_string(), "paired": reserves.paired.to_string(),
            "real_paired_liquidity": reserves.liquidity.to_string(),
            "min_paired_reserve": entry.min_paired_reserve},
        "paired_price": price_json(pool_price(pool, UNIT_PRICE)?),
        "major_usd": price_json(major),
        "usd_price": decimal_text(onchain.price, onchain.expo),
        "onchain": price_json(onchain),
        "compute_units": simulation.compute_units,
        "slot": simulation.slot,
        "sent": false,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use anchor_lang::AnchorSerialize;

    fn observed() -> ObservedPrice {
        ObservedPrice {
            price: 17_512_345,
            conf: 9,
            expo: -12,
            publish_time: 1_796_600_000,
            prev_publish_time: 1_796_599_999,
        }
    }

    #[test]
    fn trimmed_trailing_zeros_are_restored() {
        let mut bytes: Vec<u8> = vec![];
        observed().serialize(&mut bytes).unwrap();
        let end = bytes.iter().rposition(|byte| *byte != 0).unwrap() + 1;
        assert!(end < bytes.len(), "the timestamp's high bytes are zero");
        assert_eq!(
            observed_from_return(Some(&bytes[..end])).unwrap(),
            observed()
        );
    }

    #[test]
    fn missing_or_oversized_return_data_is_refused() {
        assert!(observed_from_return(None).unwrap_err().contains("no data"));
        let error = observed_from_return(Some(&[1; 40])).unwrap_err();
        assert!(error.contains("40 return bytes"), "{error}");
    }
}
