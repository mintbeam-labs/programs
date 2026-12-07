use anchor_lang::prelude::*;

#[error_code]
pub enum MockOracleError {
    #[msg("Only the mock feed authority can set its price")]
    NotMockFeedAuthority,
    #[msg("prev_publish_time must be strictly earlier than publish_time")]
    PublishTimesOutOfOrder,
}
