"""End-to-end checks for the optional renderer, using a loopback page only."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import subprocess
import threading
import unittest

ROOT = Path(__file__).resolve().parents[1]
RENDERER = ROOT / "target/standalone/target/debug/h5i-browser"
BROWSER = ROOT / "target/debug/jaynet-browser"


class Page(BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(404 if self.path == "/missing" else 200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.end_headers()
        if self.path in ("/shell", "/empty"):
            self.wfile.write(b"<main>")
            if self.path == "/shell":
                self.wfile.write(b"Loading...")
            self.wfile.write(b"</main><script>document.querySelector('main').textContent='JS result';</script>")
            return
        self.wfile.write(b"""<!doctype html><title>Data</title>
        <nav>Site menu</nav><main><h1>Prices</h1>
        <table><tr><th>Item</th><th>Price</th></tr>
        <tr><td>Apple</td><td>3.40</td></tr></table>
        <table><tr><td><a href="/docs">Docs</a><span style="display:none">Hidden text</span></td></tr></table>
        <p>See <a href="/details">Details</a> for prices.</p>
        <p style="display:none">Hidden text</p>
        <script>document.body.textContent='Executed script';</script>
        </main><footer>Terms apply</footer>""")

    def log_message(self, *args):
        pass


class ReaderTest(unittest.TestCase):
    def test_read(self):
        with ThreadingHTTPServer(("127.0.0.1", 0), Page) as server:
            threading.Thread(target=server.serve_forever, daemon=True).start()
            url = f"http://127.0.0.1:{server.server_port}/"
            env = dict(os.environ, JAYNET_BROWSER_ALLOW_LOOPBACK="1",
                       JAYNET_RENDERER_BIN=str(RENDERER), H5I_EGRESS_PROXY="http://invalid.invalid")

            def read(*args, fail=False):
                result = subprocess.run([BROWSER, "browser", "read", "--json", *args, "--", url],
                                        env=env, capture_output=True, text=True, timeout=15)
                if fail:
                    self.assertNotEqual(result.returncode, 0)
                    return result.stderr
                self.assertEqual(result.returncode, 0, result.stderr)
                return json.loads(result.stdout)

            try:
                self.assertIn("internal", read("--no-loopback", fail=True))
                doc = read()
                self.assertEqual(doc["status"], 200)
                self.assertTrue(doc["untrusted"])
                self.assertEqual(doc["url"], url)
                self.assertEqual(doc["title"], "Data")
                self.assertEqual(doc["scope"], "main")
                text = doc["markdown"]
                for word in ("# Prices", "| Apple | 3.40 |", "See [Details](/details) for prices.", "[Docs](/docs)"):
                    self.assertIn(word, text)
                for word in ("Site menu", "Terms apply", "Hidden text", "Executed script"):
                    self.assertNotIn(word, text)
                self.assertIn("Terms apply", read("--full")["markdown"])
                a = read("--max-chars", "30")
                self.assertTrue(a["truncated"])
                b = read("--offset", str(a["next_offset"]), "--expect-digest", a["digest"])
                self.assertEqual(a["markdown"] + b["markdown"], text)
                self.assertIn("changed", read("--expect-digest", "wrong", fail=True))
                self.assertEqual(doc["engine"], "rust")
                self.assertEqual(doc["reason"], "static_content")
                self.assertIn("Executed script", read("--engine", "chromium")["snapshot"])
                base = url
                for path, reason in (("shell", "script_shell"), ("empty", "empty_static_page")):
                    url = base + path
                    decision = read("--defer-chromium")
                    self.assertEqual(decision, dict(engine="chromium", reason=reason, deferred=True))
                    dynamic = read()
                    self.assertEqual(dynamic["reason"], reason)
                    self.assertIn("JS result", dynamic["snapshot"])
                url = base + "shell"
                self.assertIn("Loading", read("--engine", "rust")["markdown"])
                url = base + "missing"
                self.assertIn("HTTP 404", read(fail=True))
            finally:
                server.shutdown()


if __name__ == "__main__":
    unittest.main()
