"""Byte layouts of the accounts the rehearsal reads back from its fork: the Clock sysvar,
a Pyth `PriceUpdateV2` and a Feeds `FeedConfig`. Offsets follow pyth-solana-receiver-sdk
2.0.0 (`price_update.rs`, Borsh after an 8-byte Anchor discriminator) and
programs/mintbeam_feeds/src/state.rs.
"""

import struct

CLOCK = "SysvarC1ock11111111111111111111111111111111"
# Clock: slot u64, epoch_start_timestamp i64, epoch u64, leader_schedule_epoch u64, then
# unix_timestamp i64.
CLOCK_UNIX_TIMESTAMP = 32
DISCRIMINATOR = 8
PUBKEY = 32
# VerificationLevel is a Borsh enum: Partial { num_signatures: u8 } = tag 0 plus one byte,
# Full = tag 1 alone, so the price message moves by one byte between the two.
LEVEL_WIDTHS = {0: 2, 1: 1}
# PriceFeedMessage: feed_id [u8; 32], price i64, conf u64, exponent i32, publish_time i64.
MESSAGE_PRICE = 32
MESSAGE_PUBLISH_TIME = 32 + 8 + 8 + 4
# FeedConfig: authority, symbol [u8; 16], PriceSource { kind u8, feed_id [u8; 32] }, then
# FeedLimits { max_price_age_secs u32, ... }.
FEED_MAX_PRICE_AGE = DISCRIMINATOR + PUBKEY + 16 + 1 + 32


def clock_unix_timestamp(raw: bytes) -> int:
    """`Clock::unix_timestamp` of the Clock sysvar's bytes.

    Example: clock_unix_timestamp(accounts[CLOCK]) - pyth_price(raw)["publish_time"].
    """
    return struct.unpack_from("<q", raw, CLOCK_UNIX_TIMESTAMP)[0]


def pyth_price(raw: bytes) -> dict:
    """Price mantissa, publish time and verification of a `PriceUpdateV2` account's bytes.

    Example: pyth_price(raw)["mantissa"] == int(read["price"]["mantissa"]).
    """
    level = raw[DISCRIMINATOR + PUBKEY]
    if level not in LEVEL_WIDTHS:
        raise ValueError(f"verification level tag {level}, expected 0 (Partial) or 1 (Full)")
    message = DISCRIMINATOR + PUBKEY + LEVEL_WIDTHS[level]
    return {"mantissa": struct.unpack_from("<q", raw, message + MESSAGE_PRICE)[0],
            "publish_time": struct.unpack_from("<q", raw, message + MESSAGE_PUBLISH_TIME)[0],
            "full": level == 1}


def feed_max_price_age(raw: bytes) -> int:
    """`FeedLimits::max_price_age_secs` of a `FeedConfig` account's bytes.

    Example: feed_max_price_age(accounts[read["feed"]]) == 60 for a major.
    """
    return struct.unpack_from("<I", raw, FEED_MAX_PRICE_AGE)[0]


def with_publish_time(raw: bytes, publish_time: int) -> bytes:
    """A copy of a `PriceUpdateV2` account's bytes whose message has `publish_time`; the
    length is kept, since the receiver refuses an account of another size.

    Example: with_publish_time(raw, 1_796_591_000) ages an account the rehearsal reposts.
    """
    level = raw[DISCRIMINATOR + PUBKEY]
    if level not in LEVEL_WIDTHS:
        raise ValueError(f"verification level tag {level}, expected 0 (Partial) or 1 (Full)")
    at = DISCRIMINATOR + PUBKEY + LEVEL_WIDTHS[level] + MESSAGE_PUBLISH_TIME
    return raw[:at] + struct.pack("<q", publish_time) + raw[at + 8:]
