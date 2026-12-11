"""Tests of scripts/account_layouts.py on the hand-built bytes of fake_accounts."""

import unittest

import account_layouts as layouts
import fake_accounts


class AccountLayoutTests(unittest.TestCase):
    def test_the_clock_gives_its_unix_timestamp(self) -> None:
        self.assertEqual(layouts.clock_unix_timestamp(fake_accounts.clock_bytes(1_796_927_228)), 1_796_927_228)

    def test_a_full_and_a_partial_update_decode_at_their_own_offsets(self) -> None:
        full = layouts.pyth_price(fake_accounts.price_update_bytes(13_312_345_678, 1_796_927_161))
        self.assertEqual(full, {"mantissa": 13_312_345_678, "publish_time": 1_796_927_161, "full": True})
        partial = fake_accounts.price_update_bytes(-5, 1_796_927_000, b"\x00\x03")
        self.assertEqual(layouts.pyth_price(partial), {"mantissa": -5, "publish_time": 1_796_927_000, "full": False})

    def test_an_unknown_verification_level_is_refused(self) -> None:
        with self.assertRaisesRegex(ValueError, "tag 7, expected 0"):
            layouts.pyth_price(fake_accounts.price_update_bytes(1, 2, b"\x07"))

    def test_an_aged_update_keeps_its_price_and_its_length(self) -> None:
        for level in (b"\x01", b"\x00\x03"):
            raw = fake_accounts.price_update_bytes(42, 1_796_927_161, level)
            aged = layouts.with_publish_time(raw, 1_796_591_000)
            self.assertEqual(len(aged), len(raw))
            self.assertEqual(layouts.pyth_price(aged)["publish_time"], 1_796_591_000)
            self.assertEqual(layouts.pyth_price(aged)["mantissa"], 42)

    def test_a_feed_config_gives_its_age_limit(self) -> None:
        self.assertEqual(layouts.feed_max_price_age(fake_accounts.feed_config_bytes(60)), 60)


if __name__ == "__main__":
    unittest.main()
