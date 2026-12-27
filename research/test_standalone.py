"""Exercise both halves of the experimental renderer with local files only."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
BIN = Path(os.environ.get("RENDERER_BIN", ROOT / "target/standalone/target/debug/h5i-browser")).resolve()


class RendererTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name)
        self.page = self.home / "long.html"
        self.page.write_text(
            "<!doctype html><body>"
            + "".join(f"<p>Section {i}</p>" for i in range(1500))
            + "<footer>Footer canary</footer></body>", encoding="utf-8"
        )

    def render(self, *flags):
        result = subprocess.run(
            [BIN, "open", "--no-loopback", *flags, self.page],
            cwd=self.home, capture_output=True, text=True, timeout=30,
            env=dict(PATH=os.environ["PATH"], LANG="C.UTF-8", HOME=str(self.home),
                     XDG_RUNTIME_DIR=str(self.home)),
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        return result

    def test_long_text(self):
        result = self.render("--text")
        self.assertIn("Section 1499", result.stdout)
        self.assertIn("Footer canary", result.stdout)
        self.assertIn("--- END UNTRUSTED PAGE CONTENT ---", result.stdout)
        self.assertNotIn("text truncated", result.stderr)

    def test_json_distinguishes_outline_and_text(self):
        payload = json.loads(self.render("--json").stdout)
        self.assertTrue(payload["snapshot"]["truncated"])
        self.assertFalse(payload["text_truncated"])
        self.assertIn("Footer canary", payload["text"])

    def test_explicit_limit(self):
        flags = ("--max-snapshot-lines", "12")
        result = self.render("--text", *flags)
        self.assertIn("Section 11\n", result.stdout)
        self.assertNotIn("Section 12\n", result.stdout)
        self.assertIn("text truncated", result.stderr)
        payload = json.loads(self.render("--json", *flags).stdout)
        self.assertTrue(payload["text_truncated"])
        self.assertNotIn("Footer canary", payload["text"])

    def test_brokered_script(self):
        self.page.write_text("""<!doctype html><p id="msg">pending</p>
            <script>document.querySelector("#msg").textContent="Dynamic canary";</script>""")
        self.assertIn("Dynamic canary", self.render("--text", "--script").stdout)


if __name__ == "__main__":
    unittest.main()
