use anchor_lang::prelude::*;

#[error_code]
pub enum PredictError {
    #[msg("A series parameter is outside its allowed range")]
    InvalidSeriesParams,
    #[msg("Only the series keeper can open rounds")]
    NotSeriesKeeper,
    #[msg("Feed account is not the feed pinned by the series")]
    WrongFeed,
    #[msg("Collateral mint is not the one pinned by the series")]
    WrongCollateralMint,
    #[msg("Round does not belong to this series")]
    WrongSeries,
    #[msg("AMM market account is not the one this round controls")]
    WrongAmmMarket,
    #[msg("Round start is not a multiple of the window length")]
    WindowNotAligned,
    #[msg("Round must be opened before its window starts")]
    RoundAlreadyStarted,
    #[msg("Round starts further ahead than the series allows")]
    RoundTooFarAhead,
    #[msg("AMM requires end_ts > now + 300 s; open this round earlier")]
    AmmDurationTooShort,
    #[msg("Round already has its final outcome")]
    RoundAlreadySettled,
    #[msg("This boundary already has an observation")]
    ObservationAlreadyCaptured,
    #[msg("Capture deadline has passed; the round can only be voided")]
    CaptureDeadlinePassed,
    #[msg("Round has not ended yet")]
    RoundNotEnded,
    #[msg("An observation is missing and the capture deadline has not passed")]
    ObservationPending,
    #[msg("Outcome is still pending")]
    OutcomeNotFinal,
    #[msg("Arithmetic overflow")]
    ArithmeticOverflow,
    // Appended last so the codes of the variants above stay stable.
    #[msg("Only the series admin can do this")]
    NotSeriesAdmin,
    #[msg("Destination is not the fee account fixed on the series")]
    WrongFeeDestination,
    #[msg("Fee destination must not belong to the market authority")]
    InvalidFeeDestination,
    #[msg("Fee account is not a collateral account of the market authority")]
    NotAuthorityFeeAccount,
    #[msg("Fee account holds nothing to withdraw")]
    NothingToWithdraw,
    #[msg("Round has no final outcome yet")]
    RoundNotResolved,
    #[msg("The series retention period after resolution has not passed")]
    RetentionNotElapsed,
    #[msg("Observation account is not the one the round captured")]
    WrongObservation,
    #[msg("A captured observation account, or its rent payer, was not passed")]
    MissingObservation,
    #[msg("Account is not the rent payer recorded on the round")]
    WrongRentPayer,
}
