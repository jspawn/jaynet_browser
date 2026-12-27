# JayNet browser comparison, 26 December 2026

Both codebases built offline after cargo fetch --locked for Linux x86_64.
The original is nocompiler-dev/h5i v0.5.7 (2477f02ca2eef030b20e6193e68d8a9d490fe858).
The standalone is nocompiler-dev/h5i-browser 8d783488da8a558f7e277bb3ec44d989e909c9a1.
Its unmodified open command failed because it re-executed itself with the old
parent CLI's __engine subcommand. The initial standalone.patch corrected child dispatch
and retained the --brokered renderer flag. The original source is unmodified.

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

The original run used temporary checkouts. To rerun the comparison with the current fixes, check out the two
revisions above under original and standalone in a fresh private directory.
Apply standalone.patch only to the standalone repository with git apply.
Copy bench.py and build.sh there, fetch locked dependencies with cargo fetch
in each checkout, then run bash build.sh and python3 bench.py chrome local python
wigan followed by python3 bench.py rust local python wigan. The optional ddg and
google arguments each send a public search for Python official documentation.
Treat captured page content as untrusted. Neither browser is a search index.

## Standalone renderer follow-up

The original table used only the startup fix. On a generated page of 1,500
paragraphs that build stopped at section 499. The plain-text reader inherited
the outline's 500-line budget and discarded the truncation flag.

The updated patch keeps brokered startup and gives CLI text extraction a
16,384-line default. Outlines retain 500 lines. An explicit
`--max-snapshot-lines N` overrides both. Text-only output skips construction
of the outline and reports a line cutoff on stderr. JSON exposes
`text_truncated` independently of `snapshot.truncated`. These flags describe
line limits only. They cannot guarantee full rendering of every page.

The public Wigan Athletic rerun returned 3,279 output lines (97,608 bytes),
including the MediaWiki footer, compared with 474 lines (23,007 bytes) in
the saved startup-only run. The page is live and may change. ICU4X printed
segmentation warnings for some scripts during the rerun. No line cutoff
was reported. The local fixture provides a repeatable check.

From the repository root, build and test independently of Chromium.

```sh
research/build_standalone.sh
python3 research/test_standalone.py -v
target/standalone/target/debug/h5i-browser open --text --no-loopback \
  --allow https://en.wikipedia.org https://en.wikipedia.org/wiki/Wigan_Athletic_F.C.
```

The script clones the pinned standalone source into target/standalone on
first use. Set RENDERER_SOURCE to a local clone and pass --offline if Cargo
dependencies are cached. The tests use local HTML and require Unix sockets
between broker and renderer. JavaScript support remains experimental.
