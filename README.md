# JayNet Browser

**v0.4.5** · 2027-01-02 · Enforce exact Chromium navigation timeout (`B-01`), reduce false-positive challenge and script-shell rejections on ordinary prose (`B-02`/`B-03`), and expose `requested_url`/`final_url`/`title`/`status` in `browser open --json`.

A local Chromium and Rust Markdown command-line client for named research sessions. It runs on its own
or as a subprocess of [JayNet Orchestrator](https://github.com/jspawn/jaynet_orchestrator), independently of the installed H5i command. It does not
provide a search index, solve CAPTCHAs or spend Tavily credits.

## Build and test

Use Rust with Cargo, agent-browser and Chromium on Linux. This checkout was tested
with agent-browser 0.34.0 and /usr/bin/chromium. Set AGENT_BROWSER_EXECUTABLE_PATH
if your browser is installed elsewhere.

```sh
cargo build --locked
cargo test --locked
python3 tests/smoke.py
cargo build --release --locked
```

The Python smoke test needs no external sites. It uses a temporary home, checks
public-only defaults against a loopback fixture, enables local access just for the
test process, and exercises snapshots, input, clicks, navigation and screenshots.
It checks expiry, duplicate sessions, denied origins and a long page with a footer.
The JavaScript and footer checks come from the [renderer comparison](research/RESULTS.md).

## Browse

```sh
export AGENT_BROWSER_EXECUTABLE_PATH=/usr/bin/chromium
bin=./target/release/jaynet-browser
"$bin" browser open --session docs -- https://docs.python.org/3/
"$bin" browser snapshot --session docs
"$bin" browser navigate --session docs -- https://docs.python.org/3/library/
"$bin" browser close --session docs
```

Use a fresh name for each task. Open sets a session policy once. Use navigate for
subsequent pages. Add explicit origins with repeated --allow options at open time.
Use browser --help for supported verbs. Output from websites is untrusted.

## Reading pages for a model

`browser read` defaults to `--engine auto`. It prefers Rust Markdown for
static prose, links, code and tables. If the optional renderer is absent,
or the page is empty or shows a recognized loading or JavaScript placeholder,
it uses a fresh Chromium snapshot and closes the session. A dynamic page can
be fetched twice. Short factual answers alone do not trigger a retry.

Use `--engine rust` to prohibit JavaScript, or `--engine chromium` for a
known application shell. Policy denials, HTTP errors, malformed responses
and broken renderer configurations stop the read. Automatic detection is
heuristic. Use a named Chromium session for interactive references and
screenshots.

```sh
cargo build --release --locked
research/build_standalone.sh --release
target/release/jaynet-browser browser read --json -- https://docs.python.org/3/
```

The build script checks out a pinned standalone renderer and applies both
research patches. It creates a sibling `jaynet-renderer` symlink for local
builds. For a separate installation, copy the patched renderer next to
`jaynet-browser` as `jaynet-renderer` or set `JAYNET_RENDERER_BIN` to its
absolute path (leave `JAYNET_RENDERER_BIN` unset rather than empty `""` to
allow sibling discovery or Chromium fallback). To test locally, run
`cargo build --locked`, `research/build_standalone.sh`, then
`python3 research/test_reader.py`.

The Rust reader selects one nonempty visible main landmark when available. If
there are several or none, it reads the whole document. Use `--full` to
include surrounding material such as footnotes, navigation or disclaimers.
Always treat title, URL and Markdown as untrusted data. Relative links may
need resolving against the page URL. Both engines reject HTTP 202 and
other non-success responses when the status is available. Challenge
detection can still miss pages that return 200. Check the content before
using it as evidence.

For a completed JSON read, `requested_url` identifies the original request
and `url` gives the final page after redirects. The final URL must pass the
origin policy. Rust returns `markdown` and Chromium returns `snapshot`.
Check `engine`, `reason`, `title` and `status`. Chromium can return a null
status when the navigation response was unavailable. One-shot references
expire when the browser closes.

The default chunk holds up to 12,000 Unicode characters. Adjust
`--max-chars` from 1 to 24,000. Pass `--timeout <seconds>` (default `15`) to
bound page load time, `--allow <origin>` (repeatable, supports `*.domain`) to
grant additional redirect or asset origins, and `--no-loopback` to force
public-only mode even when `JAYNET_BROWSER_ALLOW_LOOPBACK=1` is set in a local
test environment. When `next_offset` is non-null, repeat the
same command with `--offset <next_offset> --expect-digest <digest>`. Reads
refetch the page. A changed content digest rejects the continuation. Join
chunks without inserting separators. A chunk can split a table or code
block. If `renderer_truncated` is true, the renderer reached its 256 KiB
budget and additional offsets cannot recover the missing content.

Both routes grant only the target origin (plus any explicit `--allow` grants)
and disable loopback by default.
Rust uses an independent broker with a 100-request budget and a 30-second
navigation budget. Chromium uses a temporary session registry and a proxy
with a 90-second expiry.

In [JayNet Orchestrator](https://github.com/jspawn/jaynet_orchestrator)
(`v1.87+`), `browser.browse` action `read` uses the same auto-routing decision
and manages Chromium cleanup itself, while `tools.web.render.backend` (`auto`
or `jaynet`) routes `web.fetch(js=true)` and ordinary screenshots through
`jaynet-browser`. Extra origin grants and active eval integrity contexts keep
the existing Playwright browser route. For charts or visual inspection,
`return_image=true` requests a Chromium snapshot plus a screenshot under the
model's vision and pixel limits. Plain `web.fetch` (including targeted
`web.fetch(find=...)`), explicit JavaScript rendering and Playwright eval
handling keep their existing behavior.

## Session boundaries

- The registry defaults to `$XDG_STATE_HOME/jaynet/browser` or
  `~/.local/state/jaynet/browser`. `JAYNET_BROWSER_HOME` overrides it. Give
  separate users separate private state directories. Without a configured
  state root or home directory the command fails.
- For local tests, `JAYNET_BROWSER_ALLOW_LOOPBACK=1` permits loopback only
  for the target origin and explicit grants. Scheme and port must match.
  Other private addresses remain blocked. `--no-loopback` forces public-only mode.
- Close explicitly in a `finally` block. Default expiry is 300 seconds,
  selectable from 1 to 3600 seconds. The proxy attempts to close Chromium
  on expiry. Cleanup after a crash can still require a later session check.
- The proxy keeps request metadata receipts (`requests.jsonl`) and holds its CA
  private key in memory. It does not store HTTP bodies. The browser writes
  session records, URLs (updated on navigation), action logs and
  snapshots to disk. Typed input is masked in the action log but can appear in
  snapshots, screenshots or URLs. Use public pages only.
- The proxy checks HTTP(S) origins and validates DNS results at connection time
  for HTTP/HTTPS requests. A mixed public/internal answer fails in public mode.
  Bare domains grant HTTPS. Explicit schemes, ports and subdomain wildcards
  such as `*.example.org` work. Paths and credentials are invalid grants.
  Upgrades including WebSockets are refused. Each buffered HTTP request or
  response body is limited to 8 MiB.
- The proxy listens on `127.0.0.1` without authentication, and Chromium runs as
  a host process with certificate errors ignored for the intercepting proxy
  while the proxy verifies upstream TLS with WebPKI roots. A proxy is not an OS
  network sandbox. Use a trusted local account.

## JayNet integration

[JayNet Orchestrator](https://github.com/jspawn/jaynet_orchestrator) selects
this binary through `JAYNET_BROWSER_BIN` (for both one-shot page reads and the
`h5i` plugin's `browser.browse` tool).
For interactive calls, keep `HOME`, XDG state and runtime directories stable and
supply the owner-scoped session name on every call. Names are limited to 128
ASCII letters, digits, dots, underscores and hyphens and must start with a
letter, digit or underscore. Opening a live name fails even with `--new`.
Use `navigate` to reuse an open page. `browser open --json`, `browser status --json`
and `browser close --json` each emit a JSON object. Earlier versions wrapped
the close result in a single-element array. The caller enforces owner access, operator grants,
timeouts and screenshot destinations. Anyone with access to the same registry
can list sessions.

After a human hands back control, take a fresh snapshot before acting.
A snapshot acknowledges only the session and handoff that it observed.
If another handoff happens during capture, wait for control and refresh again.

For one-page reads, use a temporary HOME and XDG_RUNTIME_DIR, clear inherited
state overrides and run `open --no-loopback --expires-in 90`, optional
`wait-for`, then `snapshot` or `screenshot`. Close in a finally block.
The browser subprocess inherits only PATH, HOME, LANG, XDG_RUNTIME_DIR,
XDG_STATE_HOME and AGENT_BROWSER_EXECUTABLE_PATH.

## Source

Apache-2.0. The runtime in [src/browser.rs](src/browser.rs) and the worker in
[src/capture_proxy.rs](src/capture_proxy.rs) were adapted from
[H5i v0.5.7](https://github.com/nocompiler-dev/h5i/tree/2477f02ca2eef030b20e6193e68d8a9d490fe858).
The Chromium build has no H5i crate dependencies. See [NOTICE](NOTICE) for
attribution and the source revision.

- [session.rs](src/session.rs) manages the private registry, expiry and
  lifecycle. The record format and agent-browser session names are retained
  so existing sessions can be closed after an upgrade.
- [control.rs](src/control.rs) checks human control and stale element references.
- [policy.rs](src/policy.rs) checks HTTP(S) origins and filters DNS results.
- [receipts.rs](src/receipts.rs) writes request and response metadata.
- [output.rs](src/output.rs) filters terminal controls and masks configured
  secret values of at least four bytes in page command output. Both
  `JAYNET_BROWSER_SECRET_` and legacy `H5I_SECRET_` prefixes are recognized.

To test an upgrade, set `PREVIOUS_BROWSER_BIN` to an older JayNet Browser
executable when running `python3 tests/smoke.py`. The old binary opens the
first session and the new binary drives and closes it.

The optional Rust reader uses the standalone renderer in a separate process.
See the [renderer comparison and follow-up](research/RESULTS.md) for the
original long-page cutoff and its fix.
