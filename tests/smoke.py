"""Exercise Chromium against a private fixture without external search calls."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import json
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

            def call(verb, *args, check=True):
                command = [BIN, "browser", verb, "--session", "fixture", *args]
                res = subprocess.run(command, env=env, capture_output=True, text=True, timeout=25)
                if check and res.returncode:
                    self.fail(f"{verb} failed: {res.stderr}")
                return res.stdout

            try:
                call("open", url, check=False)
                call("close", check=False)
                self.assertFalse(server.seen)
                env["JAYNET_BROWSER_ALLOW_LOOPBACK"] = "1"
                call("open", url)
                self.assertIn("Rendered", call("snapshot"))
                self.assertTrue(json.loads(call("status", "--json")))
                call("type", "#q", "JayNet fixture passed")
                call("click", "#go")
                call("wait-for", "--text", "JayNet fixture passed")
                self.assertIn("JayNet fixture passed", call("snapshot"))
                call("navigate", url + "next")
                self.assertIn("/next", server.seen)
                call("screenshot", "--out", str(root / "page.png"))
                self.assertTrue((root / "page.png").read_bytes().startswith(b"\x89PNG"))
                self.assertFalse((root / "foreign").exists())
                self.assertTrue((root / ".local/state/jaynet/browser").exists())
            finally:
                call("close", check=False)
                server.shutdown()
            self.assertNotIn("fixture", subprocess.check_output(
                [BIN, "browser", "list"], env=env, text=True, timeout=10))


if __name__ == "__main__":
    unittest.main()
