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
        if self.path == "/first":
            self.send_response(302)
            self.send_header("Location", "/second")
            self.end_headers()
            return
        if self.path == "/missing-img.png":
            self.send_response(404)
            self.send_header("Content-Type", "image/png")
            self.end_headers()
            return
        self.send_response(404 if self.path == "/missing" else 200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.end_headers()
        if self.path == "/second":
            self.wfile.write(b"<!doctype html><title>Second Page</title><main><h1>Arrived at second</h1></main>")
            return
        if self.path == "/client-nav":
            self.wfile.write(
                b"<!doctype html><title>Initial</title><main>Redirecting</main>"
                b"<script>history.replaceState({}, '', '/second'); document.title='Client Title'; "
                b"document.querySelector('main').textContent='Client navigated';</script>"
            )
            return
        if self.path == "/subresource-404":
            self.wfile.write(
                b"<!doctype html><title>Valid With Broken Image</title>"
                b"<main><h1>Article OK</h1><img src='/missing-img.png'></main>"
            )
            return
        if self.path == "/moment-in-time":
            self.wfile.write(
                b"<!doctype html><title>Just a Moment in Time</title>"
                b"<main><h1>Just a Moment in Time</h1><p>An ordinary historical essay.</p></main>"
            )
            return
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
                # B-02: Chromium must also fail on a 404 main document, but succeed when only a subresource is 404
                self.assertIn("HTTP 404", read("--engine", "chromium", fail=True))
                url = base + "subresource-404"
                sub_ok = read("--engine", "chromium")
                self.assertEqual(sub_ok["status"], 200)
                self.assertEqual(sub_ok["title"], "Valid With Broken Image")
                self.assertIn("Article OK", sub_ok["snapshot"])
                # B-01: 302 redirect and client-side nav report final URL and title, retaining requested_url
                url = base + "first"
                for eng in ("rust", "chromium"):
                    redir = read("--engine", eng)
                    self.assertEqual(redir["url"], base + "second")
                    self.assertEqual(redir["requested_url"], base + "first")
                    self.assertEqual(redir["title"], "Second Page")
                    self.assertEqual(redir["status"], 200)
                url = base + "client-nav"
                cnav = read("--engine", "chromium")
                self.assertEqual(cnav["url"], base + "second")
                self.assertEqual(cnav["requested_url"], base + "client-nav")
                self.assertEqual(cnav["title"], "Client Title")
                # B-03: valid article titled "Just a Moment in Time" is not rejected as a challenge
                url = base + "moment-in-time"
                art = read()
                self.assertEqual(art["status"], 200)
                self.assertEqual(art["title"], "Just a Moment in Time")
            finally:
                server.shutdown()


if __name__ == "__main__":
    unittest.main()
