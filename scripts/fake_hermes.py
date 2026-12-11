"""A named fake of Pyth's Hermes for scripts/rehearse-mainnet.sh: it answers
`/v2/updates/price/latest` with the saved signed updates of tests/fixtures/pyth, one blob
per requested feed, so `publish-mainnet-prices --rehearsal --hermes-url` posts real signed
updates on the fork without the Hermes key. It serves on 127.0.0.1 only.

What it proves: the keeper's request, the parsing of a several-blob answer, the grouping by
VAA body and the posting through the real push oracle, receiver and Wormhole binaries. What
it does not: Hermes's own latency, its rate limits, or prices of today (the saved updates
are of 2026-12-06, so the fork, whose clock is now, reads them as stale).

Usage: python3 scripts/fake_hermes.py <port> <saved update.json>...
"""

import http.server
import json
import pathlib
import sys
import urllib.parse

LATEST_PATH = "/v2/updates/price/latest"


class SavedHermes:
    """Saved Hermes bodies by feed id, answered as Hermes answers the latest updates."""

    def __init__(self, saved: list[dict]) -> None:
        self.by_feed = {body["parsed"][0]["id"]: body for body in saved}

    def latest(self, query: str) -> tuple[int, dict]:
        """Status and body for a `latest` query string.

        Example: SavedHermes([btc]).latest("ids%5B%5D=e62d…&encoding=hex&parsed=true").
        """
        ids = urllib.parse.parse_qs(query).get("ids[]", [])
        missing = [feed for feed in ids if feed not in self.by_feed]
        if not ids or missing:
            known = sorted(self.by_feed)
            return 404, {"error": f"no saved update for {missing or 'no ids'}, expected ids among {known}"}
        bodies = [self.by_feed[feed] for feed in ids]
        data = [body["binary"]["data"][0] for body in bodies]
        return 200, {"binary": {"encoding": "hex", "data": data}, "parsed": [body["parsed"][0] for body in bodies]}


def handler_for(hermes: SavedHermes) -> type:
    """An HTTP handler class answering `LATEST_PATH` from `hermes` and 404 elsewhere."""

    class LatestHandler(http.server.BaseHTTPRequestHandler):
        def do_GET(self) -> None:  # noqa: N802 (http.server's name)
            path, _, query = self.path.partition("?")
            status, body = hermes.latest(query) if path == LATEST_PATH else (404, {"error": path})
            encoded = json.dumps(body).encode()
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(encoded)))
            self.end_headers()
            self.wfile.write(encoded)

        def log_message(self, *_: object) -> None:
            return

    return LatestHandler


def main(arguments: list[str]) -> None:
    if len(arguments) < 2 or not arguments[0].isdigit():
        raise SystemExit(f"arguments {arguments}, expected {__doc__.split('Usage: ')[1].strip()}")
    saved = [json.loads(pathlib.Path(path).read_text()) for path in arguments[1:]]
    server = http.server.ThreadingHTTPServer(("127.0.0.1", int(arguments[0])), handler_for(SavedHermes(saved)))
    print(f"fake hermes: http://127.0.0.1:{arguments[0]} serving {len(saved)} saved updates", flush=True)
    server.serve_forever()


if __name__ == "__main__":
    main(sys.argv[1:])
