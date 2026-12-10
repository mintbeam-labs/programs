"""Hand-built account bytes for the script tests: FIXTURE data in the layouts of
scripts/account_layouts.py, never a signed Pyth update."""

import struct

import account_layouts as layouts

FEED_ID = bytes([0xEF]) * 32


def clock_bytes(unix_timestamp: int) -> bytes:
    """A Clock sysvar at `unix_timestamp`; example: clock_bytes(1_796_927_228)."""
    return struct.pack("<QqQQq", 9, unix_timestamp - 100, 1110, 1111, unix_timestamp)


def price_update_bytes(mantissa: int, publish_time: int, level: bytes = b"\x01") -> bytes:
    """A PriceUpdateV2 with `level` (b"\\x01" Full, b"\\x00\\x03" Partial of 3 signatures).

    Example: price_update_bytes(13_312_345_678, 1_796_927_161).
    """
    message = FEED_ID + struct.pack("<qQiqqqQ", mantissa, 4_000_000, -8, publish_time,
                                    publish_time - 1, mantissa, 4_000_000)
    return bytes(layouts.DISCRIMINATOR) + bytes(32) + level + message + struct.pack("<Q", 7)


def feed_config_bytes(max_price_age_secs: int) -> bytes:
    """A FeedConfig of a Pyth major with that age limit; example: feed_config_bytes(60)."""
    head = bytes(layouts.DISCRIMINATOR) + bytes(32) + b"SOL/USD".ljust(16, b"\0")
    return head + b"\x01" + FEED_ID + struct.pack("<IIH", max_price_age_secs, 5, 50) + bytes(66)
