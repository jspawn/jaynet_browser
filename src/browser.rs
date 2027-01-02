//! JayNet Chromium runtime. Adapted from H5i v0.5.7 src/cli/browser.rs (Apache-2.0).
use crate::{Verb, web_url};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use console::style;
use serde_json::{Value, json};

use crate::session as bs;
static SUCCESS: console::Emoji<'_, '_> = console::Emoji("✔ ", "");

/// How long `proxy` waits for the capture proxy to advertise itself.
const PROXY_READY_TIMEOUT: Duration = Duration::from_secs(15);

struct Grants {
    allow: Vec<String>,
    no_loopback: bool,
    expires_in: u64,
}

pub fn run(action: Verb, json: bool) -> anyhow::Result<()> {
    if let Verb::Read(options) = action {
        return crate::reader::run(options, json);
    }
    let root = bs::root()?;
    expire_and_stop(&root);
    let send = |id: crate::Session, args, verb, mutating| {
        page(&root, Some(&id.session), args, verb, mutating, json)
    };
    match action {
        Verb::Read(_) => unreachable!("handled before registry access"),
        Verb::Open {
            id,
            allow,
            expires_in,
            new: _,
            no_loopback,
            url,
        } => {
            let url = web_url(&url)?;
            let grants = Grants {
                allow,
                expires_in,
                no_loopback: no_loopback
                    || std::env::var("JAYNET_BROWSER_ALLOW_LOOPBACK").as_deref() != Ok("1"),
            };
            let policy = crate::policy::build(&grants.allow, &url, grants.no_loopback)?;
            if let Some(reason) = policy.check(&url.parse()?).reason() {
                anyhow::bail!("{reason}");
            }
            open(&root, url, Some(id.session), grants, json)
        }
        Verb::List => list(&root, json),
        Verb::Status(id) => status(&root, Some(&id.session), json),
        Verb::Close(id) => close(&root, &id.session, json),
        Verb::Navigate { id, url } => proxy_open(&root, &web_url(&url)?, Some(&id.session), json),
        Verb::Screenshot { id, out, full } => screenshot(&root, Some(&id.session), out, full, json),
        Verb::Snapshot {
            id,
            interactive,
            delta,
        } => {
            let session = Some(id.session);
            let mut argv = vec!["snapshot".to_string()];
            if interactive {
                argv.push("-i".into());
            }
            if delta {
                argv.push("--delta".into());
            }
            let (session_id, observed_control) = page_with(
                &root,
                session.as_deref(),
                argv.clone(),
                argv,
                "snapshot",
                false,
                json,
            )?;
            // Bind acknowledgement strictly to the captured session ID and handoff generation
            // observed before capture, never re-resolving by name after printing.
            let _ = crate::control::snapshotted_for(
                &bs::dir(&root, &session_id),
                &observed_control.since,
                observed_control.handoff_gen,
            );

            Ok(())
        }
        Verb::Click { id, target } => send(id, vec!["click".into(), target], "click", true),
        Verb::Press { id, key } => send(id, vec!["press".into(), key], "press", true),
        Verb::Type { id, target, text } => page_with(
            &root,
            Some(&id.session),
            vec!["fill".into(), target.clone(), text],
            vec!["fill".into(), target, "[redacted]".into()],
            "type",
            true,
            json,
        )
        .map(|_| ()),
        Verb::Scroll { id, by } => send(
            id,
            vec![
                "scroll".into(),
                if by < 0 { "up" } else { "down" }.into(),
                by.unsigned_abs().to_string(),
            ],
            "scroll",
            true,
        ),
        Verb::WaitFor { id, selector, text } => {
            let argv = match (selector, text) {
                (Some(sel), _) => vec!["wait".into(), sel],
                (_, Some(t)) => vec!["wait".into(), "--text".into(), t],
                _ => anyhow::bail!("missing wait condition"),
            };
            send(id, argv, "wait-for", false)
        }
    }
}
fn expire_and_stop(root: &Path) {
    for session in bs::expire_due(root).unwrap_or_default() {
        let _ = stop_engine(&session);
    }
}

fn open(
    root: &Path,
    url: String,
    name: Option<String>,
    grants: Grants,
    json_out: bool,
) -> anyhow::Result<()> {
    let session = start_proxy(root, &url, name, &grants)?;
    if let Err(error) = drive_to(root, &session, &url) {
        // Nothing half-made is left running. A session that sent nothing has
        // no evidence to keep, so its record goes too; one that did is kept.
        let mut session = session;
        let _ = stop_engine(&session);
        let sent = session
            .logs
            .requests
            .as_ref()
            .and_then(|path| std::fs::metadata(path).ok())
            .is_some_and(|meta| meta.len() > 0);
        if sent {
            bs::end(
                root,
                &mut session,
                bs::State::Died,
                "the browser could not open the page",
            );
        } else {
            let _ = bs::remove(root, &session.id);
        }
        return Err(error);
    }
    let (final_url, title, status) = read_page_meta(&session, &url, 15);
    let session = bs::update_url_if_live(root, &session.id, &final_url).unwrap_or(session);
    if json_out {
        let mut out = serde_json::to_value(&session)?;
        if let Some(obj) = out.as_object_mut() {
            obj.insert("requested_url".into(), Value::String(url));
            obj.insert("final_url".into(), Value::String(final_url));
            obj.insert("title".into(), Value::String(title));
            obj.insert(
                "status".into(),
                status.map(Value::from).unwrap_or(Value::Null),
            );
        }
        println!("{}", serde_json::to_string_pretty(&out)?);
    } else {
        println!(
            "{} browser session {} on {}",
            SUCCESS,
            label(&session),
            session.url
        );
        print_summary(&session);
    }
    Ok(())
}

/// The live session a verb acts on, or the exit that says it is gone.
fn live_session(root: &Path, selector: Option<&str>) -> bs::Session {
    match bs::resolve(root, selector) {
        Ok(session) => session,
        Err(gone) => {
            eprintln!("{gone}");
            std::process::exit(bs::EXIT_SESSION_GONE);
        }
    }
}

fn screenshot(
    root: &Path,
    selector: Option<&str>,
    path: PathBuf,
    full: bool,
    json: bool,
) -> anyhow::Result<()> {
    let session = live_session(root, selector);
    let absolute = std::path::absolute(&path)?;
    let mut argv = vec!["screenshot".to_string(), absolute.display().to_string()];
    if full {
        argv.push("--full".into());
    }
    let target = crate::output::scrub_text(&path.display().to_string());
    begin_page_action(&session, "screenshot", Some(&target))?;
    let outcome = run_agent_browser(&session, &argv);
    record_page_action(
        &session,
        "screenshot",
        Some(&target),
        outcome.as_ref().err(),
    );
    let (output, _) = outcome?;
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "ok": true,
                "session": session.id,
                "path": target,
                "output": output,
            }))?
        );
    } else {
        println!("{} {}", SUCCESS, target);
    }
    Ok(())
}

fn stamp_millis() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn label(session: &bs::Session) -> String {
    match &session.name {
        Some(name) => format!("{name} ({})", session.id),
        None => session.id.clone(),
    }
}

fn executable_on_path(name: &str) -> Option<PathBuf> {
    std::env::var_os("PATH")
        .into_iter()
        .flat_map(|paths| std::env::split_paths(&paths).collect::<Vec<_>>())
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
}

/// The agent-browser this machine has, checked by running it.
/// Where agent-browser is: on `PATH`, or where its installers put it.
fn find_agent_browser() -> Option<PathBuf> {
    executable_on_path("agent-browser").or_else(|| {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        home.iter()
            .flat_map(|dir| {
                [
                    dir.join(".cargo/bin/agent-browser"),
                    dir.join(".local/bin/agent-browser"),
                ]
            })
            .chain(
                [
                    "/usr/local/bin/agent-browser",
                    "/usr/bin/agent-browser",
                    "/opt/homebrew/bin/agent-browser",
                ]
                .map(PathBuf::from),
            )
            .find(|path| path.is_file())
    })
}

fn proxy_agent_browser() -> anyhow::Result<PathBuf> {
    let path =
        find_agent_browser().ok_or_else(|| anyhow::anyhow!("agent-browser is required on PATH"))?;
    let version = bounded(browser_command(&path).arg("--version"), None, 5).map_err(|e| {
        anyhow::anyhow!(
            "found agent-browser at {}, but it could not be executed ({e}).\n\n  \
             Repair or reinstall it, then retry. Nothing was started.",
            path.display()
        )
    })?;
    if !version.status.success() {
        let detail = String::from_utf8_lossy(&version.stderr);
        // agent-browser is a Node script; a missing `node` is the usual reason.
        if detail.contains("node") && detail.contains("No such file") {
            anyhow::bail!(
                "agent-browser is installed at {}, but Node.js is not on PATH, so it cannot \
                 run.\n\n  Install Node.js (or add it to PATH), then retry. Nothing was started.",
                path.display()
            );
        }
        anyhow::bail!(
            "found agent-browser at {}, but `agent-browser --version` exited with {}: {}\n\n  \
             Repair or reinstall it, then retry. Nothing was started.",
            path.display(),
            version.status,
            crate::output::scrub_text(detail.trim())
        );
    }
    let reported = String::from_utf8_lossy(&version.stdout);
    if let Some(found) = agent_browser_version(&reported)
        && found < MIN_AGENT_BROWSER
    {
        let (major, minor, patch) = found;
        anyhow::bail!(
            "agent-browser {major}.{minor}.{patch} is installed at {}, and JayNet Browser needs {}.{}.0 or \
             newer (it hands every command over as a stdin batch).\n\n  \
             Upgrade it, then retry. Nothing was started:\n    \
             npm install -g agent-browser@latest",
            path.display(),
            MIN_AGENT_BROWSER.0,
            MIN_AGENT_BROWSER.1,
        );
    }
    Ok(path)
}

/// The oldest agent-browser whose `batch` reads a JSON array of commands from
/// stdin, which is how every command is handed over.
const MIN_AGENT_BROWSER: (u32, u32, u32) = (0, 25, 0);

/// `agent-browser 0.39.1` as numbers. `None` for a shape this does not know,
/// which is not refused: a version it cannot read is not one it knows is old.
fn agent_browser_version(reported: &str) -> Option<(u32, u32, u32)> {
    let word = reported
        .split_whitespace()
        .find(|w| w.chars().next().is_some_and(|c| c.is_ascii_digit()))?;
    let mut parts = word.split(['.', '-']).map(|p| p.parse::<u32>());
    Some((
        parts.next()?.ok()?,
        parts.next()?.ok()?,
        parts.next().and_then(Result::ok).unwrap_or(0),
    ))
}

fn host_proxy_chromium_tls() -> anyhow::Result<bs::ChromiumTls> {
    if cfg!(target_os = "linux") || cfg!(target_os = "macos") {
        Ok(bs::ChromiumTls::IgnoreHttpsErrors)
    } else {
        anyhow::bail!(
            "a JayNet Browser session drives a proxied Chromium on Linux and macOS. This platform \
             is neither, so nothing was started."
        )
    }
}

/// The agent-browser arguments that point it at this proxy. The loopback
/// bypass rule keeps Chromium from skipping the proxy for localhost.
fn agent_browser_proxy_args(proxy_url: &str) -> Vec<String> {
    vec![
        "--proxy".into(),
        proxy_url.into(),
        "--ignore-https-errors".into(),
        "--args".into(),
        "--proxy-bypass-list=<-loopback>".into(),
    ]
}
fn start_proxy(
    root: &Path,
    url: &str,
    name: Option<String>,
    grants: &Grants,
) -> anyhow::Result<bs::Session> {
    if !is_web_url(url) {
        anyhow::bail!("a browser session needs an http:// or https:// target, not {url:?}");
    }
    // Every external-tool check before allocating a session id, creating a
    // CA, or spawning the proxy. A missing browser must leave no half-session.

    let trust = host_proxy_chromium_tls()?;
    proxy_agent_browser()?;

    // Serialize name reservation through publication of the registry record.
    let registry = std::fs::File::open(bs::sessions_dir(root)?)?;
    registry.lock()?;
    if let Some(name) = &name
        && let Some(existing) = bs::find_by_name(root, name)
    {
        anyhow::bail!(
            "browser session `{name}` is already open as {}. Close it first or choose another name.",
            existing.id
        );
    }

    let id = bs::new_id(root)?;
    let dir = bs::dir(root, &id);
    let ready = dir.join("ready");
    let proxy_file = dir.join("proxy");
    let ca_cert = dir.join("proxy-ca.pem");
    let log_path = dir.join("proxy.log");
    std::fs::File::create(dir.join(bs::ACTIONS_FILE))?;

    let mut allow = grants.allow.clone();
    allow.push(url::Url::parse(url)?.origin().ascii_serialization());
    let now = chrono::Utc::now();
    let expires_at = Some(
        (now + chrono::Duration::seconds(grants.expires_in as i64))
            .to_rfc3339_opts(chrono::SecondsFormat::Micros, true),
    );

    let mut command = browser_command(std::env::current_exe()?);
    if name.is_none() {
        command.env("JAYNET_ONESHOT_PARENT", std::process::id().to_string());
    }
    command
        .env(
            "JAYNET_BROWSER_ALLOW_LOOPBACK",
            if grants.no_loopback { "0" } else { "1" },
        )
        .arg("__capture-proxy")
        .arg("--target")
        .arg(url)
        .arg("--ready-file")
        .arg(&ready)
        .arg("--proxy-file")
        .arg(&proxy_file)
        .arg("--ca-cert")
        .arg(&ca_cert)
        .arg("--receipts")
        .arg(dir.join(bs::RECEIPTS_FILE));
    for origin in &grants.allow {
        command.arg("--allow").arg(origin);
    }

    if grants.no_loopback {
        command.arg("--no-loopback");
    }

    if let Some(at) = &expires_at {
        command.arg("--expires-at").arg(at);
    }
    let log = std::fs::File::create(&log_path)?;
    command
        .stdin(Stdio::null())
        .stdout(Stdio::from(log.try_clone()?))
        .stderr(Stdio::from(log));
    detach(&mut command);
    let mut child = command.spawn()?;
    let pid = child.id();
    // Reap a worker if readiness or registry publication fails.
    let result = (|| -> anyhow::Result<bs::Session> {
        let deadline = Instant::now() + PROXY_READY_TIMEOUT;
        while !(ready.is_file() && proxy_file.is_file() && ca_cert.is_file()) {
            if let Some(status) = child.try_wait()? {
                let why = std::fs::read_to_string(&log_path).unwrap_or_default();
                anyhow::bail!(
                    "the capture proxy exited with {status}: {}",
                    crate::output::scrub_text(why.trim())
                );
            }
            if Instant::now() >= deadline {
                anyhow::bail!(
                    "the capture proxy did not become ready within {} seconds",
                    PROXY_READY_TIMEOUT.as_secs()
                );
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let proxy_url = std::fs::read_to_string(&proxy_file)?.trim().to_string();
        // Fixed now, for every later call: see `session_browser_args`.
        std::fs::write(
            dir.join(BROWSER_ARGS_FILE),
            serde_json::to_vec(&agent_browser_proxy_args(&proxy_url))?,
        )?;
        let session = bs::Session {
            id: id.clone(),
            name,
            project: None,
            engine: bs::Engine::Chromium,
            placement: bs::Placement::Host,
            lane: bs::Lane::ProxyObserved,
            url: url.to_string(),
            started_at: now.to_rfc3339_opts(chrono::SecondsFormat::Micros, true),
            expires_at,
            storage: bs::Storage::Ephemeral,
            policy_digest: host_policy_digest(&allow, grants.no_loopback),
            scope_digest: String::new(),

            identity: "agent-browser/chromium".into(),
            identity_digest: String::new(),
            restored_from: None,
            state: bs::State::Live,
            ended_at: None,
            end_reason: None,
            confinement: bs::Confinement::None {
                why: "agent-browser and Chromium run as ordinary host processes".into(),
            },
            enclosing_box: None,
            control: bs::Control {
                channel: bs::Channel::Port,
                file: None,
                witness: Some(proxy_file),
                pid: Some(pid),
            },
            logs: bs::Logs {
                actions: Some(dir.join(bs::ACTIONS_FILE)),
                requests: Some(dir.join(bs::RECEIPTS_FILE)),
            },
            permissive_cors: false,
            proxy: Some(bs::Proxy {
                url: proxy_url,
                ca_cert,
                chromium_tls: trust,
            }),
        };
        bs::write(root, &session)?;

        Ok(session)
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
        let _ = bs::remove(root, &id);
    }
    result
}

/// The agent-browser session name a proxy session's browser runs under.
fn proxy_browser_session(id: &str) -> String {
    // Preserve the daemon name so upgrades can reuse and close existing sessions.
    format!("h5i-{id}")
}

/// Run one agent-browser command against a session's Chromium and hand back its
/// stdout. The proxy flags go on every call, so a relaunch is proxied too.
///
/// The command goes as a `batch` on stdin, never in argv: agent-browser reads
/// flags anywhere in its argv, so a selector or a script that looks like
/// `--proxy` would be taken as one, and a credential there is readable by any
/// local process. In a batch every element is an argument.
fn run_agent_browser(
    session: &bs::Session,
    command_argv: &[String],
) -> anyhow::Result<(String, bool)> {
    run_agent_browser_bounded(session, command_argv, 45)
}

fn run_agent_browser_bounded(
    session: &bs::Session,
    command_argv: &[String],
    timeout_s: u64,
) -> anyhow::Result<(String, bool)> {
    for (i, arg) in command_argv.iter().enumerate().skip(1) {
        let fixed = matches!(
            (command_argv[0].as_str(), arg.as_str()),
            ("snapshot", "-i" | "--delta") | ("screenshot", "--full")
        ) || (command_argv[0] == "wait" && command_argv.len() == 3 && i == 1);
        anyhow::ensure!(
            fixed || !arg.trim_start().starts_with('-'),
            "Flag-like argument refused"
        );
    }
    if command_argv.len() == 2 && command_argv[0] == "wait" {
        anyhow::ensure!(
            !command_argv[1].trim().bytes().all(|b| b.is_ascii_digit()),
            "Expected a selector"
        );
    }
    if session.proxy.is_none() {
        anyhow::bail!("session {} has no Chromium proxy", session.id);
    }
    let agent_browser = proxy_agent_browser()?;
    let mut command = browser_command(&agent_browser);
    command
        .arg("--session")
        .arg(proxy_browser_session(&session.id))
        .args(session_browser_args(session))
        .args(["batch", "--bail"])
        // Its own colours would reach the scrub as control characters.
        .env("NO_COLOR", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = bounded(
        &mut command,
        Some(json!([command_argv]).to_string().as_bytes()),
        timeout_s,
    )?;
    // What a page composed, on its way to a terminal and a model: escapes and
    // control characters go, the same as from every other reply.
    let (stdout, limited) = crate::output::clean(&String::from_utf8_lossy(&output.stdout));
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        anyhow::bail!(
            "agent-browser {} failed for session {}: {}{}{}",
            command_argv.first().map(String::as_str).unwrap_or(""),
            session.id,
            crate::output::scrub_text(stderr.trim()),
            if stdout.trim().is_empty() {
                String::new()
            } else {
                format!("\n{}", stdout.trim())
            },
            sandbox_hint(&stderr),
        );
    }
    Ok((stdout, limited))
}

/// A page verb: one agent-browser call on the session's Chromium, recorded.
fn page(
    root: &Path,
    selector: Option<&str>,
    ab_argv: Vec<String>,
    label: &str,
    mutating: bool,
    json: bool,
) -> anyhow::Result<()> {
    let shown = ab_argv.clone();
    page_with(root, selector, ab_argv, shown, label, mutating, json).map(|_| ())
}

/// The same, given how to run it and the argv to record (`shown`, which has
/// placeholders where the run has credentials). Checks the control lock,
/// records the verb before it acts, masks every session credential out of
/// what comes back, and keeps the output in the session's artifacts.
/// Returns the resolved session ID and the control state observed before capture.
fn page_with(
    root: &Path,
    selector: Option<&str>,
    run: Vec<String>,
    shown: Vec<String>,
    label: &str,
    mutating: bool,
    json: bool,
) -> anyhow::Result<(String, crate::control::Control)> {
    let session = live_session(root, selector);
    let dir = bs::dir(root, &session.id);
    let observed_control = crate::control::read(&dir);
    if let Some(explanation) = crate::control::check(&dir, mutating).explain() {
        anyhow::bail!("{explanation}");
    }
    // Everything after the verb, so the audit reads `scroll down 200` rather
    // than `scroll down`.
    let target = (shown.len() > 1).then(|| shown[1..].join(" "));
    begin_page_action(&session, label, target.as_deref())?;
    let outcome = run_agent_browser(&session, &run).map(|(out, _)| out);
    record_page_action(&session, label, target.as_deref(), outcome.as_ref().err());
    let stdout = outcome?;
    let recorded = record_browser_observation(root, &session, label, &shown, &stdout);
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "ok": true,
                "session": session.id,
                "verb": label,
                "output": stdout,
                "artifact": recorded.as_ref().map(|p| p.display().to_string()),
            }))?
        );
    } else {
        print!("{stdout}");
        if !stdout.ends_with('\n') {
            println!();
        }
        if let Some(p) = &recorded {
            eprintln!("  (recorded to {})", p.display());
        }
    }
    Ok((session.id, observed_control))
}

/// The action-log row a page verb writes before it acts. No record, no action,
/// as on the control channel.
fn begin_page_action(
    session: &bs::Session,
    verb: &str,
    target: Option<&str>,
) -> anyhow::Result<()> {
    let row = json!({"phase": "request", "verb": verb, "target": target, "via": "agent-browser"});
    append_action_row(session, row)
        .map_err(|e| anyhow::anyhow!("refusing to act: the action could not be recorded: {e}"))
}

/// The row after it acted. Best effort: the browser has already acted.
fn record_page_action(
    session: &bs::Session,
    verb: &str,
    target: Option<&str>,
    error: Option<&anyhow::Error>,
) {
    let row = json!({
        "phase": "result",
        "verb": verb,
        "target": target,
        "ok": error.is_none(),
        "error": error.map(|e| crate::output::scrub_text(&e.to_string())),
        "via": "agent-browser",
    });
    let _ = append_action_row(session, row);
}

/// Append each action in one write.
fn append_action_row(session: &bs::Session, mut row: Value) -> std::io::Result<()> {
    use std::io::Write as _;
    let Some(path) = &session.logs.actions else {
        return Ok(());
    };
    row["at"] = json!(chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true));
    let mut file = std::fs::OpenOptions::new().append(true).open(path)?;
    file.write_all(format!("{row}\n").as_bytes())
}

/// Keep a DOM/console observation beside the session's HTTP capture, so it is
/// evidence the session holds rather than output the agent saw once. Best
/// effort: a failure to write is not a failure to observe.
fn record_browser_observation(
    root: &Path,
    session: &bs::Session,
    label: &str,
    ab_argv: &[String],
    output: &str,
) -> Option<PathBuf> {
    let dir = bs::dir(root, &session.id).join("artifacts");
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(format!(
        "{label}-{}-{:016x}.txt",
        stamp_millis(),
        fastrand::u64(..)
    ));
    let header = format!(
        "# jaynet-browser browser {} ({})\n\n",
        label,
        crate::output::scrub_text(&ab_argv.join(" "))
    );
    std::fs::write(&path, format!("{header}{output}")).ok()?;
    Some(path)
}

/// Best-effort shutdown of the agent-browser daemon a session started. Nothing
/// else reaps it, so closing the session must, or a scan leaves a headless
/// Chromium resident.
pub(crate) fn close_proxy_browser(session: &bs::Session) {
    if session.proxy.is_none() {
        return;
    }
    let Some(agent_browser) = find_agent_browser() else {
        return;
    };
    // Only a session agent-browser has: `close` on one it does not know starts
    // a daemon to say so, and a session with no browser would leave one behind.
    let name = proxy_browser_session(&session.id);
    if !agent_browser_sessions(&agent_browser).contains(&name) {
        return;
    }
    let _ = bounded(
        browser_command(agent_browser)
            .arg("--session")
            .arg(name)
            .args(session_browser_args(session))
            .arg("close")
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
        None,
        10,
    );
}

/// Where a session keeps the agent-browser launch flags it started with.
const BROWSER_ARGS_FILE: &str = "agent-browser.args";

/// The agent-browser flags this session's browser was launched with, the same
/// on every later call. agent-browser treats a call whose launch options
/// differ from its daemon's as a different browser and starts a fresh one,
/// so recomputing them from a changed `AGENT_BROWSER_ARGS` would drop the
/// page mid-session, and a `close` would start a browser to close.
fn session_browser_args(session: &bs::Session) -> Vec<String> {
    let Some(proxy) = &session.proxy else {
        return Vec::new();
    };
    session
        .control
        .witness
        .as_ref()
        .and_then(|control| control.parent())
        .and_then(|dir| std::fs::read(dir.join(BROWSER_ARGS_FILE)).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_else(|| agent_browser_proxy_args(&proxy.url))
}

fn sandbox_hint(stderr: &str) -> String {
    let lower = stderr.to_ascii_lowercase();
    if lower.contains("no usable sandbox")
        || lower.contains("sandboxhelper")
        || lower.contains("setuid sandbox")
    {
        "\nCheck the Chromium sandbox configuration for this account.".into()
    } else {
        String::new()
    }
}

/// Drive a session's Chromium to a URL.
///
/// Only `http(s)`, and `about:blank`: a `file:`, `javascript:` or `data:` URL
/// never passes the session's proxy, so it would be neither checked nor
/// recorded, and `file:` reads this machine's files into the page.
fn drive_to(root: &Path, session: &bs::Session, url: &str) -> anyhow::Result<()> {
    drive_to_bounded(root, session, url, 45)
}

fn drive_to_bounded(
    root: &Path,
    session: &bs::Session,
    url: &str,
    timeout_s: u64,
) -> anyhow::Result<()> {
    if !is_web_url(url) && !url.trim().eq_ignore_ascii_case("about:blank") {
        anyhow::bail!(
            "a session goes to http:// and https:// URLs, not {url:?}: anything else never \
             passes its proxy, so it would be neither checked against the session's policy nor \
             recorded"
        );
    }
    let dir = bs::dir(root, &session.id);
    if let Some(explanation) = crate::control::check(&dir, true).explain() {
        anyhow::bail!("{explanation}");
    }
    begin_page_action(session, "navigate", Some(url))?;
    let outcome =
        run_agent_browser_bounded(session, &["open".to_string(), url.to_string()], timeout_s);
    record_page_action(session, "navigate", Some(url), outcome.as_ref().err());
    outcome.map(|_| ())
}

/// `navigate` and `proxy-open`: drive the session's Chromium to a URL.
fn proxy_open(
    root: &Path,
    url: &str,
    selector: Option<&str>,
    json_out: bool,
) -> anyhow::Result<()> {
    let session = live_session(root, selector);
    drive_to(root, &session, url)?;
    let (final_url, title, status) = read_page_meta(&session, url, 15);
    let session = bs::update_url_if_live(root, &session.id, &final_url)?;
    if json_out {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "ok": true,
                "session": session.id,
                "url": final_url,
                "requested_url": url,
                "title": title,
                "status": status,
            }))?
        );
    } else {
        println!(
            "{} opened {} through session {}",
            SUCCESS,
            final_url,
            label(&session)
        );
    }
    Ok(())
}

/// Whether a target is fetched over the network, judged by its scheme alone.
fn is_web_url(target: &str) -> bool {
    let target = target.trim_start();
    ["http://", "https://"].iter().any(|scheme| {
        target.len() > scheme.len()
            && target
                .get(..scheme.len())
                .is_some_and(|s| s.eq_ignore_ascii_case(scheme))
    })
}

/// The digest of what a session was allowed to do.
fn host_policy_digest(allow: &[String], no_loopback: bool) -> String {
    use sha2::{Digest, Sha256};
    let mut allow = allow.to_vec();
    allow.sort();

    let material = format!(
        "proxy\nallow={}\nloopback={}\n",
        allow.join(","),
        !no_loopback
    );
    format!("sha256:{:x}", Sha256::digest(material.as_bytes()))
}

fn list(root: &Path, json: bool) -> anyhow::Result<()> {
    let sessions: Vec<bs::Session> = bs::list(root)?
        .into_iter()
        .filter(|s| s.state.is_live())
        .collect();

    if json {
        println!("{}", serde_json::to_string_pretty(&sessions)?);
        return Ok(());
    }
    if sessions.is_empty() {
        println!("No active browser sessions.");
        return Ok(());
    }
    println!(
        "  {:<14}  {:<10}  {:<8}  {:<9}  {:<15}  URL",
        "SESSION", "ID", "STATE", "PLACED", "LANE"
    );
    for session in sessions {
        let state = match session.state {
            bs::State::Live => style(session.state.as_str()).green(),
            bs::State::Closed => style(session.state.as_str()).dim(),
            _ => style(session.state.as_str()).yellow(),
        };
        let shown = session.name.as_deref().unwrap_or("-");
        println!(
            "  {:<14}  {:<10}  {:<8}  {:<9}  {:<15}  {}",
            style(shown).cyan(),
            style(&session.id).dim(),
            state,
            session.placement.as_str(),
            session.lane.as_str(),
            session.url
        );
    }
    Ok(())
}

fn status(root: &Path, selector: Option<&str>, json: bool) -> anyhow::Result<()> {
    // Not `resolve`: a status on a session that has ended is exactly the
    // question worth answering, so this reads the record rather than refusing.
    let mut session = resolve_for_reading(root, selector)?;
    let id = &session.id.clone();
    // Reading status is the moment to notice a death and write it down.
    if session.state.is_live() && !session.probe() {
        close_proxy_browser(&session);
        bs::end(
            root,
            &mut session,
            bs::State::Died,
            "the session's proxy stopped answering",
        );
    }

    if json {
        let control = crate::control::read(&bs::dir(root, id));
        let mut value = serde_json::to_value(&session)?;
        value["control_lock"] = serde_json::to_value(&control)?;

        println!("{}", serde_json::to_string_pretty(&value)?);
        return Ok(());
    }
    match &session.name {
        Some(name) => println!(
            "  session  : {} ({})",
            style(name).cyan(),
            style(&session.id).dim()
        ),
        None => println!("  session  : {}", style(&session.id).cyan()),
    }
    print_summary(&session);
    let lock = crate::control::read(&bs::dir(root, id));
    println!(
        "  control  : {} (since {})",
        style(lock.holder.as_str()).cyan(),
        lock.since
    );
    if lock.needs_resnapshot {
        println!(
            "  {}    the agent's @refs are stale — re-snapshot before acting \
             (`jaynet-browser browser snapshot`)",
            style("stale").yellow()
        );
    }

    if let Some(reason) = &session.end_reason {
        println!("  ended    : {} — {}", session.state.as_str(), reason);
    }
    Ok(())
}

/// Denied requests do not count: Chromium's own background traffic keeps
/// arriving (and being refused) whether or not the target's does.
fn last_allowed_request(path: &Path) -> Option<chrono::DateTime<chrono::Utc>> {
    let text = std::fs::read_to_string(path).ok()?;
    text.lines().rev().find_map(|line| {
        let record: Value = serde_json::from_str(line).ok()?;
        if record.get("allowed").and_then(Value::as_bool) != Some(true) {
            return None;
        }
        let at = record.get("at").and_then(Value::as_str)?;
        chrono::DateTime::parse_from_rfc3339(at)
            .ok()
            .map(|at| at.with_timezone(&chrono::Utc))
    })
}

fn print_proxy_capture_age(session: &bs::Session) {
    if let Some(at) = session
        .logs
        .requests
        .as_deref()
        .and_then(last_allowed_request)
    {
        println!("  last     : {at}");
    }
}

fn print_summary(session: &bs::Session) {
    println!("  url      : {}", session.url);
    // One sentence, from the record, so the summary and the audit cannot say
    // different things about the same session.
    let placed = session.where_it_ran();
    match (&session.placement, session.confinement.is_confined()) {
        (bs::Placement::Box { .. }, _) => println!("  placed   : {}", style(&placed).cyan()),
        (_, true) => println!("  placed   : {}", style(&placed).green()),
        (_, false) => println!("  placed   : {}", style(&placed).yellow()),
    }
    // The honest half of the product, printed every time rather than claimed
    // once in a README: what this session's network record actually is.
    let lane = match session.lane {
        bs::Lane::EngineClaimed => style("engine-claimed").yellow(),
        bs::Lane::HostObserved => style("host-observed").green(),
        bs::Lane::ProxyObserved => style("proxy-observed").green(),
    };
    println!(
        "  requests : {} ({})",
        lane,
        match session.lane {
            bs::Lane::EngineClaimed =>
                "fail-closed, and the engine's own account of what it fetched",
            bs::Lane::HostObserved => "also seen at the box's boundary, outside the engine",
            bs::Lane::ProxyObserved => {
                "captured at the JayNet proxy; the external browser itself is not confined"
            }
        }
    );
    if session
        .proxy
        .as_ref()
        .is_some_and(|proxy| proxy.chromium_tls == bs::ChromiumTls::IgnoreHttpsErrors)
    {
        println!(
            "  tls      : {} — Chromium accepts every certificate error for this session",
            style("ignore-https-errors").yellow()
        );
    }
    if let (Some(_), bs::State::Live) = (&session.proxy, &session.state) {
        print_proxy_capture_age(session);
    }
    if let Some(project) = &session.project {
        println!("  project  : {project}");
    }
    println!("  policy   : {}", session.policy_digest);
    if !session.scope_digest.is_empty() {
        println!("  scope    : {}", session.scope_digest);
    }
    // Named, not left to the digest: a digest says two sessions differ, and
    // this is the difference that changes what a finding means.
    if session.permissive_cors {
        println!(
            "  cors     : {} — a page here may send this session's credentials \
             cross-origin with `no-cors`, as a browser does",
            style("permissive (--permissive-cors)").yellow()
        );
    }
    if let Some(from) = &session.restored_from {
        println!("  storage  : inherited from {from}");
    }
    if let Some(expires) = &session.expires_at {
        println!("  expires  : {expires}");
    }
}

pub(crate) fn resolve_for_reading(
    root: &Path,
    selector: Option<&str>,
) -> anyhow::Result<bs::Session> {
    match bs::resolve(root, selector) {
        Ok(session) => Ok(session),
        Err(bs::SessionGone::Ended { id, .. }) => Ok(bs::read(root, &id)?),
        Err(gone) => match selector.and_then(|name| bs::find_ended_by_name(root, name)) {
            Some(ended) => Ok(ended),
            None => anyhow::bail!("{gone}"),
        },
    }
}

fn close(root: &Path, name: &str, json: bool) -> anyhow::Result<()> {
    let mut session = resolve_for_reading(root, Some(name))?;
    if session.state.is_live() {
        stop_engine(&session)?;
        bs::end(root, &mut session, bs::State::Closed, "closed by the user");
    } else {
        close_proxy_browser(&session);
    }
    let store = bs::dir(root, &session.id).join(bs::MESSAGES_DIR);
    if let Err(e) = std::fs::remove_dir_all(store)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        return Err(e.into());
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&session)?);
    } else {
        println!("Closed {}", label(&session));
    }
    Ok(())
}
fn stop_engine(session: &bs::Session) -> anyhow::Result<()> {
    if let Some(pid) = session.control.pid
        && process_is_ours(pid, session)
    {
        kill(pid);
    }
    close_proxy_browser(session);
    Ok(())
}
#[cfg(unix)]
fn detach(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
}

#[cfg(not(unix))]
fn detach(_command: &mut Command) {}

/// Whether a recorded pid is still a JayNet session process, not one the system
/// reused the number for after it ended. Linux can say; elsewhere it is
/// assumed, as before.
pub(crate) fn process_is_ours(pid: u32, session: &bs::Session) -> bool {
    if !(2..=i32::MAX as u32).contains(&pid) {
        return false;
    }
    match std::fs::read(format!("/proc/{pid}/cmdline")) {
        Ok(cmdline) => {
            let args: Vec<_> = cmdline.split(|b| *b == 0).collect();
            args.get(1).copied() == Some(b"__capture-proxy".as_slice())
                && session.control.witness.as_ref().is_some_and(|path| {
                    args.windows(2).any(|pair| {
                        pair[0] == b"--proxy-file" && pair[1] == path.as_os_str().as_encoded_bytes()
                    })
                })
        }
        Err(_) => !cfg!(target_os = "linux"),
    }
}

#[cfg(unix)]
fn kill(pid: u32) {
    if !(2..=i32::MAX as u32).contains(&pid) {
        return;
    }
    unsafe {
        libc::kill(pid as libc::pid_t, libc::SIGTERM);
    }
}

#[cfg(not(unix))]
fn kill(_pid: u32) {}
fn agent_browser_sessions(agent_browser: &Path) -> Vec<String> {
    let Ok(output) = bounded(
        browser_command(agent_browser)
            .args(["session", "list", "--json"])
            .stdin(Stdio::null())
            .stderr(Stdio::null()),
        None,
        5,
    ) else {
        return Vec::new();
    };
    let listed: Value = serde_json::from_slice(&output.stdout).unwrap_or_default();
    listed["data"]["sessions"]
        .as_array()
        .map(|names| {
            names
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn browser_command(path: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut cmd = Command::new(path);
    cmd.env_clear();
    for key in [
        "PATH",
        "HOME",
        "LANG",
        "XDG_RUNTIME_DIR",
        "XDG_STATE_HOME",
        "AGENT_BROWSER_EXECUTABLE_PATH",
    ] {
        if let Some(value) = std::env::var_os(key) {
            cmd.env(key, value);
        }
    }
    cmd
}

pub(crate) struct ReadOnceOutput {
    pub snapshot: String,
    pub limited: bool,
    pub url: String,
    pub title: String,
    pub status: Option<u16>,
}

fn unquote_scalar(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Ok(Value::String(s)) = serde_json::from_str::<Value>(trimmed) {
        return s;
    }
    trimmed.to_string()
}

fn last_document_status(receipts_path: Option<&Path>, final_url: &str) -> Option<u16> {
    let text = std::fs::read_to_string(receipts_path?).ok()?;
    let target = final_url.split('#').next().unwrap_or(final_url);
    let mut exact_match: Option<u16> = None;
    let mut fallback_doc: Option<u16> = None;
    for line in text.lines() {
        let Ok(row) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if row.get("phase").and_then(Value::as_str) != Some("response")
            || row.get("allowed").and_then(Value::as_bool) != Some(true)
            || row.get("initiator").and_then(Value::as_str) != Some("document")
        {
            continue;
        }
        let Some(status) = row
            .get("status")
            .and_then(Value::as_u64)
            .and_then(|v| u16::try_from(v).ok())
        else {
            continue;
        };
        let row_url = row.get("url").and_then(Value::as_str).unwrap_or("");
        if row_url.split('#').next().unwrap_or(row_url) == target {
            exact_match = Some(status);
        }
        if !(300..400).contains(&status) {
            fallback_doc = Some(status);
        }
    }
    exact_match.or(fallback_doc)
}

fn read_page_meta(
    session: &bs::Session,
    requested_url: &str,
    timeout_s: u64,
) -> (String, String, Option<u16>) {
    let meta_timeout = timeout_s.min(15).max(5);
    let final_url = run_agent_browser_bounded(
        session,
        &["get".to_string(), "url".to_string()],
        meta_timeout,
    )
    .ok()
    .map(|(out, _)| unquote_scalar(&out))
    .filter(|u| is_web_url(u))
    .unwrap_or_else(|| requested_url.to_string());

    let title = run_agent_browser_bounded(
        session,
        &["get".to_string(), "title".to_string()],
        meta_timeout,
    )
    .ok()
    .map(|(out, _)| unquote_scalar(&out))
    .unwrap_or_default();

    let nav_status = run_agent_browser_bounded(
        session,
        &[
            "eval".to_string(),
            "(() => { const n = performance.getEntriesByType('navigation')[0]; \
             return n && typeof n.responseStatus === 'number' && n.responseStatus >= 100 \
             ? String(n.responseStatus) : ''; })()"
                .to_string(),
        ],
        meta_timeout,
    )
    .ok()
    .and_then(|(out, _)| unquote_scalar(&out).trim().parse::<u16>().ok())
    .filter(|&code| (100..600).contains(&code));

    let status =
        nav_status.or_else(|| last_document_status(session.logs.requests.as_deref(), &final_url));
    (final_url, title, status)
}

/// Keep one-shot reads out of the caller's interactive registry. Avoid
/// live_session here because it exits the process on an expired session.
pub(crate) fn read_once(
    url: &str,
    allow: &[String],
    public_only: bool,
    timeout_s: u64,
) -> anyhow::Result<ReadOnceOutput> {
    let home = tempfile::Builder::new().prefix("jaynet-read-").tempdir()?;
    let nav_timeout = timeout_s.max(1);
    let meta_timeout = timeout_s.min(10).max(5);
    let snap_timeout = timeout_s.min(15).max(5);
    let session = start_proxy(
        home.path(),
        url,
        None,
        &Grants {
            allow: allow.to_vec(),
            no_loopback: public_only,
            expires_in: timeout_s.saturating_add(30).max(45),
        },
    )?;
    let result = drive_to_bounded(home.path(), &session, url, nav_timeout).and_then(|()| {
        let (final_url, title, status) = read_page_meta(&session, url, meta_timeout);
        let (snapshot, limited) =
            run_agent_browser_bounded(&session, &["snapshot".to_string()], snap_timeout)?;
        Ok(ReadOnceOutput {
            snapshot,
            limited,
            url: final_url,
            title,
            status,
        })
    });
    let stop_res = stop_engine(&session);
    match result {
        Ok(out) => {
            stop_res?;
            Ok(out)
        }
        Err(err) => Err(err),
    }
}

// File-backed I/O keeps inherited pipes from blocking wait after a daemon forks.
pub(crate) fn bounded(
    cmd: &mut Command,
    input: Option<&[u8]>,
    seconds: u64,
) -> std::io::Result<std::process::Output> {
    use std::io::{Read, Seek, Write};
    let mut stdin = tempfile::tempfile()?;
    stdin.write_all(input.unwrap_or_default())?;
    stdin.rewind()?;
    let mut stdout = tempfile::tempfile()?;
    let mut stderr = tempfile::tempfile()?;
    cmd.stdin(stdin)
        .stdout(stdout.try_clone()?)
        .stderr(stderr.try_clone()?);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd.spawn()?;
    let start = std::time::Instant::now();
    const MAX: u64 = 8 * 1024 * 1024;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if start.elapsed().as_secs() >= seconds
            || stdout.metadata()?.len() > MAX
            || stderr.metadata()?.len() > MAX
        {
            #[cfg(unix)]
            unsafe {
                libc::kill(-(child.id() as i32), libc::SIGKILL);
            }
            let _ = child.kill();
            let _ = child.wait();
            return Err(std::io::Error::other(
                "browser time or output limit exceeded",
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    let read = |file: &mut std::fs::File| -> std::io::Result<Vec<u8>> {
        file.rewind()?;
        let mut buf = Vec::new();
        file.take(MAX + 1).read_to_end(&mut buf)?;
        if buf.len() as u64 > MAX {
            return Err(std::io::Error::other("browser output limit exceeded"));
        }
        Ok(buf)
    };
    Ok(std::process::Output {
        status,
        stdout: read(&mut stdout)?,
        stderr: read(&mut stderr)?,
    })
}

#[test]
fn url_prefix_is_unicode_safe() {
    assert!(!is_web_url("ééééé"));
}
