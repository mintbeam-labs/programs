"""Tests of scripts/fake_hermes.py with the saved updates of tests/fixtures/pyth."""

import json
import threading
import unittest
import urllib.error
import urllib.request

import fake_hermes
import program_ids

SAVED = program_ids.ROOT / "tests/fixtures/pyth"
BTC = "e62df6c8b4a85fe1a67db44dc12de5db330f7ac66b72dc658afedf0f4a415b43"
ETH = "ff61491a931112ddf1bd8147cd1b641375f79f5825126d665480874634fd0ace"


def saved_bodies() -> list[dict]:
    names = ("btc_usd_1796591400.json", "sol_usd_1796591400.json", "eth_usd_1796591400.json")
    return [json.loads((SAVED / name).read_text()) for name in names]


def query(*feeds: str) -> str:
    """The query string the keeper sends (keeper/src/hermes_client.rs latest_url)."""
    return "".join(f"ids%5B%5D={feed}&" for feed in feeds) + "encoding=hex&parsed=true"


class SavedHermesTests(unittest.TestCase):
    def test_the_requested_feeds_come_back_one_blob_each_in_order(self) -> None:
        status, body = fake_hermes.SavedHermes(saved_bodies()).latest(query(ETH, BTC))
        self.assertEqual(status, 200)
        self.assertEqual([entry["id"] for entry in body["parsed"]], [ETH, BTC])
        self.assertEqual(len(body["binary"]["data"]), 2)
        self.assertEqual(body["binary"]["data"][1], saved_bodies()[0]["binary"]["data"][0])

    def test_an_unknown_or_missing_feed_is_a_404_naming_it(self) -> None:
        hermes = fake_hermes.SavedHermes(saved_bodies())
        status, body = hermes.latest(query("00" * 32))
        self.assertEqual(status, 404)
        self.assertIn("00" * 32, body["error"])
        self.assertEqual(hermes.latest("encoding=hex")[0], 404)

    def test_it_answers_over_http_on_the_latest_path_only(self) -> None:
        handler = fake_hermes.handler_for(fake_hermes.SavedHermes(saved_bodies()))
        server = fake_hermes.http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        base = f"http://127.0.0.1:{server.server_address[1]}"
        try:
            with urllib.request.urlopen(f"{base}{fake_hermes.LATEST_PATH}?{query(BTC)}", timeout=5) as answer:
                self.assertEqual(json.load(answer)["parsed"][0]["id"], BTC)
            with self.assertRaises(urllib.error.HTTPError):
                urllib.request.urlopen(f"{base}/v2/other", timeout=5)
        finally:
            server.shutdown()
            server.server_close()


if __name__ == "__main__":
    unittest.main()
