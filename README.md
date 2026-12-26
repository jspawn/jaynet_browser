# JayNet Browser

A local Chromium command-line client for named research sessions. This development
project runs independently of JayNet and the installed H5i command. It does not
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
- Upstream records traffic while the session is active. Close requests capture
  deletion. Metadata, URL logs, snapshots, screenshots and interrupted sessions may persist.
  Use public pages only. Do not enter credentials or sensitive data.
- This CLI is intended for a trusted local caller. It does not implement JayNet's
  per-user controls. The JayNet plugin still uses the installed H5i binary.
  A future adapter must map the supported verbs and enforce application policy.

## Source

Apache-2.0. The vendored sources are from [H5i v0.5.7](https://github.com/nocompiler-dev/h5i/tree/2477f02ca2eef030b20e6193e68d8a9d490fe858).
The distribution includes the upstream crates, CLI source, skills, Spec Kit
resources, license and Cargo manifests. Cargo uses the browser feature with default
features disabled. The shared library still compiles other upstream modules.
The new entry point exposes selected browser operations and the internal session
worker. The two modified upstream files are h5i-core/src/browser_session.rs
(session directory) and h5i-browser/src/policy.rs (internal network restrictions)
under vendor/h5i/crates.

[Research notes](research/RESULTS.md) compare the original CLI and the experimental
standalone renderer. The standalone patch does not apply to the Chromium client.
