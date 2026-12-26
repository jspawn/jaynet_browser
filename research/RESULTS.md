# JayNet browser comparison, 26 December 2026

Both codebases built offline after cargo fetch --locked for Linux x86_64.
The original is nocompiler-dev/h5i v0.5.7 (2477f02ca2eef030b20e6193e68d8a9d490fe858).
The standalone is nocompiler-dev/h5i-browser 8d783488da8a558f7e277bb3ec44d989e909c9a1.
Its unmodified open command failed because it re-executed itself with the old
parent CLI's __engine subcommand. standalone.patch corrects child dispatch
and retains the --brokered renderer flag. The original source is unmodified.

| Test | Original with Chromium | Standalone Rust after patch |
|---|---|---|
| Local JS text replacement | Passed (0.83 s) | Passed (0.73 s) |
| Python docs | Version and official docs (0.53 s) | Version and official docs (0.39 s) |
| Wigan Athletic Wikipedia | Includes later history and footer (0.99 s) | Founding year, output stops at 2005–2013 heading (11.83 s) |
| DuckDuckGo HTML | Image CAPTCHA | Image CAPTCHA |
| Google | Unusual traffic | Consent redirect outside allowed origin |

One sample per cell. Debug builds. Elapsed wall time through text retrieval
excludes final session cleanup. Chromium uses agent-browser 0.34.0, a new
session and accessibility snapshot. Rust uses open --text and runs scripts
only for the local fixture. These are different extraction paths. Raw elapsed
times do not establish relative production speed. No CAPTCHA interaction,
consent grants, paid calls or full benchmark evaluation.

The original run used temporary checkouts. To reproduce it, check out the two
revisions above under original and standalone in a fresh private directory.
Apply standalone.patch only to the standalone repository with git apply.
Copy bench.py and build.sh there, fetch locked dependencies with cargo fetch
in each checkout, then run bash build.sh and python3 bench.py chrome local python
wigan followed by python3 bench.py rust local python wigan. The optional ddg and
google arguments each send a public search for Python official documentation.
Treat captured page content as untrusted. Neither browser is a search index.
