//! Exact rent figures here identify the bundled mainnet feature snapshot.
//! Lifecycle tests obtain refunds and required balances from the runtime itself.

use litesvm::LiteSVM;

#[test]
fn bundled_mainnet_features_apply_the_current_rent_reduction() {
    let svm: LiteSVM = LiteSVM::new();
    // Read-only mainnet RPC on 2026-12-07: rent(0)=650240, rent(1)=655320.
    let bytes_overhead: u64 = 128;
    let lamports_per_byte: u64 = 5_080;
    for length in [0usize, 1, 82, 165, 1_024] {
        let expected: u64 = (bytes_overhead + length as u64) * lamports_per_byte;
        assert_eq!(svm.minimum_balance_for_rent_exemption(length), expected);
    }
}
