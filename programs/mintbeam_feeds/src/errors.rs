use anchor_lang::prelude::*;

#[error_code]
pub enum FeedsError {
    #[msg("Symbol must be 1-16 printable ASCII bytes, zero-padded")]
    InvalidSymbol,
    #[msg("This price source kind is reserved and not implemented")]
    SourceKindNotImplemented,
    #[msg("A feed limit is outside its allowed range")]
    InvalidFeedLimits,
    #[msg("Price source account is not owned by the oracle program of this source kind")]
    WrongSourceOwner,
    #[msg("Price source account carries a different feed id than the feed config")]
    WrongFeedId,
    #[msg("Price source account data does not decode as this source kind")]
    UndecodableSource,
    #[msg("Oracle update is not fully verified")]
    UnverifiedUpdate,
    #[msg("Oracle price must be strictly positive")]
    NonPositivePrice,
    #[msg("Oracle publish time is later than the current clock")]
    PublishTimeInFuture,
    #[msg("Oracle price is older than the feed allows")]
    StalePrice,
    #[msg("Oracle confidence interval is wider than the feed allows")]
    ConfidenceTooWide,
    #[msg("Update does not satisfy prev_publish_time < boundary <= publish_time")]
    BoundaryOutsideUpdateInterval,
    #[msg("Update was published too long after the boundary")]
    BoundaryLagTooLarge,
    #[msg("Exponents of the two prices are too far apart to compare exactly")]
    ExponentGapTooLarge,
    #[msg("Arithmetic overflow")]
    ArithmeticOverflow,
    // Appended last so the codes of the variants above stay stable.
    #[msg("This price source kind is compiled out of this build (test-only source)")]
    SourceKindDisabled,
    #[msg("Signer is not the close authority recorded on this observation")]
    NotCloseAuthority,
    #[msg("Account is not the rent payer recorded on this observation")]
    WrongRentPayer,
    #[msg("Pool address or required accounts do not match the registered references")]
    WrongPoolReference,
    #[msg("Pool does not contain the registered token/paired mint")]
    WrongPoolMints,
    #[msg("Paired mint must match the major feed's authenticated asset mint")]
    WrongMajorAsset,
    #[msg("Pool migrated: completed bonding curve must be re-pointed")]
    PoolMigrated,
    #[msg("Real paired reserve is below the registered liquidity floor")]
    InsufficientPoolLiquidity,
    #[msg("Pool reserves must be positive")]
    EmptyPool,
    #[msg("DEX spot cannot record round observations; manipulation-resistant settlement required")]
    DexObservationDisabled,
    #[msg("Mint decimals must be between 0 and 18")]
    InvalidDecimals,
}
