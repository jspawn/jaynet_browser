# JayNet Browser

A local Chromium command-line client for named research sessions. It runs on its own
or as a subprocess of JayNet, independently of the installed H5i command. It does not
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

## Session boundaries

- The registry defaults to $XDG_STATE_HOME/jaynet/browser or
  ~/.local/state/jaynet/browser. JAYNET_BROWSER_HOME overrides it. Give separate
  users separate private state directories.
- Loopback and internal addresses are denied by default. For trusted local tests,
  JAYNET_BROWSER_ALLOW_LOOPBACK=1 restores upstream development access, including
  explicit grants to internal destinations. --no-loopback forces public-only mode.
- Close explicitly in a finally block. Default expiry is 300 seconds, selectable
  from 1 to 3600 seconds. Expiry is not a guarantee of immediate file cleanup.
- The proxy keeps request receipts and holds its CA private key in memory. It
  does not store HTTP bodies. The browser writes session records, URLs, action
  logs and snapshots to disk. Typed input is masked in the action log but can
  appear in snapshots, screenshots or URLs. Use public pages only.
- The proxy checks HTTP(S) origins and checks DNS results at connection time.
  A mixed public/internal answer fails in public mode. Bare domains grant HTTPS.
  Explicit schemes, ports and subdomain wildcards such as `*.example.org` work.
  Paths and credentials are invalid grants. Upgrades including WebSockets are
  refused. Each buffered request or response body is limited to 8 MiB.
- Chromium runs as a host process with certificate errors ignored for the
  intercepting proxy. The proxy verifies upstream TLS with WebPKI roots.
  A proxy is not an OS network sandbox. Use a trusted local account.

## JayNet integration

The development orchestrator can select this binary through `JAYNET_BROWSER_BIN`.
For interactive calls, keep HOME, XDG state and runtime directories stable and
supply the owner-scoped session name on every call. Names are limited to 128
ASCII letters, digits, dots, underscores and hyphens and must start with a
letter, digit or underscore. Opening a live name fails even with `--new`.
Use `navigate` to reuse an open page. The caller enforces owner access,
operator grants, timeouts and screenshot destinations. Anyone with access
to the same registry can list sessions.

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

The standalone renderer patch in research applies only to the experimental
renderer. Chromium remains the engine because it delivered the complete long
page in the comparison. The sample did not establish a general speed advantage.

Build the experimental renderer separately with `research/build_standalone.sh`
and run `python3 research/test_standalone.py -v`. The [follow-up results](research/RESULTS.md#standalone-renderer-follow-up)
cover the fixed text cutoff, CLI limits and live benchmark rerun. This binary
uses its own broker and policy. Keep JayNet services on the Chromium client.
