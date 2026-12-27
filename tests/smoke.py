"""Exercise Chromium against a private fixture without external search calls."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import http.client
import ssl
import json
import time
from urllib.parse import urlsplit
import os
import shutil
import subprocess
import tempfile
import threading
import unittest

BIN = Path(__file__).resolve().parents[1] / "target/debug/jaynet-browser"


class Page(BaseHTTPRequestHandler):
    def do_GET(self):
        self.server.seen.append(self.path)
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.end_headers()
        if self.path == "/long":
            self.wfile.write(b"<!doctype html><h1>Start</h1>" +
                             b"".join(f"<p>Section {i}</p>".encode() for i in range(1500)) +
                             b"<footer>End of research fixture</footer>")
            return
        self.wfile.write(b"""<!doctype html><title>JayNet fixture</title>
        <input id="q"><button id="go">Apply</button><h1 id="out"></h1>
        <script>
        const out = document.querySelector('#out');
        out.textContent = 'Rendered';
        document.querySelector('#go').onclick = () => {
            out.textContent = document.querySelector('#q').value;
        };
        </script>""")

    def log_message(self, *args):
        pass


class BrowserTest(unittest.TestCase):
    def test_session(self):
        with tempfile.TemporaryDirectory() as directory, ThreadingHTTPServer(
            ("127.0.0.1", 0), Page
        ) as server:
            server.seen = []
            threading.Thread(target=server.serve_forever, daemon=True).start()
            root = Path(directory)
            url = f"http://127.0.0.1:{server.server_port}/"
            env = dict(PATH=os.environ["PATH"], HOME=directory, LANG="C.UTF-8",
                       XDG_RUNTIME_DIR=directory, H5I_BROWSER_HOME=str(root / "foreign"),
                       AGENT_BROWSER_EXECUTABLE_PATH=shutil.which("chromium") or "chromium")

            def call(verb, *args, check=True, binary=BIN):
                command = [binary, "browser", verb, "--session", "fixture", *args]
                res = subprocess.run(command, env=env, capture_output=True, text=True, timeout=25)
                if not check:
                    return res
                if res.returncode:
                    self.fail(f"{verb} failed: {res.stderr}")
                return res.stdout

            try:
                self.assertNotEqual(call("open", url, check=False).returncode, 0)
                self.assertFalse(server.seen)
                env["JAYNET_BROWSER_ALLOW_LOOPBACK"] = "1"
                self.assertNotEqual(call("open", "--no-loopback", url, check=False).returncode, 0)
                self.assertFalse(server.seen)
                # Optionally verify a live session across a binary upgrade.
                call("open", "--expires-in", "90", "--allow", "https://localhost:4443", "--", url,
                     binary=os.environ.get("PREVIOUS_BROWSER_BIN", BIN))
                self.assertNotEqual(call("open", "--new", url, check=False).returncode, 0)
                self.assertIn("Rendered", call("snapshot"))
                status = json.loads(call("status", "--json"))
                session = Path(status["logs"]["actions"]).parent
                self.assertFalse((session / "proxy-ca-key.pem").exists())
                self.assertFalse((session / "messages").exists())
                self.assertTrue(Path(status["logs"]["requests"]).stat().st_size)
                proxy = urlsplit(status["proxy"]["url"])
                conn = http.client.HTTPConnection(proxy.hostname, proxy.port, timeout=3)
                try:
                    conn.request("GET", "http://ungranted.invalid/example")
                    self.assertEqual(conn.getresponse().status, 403)
                finally:
                    conn.close()
                # Only exercise the local proxy handshake, no upstream connection.
                conn = http.client.HTTPSConnection(proxy.hostname, proxy.port, timeout=3,
                                                    context=ssl._create_unverified_context())
                try:
                    conn.set_tunnel("localhost", 4443)
                    conn.connect()
                    self.assertIsNotNone(conn.sock.version())
                finally:
                    conn.close()
                conn = http.client.HTTPConnection(proxy.hostname, proxy.port, timeout=3)
                try:
                    conn.request("CONNECT", "localhost:4444")
                    self.assertEqual(conn.getresponse().status, 403)
                finally:
                    conn.close()
                rows = [json.loads(line) for line in Path(status["logs"]["requests"]).read_text().splitlines()]
                denied = [r for r in rows if r["url"] == "http://ungranted.invalid/example"]
                self.assertEqual([r["phase"] for r in denied], ["request", "response"])
                self.assertEqual(denied[0]["seq"], denied[1]["seq"])
                self.assertTrue(all(not r["allowed"] and r["denied_reason"] for r in denied))
                self.assertTrue(any(r["url"] == url and r.get("status") == 200 for r in rows))
                lock = session / "control.json"
                for holder in ("human", "agent"):
                    lock.write_text(json.dumps(dict(holder=holder, since=status["started_at"],
                                                     needs_resnapshot=True)))
                    self.assertNotEqual(call("click", "#go", check=False).returncode, 0)
                    self.assertIn("Rendered", call("snapshot"))
                    self.assertEqual(json.loads(lock.read_text())["needs_resnapshot"], holder == "human")
                call("type", "#q", "JayNet fixture passed")
                self.assertNotIn("JayNet fixture passed", (session / "actions.jsonl").read_text())
                call("click", "#go")
                call("wait-for", "--text", "JayNet fixture passed")
                self.assertIn("JayNet fixture passed", call("snapshot"))
                call("navigate", url + "next")
                self.assertIn("/next", server.seen)
                call("screenshot", "--out", str(root / "page.png"))
                self.assertTrue((root / "page.png").read_bytes().startswith(b"\x89PNG"))
                call("navigate", "--", url + "long")
                output = json.loads(call("snapshot", "--json"))["output"]
                self.assertIn("Section 1499", output)
                self.assertIn("End of research fixture", output)
                self.assertFalse((root / "foreign").exists())
                self.assertTrue((root / ".local/state/jaynet/browser").exists())
                call("close")
                self.assertEqual(json.loads(call("status", "--json"))["state"], "closed")
                self.assertEqual(call("snapshot", check=False).returncode, 69)
                call("open", "--expires-in", "2", url)
                time.sleep(2.1)
                self.assertEqual(json.loads(call("status", "--json"))["state"], "expired")
            finally:
                call("close", check=False)
                server.shutdown()
            self.assertNotIn("fixture", subprocess.check_output(
                [BIN, "browser", "list"], env=env, text=True, timeout=10))


if __name__ == "__main__":
    unittest.main()
