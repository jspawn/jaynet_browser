//! Adapted for JayNet Browser from H5i v0.5.7 (Apache-2.0). See NOTICE.
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const EXIT_SESSION_GONE: i32 = 69;

const SESSIONS: &str = "sessions";

pub const RECORD: &str = "session.json";

pub const RECEIPTS_FILE: &str = "requests.jsonl";

pub const ACTIONS_FILE: &str = "actions.jsonl";

pub const MESSAGES_DIR: &str = "messages";

pub const ARTIFACTS_DIR: &str = "artifacts";

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Engine {
    H5iLight,
    Chromium,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Placement {
    Host,
    Box { name: String },
}

impl Placement {
    pub fn as_str(&self) -> &str {
        match self {
            Placement::Host => "none",
            Placement::Box { .. } => "box",
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Lane {
    EngineClaimed,
    HostObserved,
    ProxyObserved,
}

impl Lane {
    pub fn as_str(self) -> &'static str {
        match self {
            Lane::EngineClaimed => "engine-claimed",
            Lane::HostObserved => "host-observed",
            Lane::ProxyObserved => "proxy-observed",
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ChromiumTls {
    #[default]
    SessionCa,
    IgnoreHttpsErrors,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Proxy {
    pub url: String,
    pub ca_cert: PathBuf,
    #[serde(default)]
    pub chromium_tls: ChromiumTls,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Storage {
    Ephemeral,
    Persistent,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum State {
    Live,
    Closed,
    Died,
    Expired,
    Evicted,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            State::Live => "live",
            State::Closed => "closed",
            State::Died => "died",
            State::Expired => "expired",
            State::Evicted => "evicted",
        }
    }
    pub fn is_live(self) -> bool {
        matches!(self, State::Live)
    }
    pub fn describe(self) -> &'static str {
        match self {
            State::Live => "is live",
            State::Closed => "was closed",
            State::Died => "died",
            State::Expired => "expired",
            State::Evicted => "was evicted",
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Channel {
    #[default]
    Port,
    Socket,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq)]
pub struct Control {
    #[serde(default)]
    pub channel: Channel,
    pub file: Option<PathBuf>,
    pub witness: Option<PathBuf>,
    pub pid: Option<u32>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Session {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub project: Option<String>,
    pub engine: Engine,
    pub placement: Placement,
    pub lane: Lane,
    pub url: String,
    pub started_at: String,
    pub expires_at: Option<String>,
    pub storage: Storage,
    pub policy_digest: String,
    #[serde(default)]
    pub scope_digest: String,
    #[serde(default)]
    pub identity: String,
    #[serde(default)]
    pub identity_digest: String,
    pub restored_from: Option<String>,
    pub state: State,
    pub ended_at: Option<String>,
    pub end_reason: Option<String>,
    #[serde(default)]
    pub confinement: Confinement,
    #[serde(default)]
    pub enclosing_box: Option<String>,
    pub control: Control,
    #[serde(default)]
    pub logs: Logs,
    #[serde(default)]
    pub permissive_cors: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy: Option<Proxy>,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq)]
pub struct Logs {
    pub actions: Option<PathBuf>,
    pub requests: Option<PathBuf>,
}

impl Session {
    pub fn where_it_ran(&self) -> String {
        match (&self.placement, &self.enclosing_box) {
            (Placement::Box { name }, _) => format!("in box `{name}`"),

            (Placement::Host, Some(id)) => {
                format!("on this machine, which is box `{id}` — its policy is not readable here")
            }
            (Placement::Host, None) => match &self.confinement {
                Confinement::Process => {
                    "on this machine, in a process-tier sandbox (its files and its \
                     environment; not its network)"
                        .to_string()
                }
                Confinement::None { why } => {
                    format!("on this machine, unconfined — {why}")
                }
            },
        }
    }
    pub fn probe(&self) -> bool {
        if !self.state.is_live() {
            return false;
        }
        if let Some(pid) = self.control.pid {
            return process_alive(pid) && crate::browser::process_is_ours(pid, self);
        }
        match &self.control.witness {
            Some(path) => path.exists(),
            None => true,
        }
    }
}

pub fn root() -> Result<PathBuf, anyhow::Error> {
    if let Some(explicit) = std::env::var_os("JAYNET_BROWSER_HOME") {
        return Ok(PathBuf::from(explicit));
    }

    if let Some(state) = std::env::var_os("XDG_STATE_HOME") {
        let state = PathBuf::from(state);
        if state.is_absolute() {
            return Ok(state.join("jaynet").join("browser"));
        }
    }
    let home = std::env::var_os("HOME").ok_or_else(|| {
        anyhow::Error::msg(
            "cannot resolve where to keep browser sessions — set $HOME, \
             $XDG_STATE_HOME, or $JAYNET_BROWSER_HOME",
        )
    })?;
    Ok(PathBuf::from(home)
        .join(".local")
        .join("state")
        .join("jaynet")
        .join("browser"))
}

pub fn sessions_dir(root: &Path) -> Result<PathBuf, anyhow::Error> {
    let dir = root.join(SESSIONS);
    create_private_dir_all(&dir)?;
    Ok(dir)
}

fn create_private_dir_all(dir: &Path) -> Result<(), anyhow::Error> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(anyhow::Error::from)
    }
    #[cfg(not(unix))]
    fs::create_dir_all(dir).map_err(anyhow::Error::from)
}

pub fn dir(root: &Path, id: &str) -> PathBuf {
    root.join(SESSIONS).join(id)
}

pub fn id_is_one_component(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 96
        && !id.starts_with('.')
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

pub fn new_id(root: &Path) -> Result<String, anyhow::Error> {
    let sessions = sessions_dir(root)?;
    for _ in 0..64 {
        let id = format!("br_{}", suffix());
        let path = sessions.join(&id);
        match private_create_dir(&path) {
            Ok(()) => {
                create_private_dir_all(&path.join(ARTIFACTS_DIR))?;
                return Ok(id);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(anyhow::Error::from(e)),
        }
    }
    Err(anyhow::Error::msg(
        "could not mint a free browser session id after 64 tries",
    ))
}

fn private_create_dir(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(path)
    }
    #[cfg(not(unix))]
    fs::create_dir(path)
}

fn suffix() -> String {
    const ALPHABET: &[u8] = b"0123456789abcdefghjkmnpqrstuvwxyz";
    (0..6)
        .map(|_| ALPHABET[fastrand::usize(..ALPHABET.len())] as char)
        .collect()
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Confinement {
    None { why: String },
    Process,
}

impl Confinement {
    pub fn is_confined(&self) -> bool {
        matches!(self, Confinement::Process)
    }
}

impl Default for Confinement {
    fn default() -> Self {
        Confinement::None {
            why: "this session predates the default sandbox".into(),
        }
    }
}

fn lock_session(root: &Path, id: &str) -> anyhow::Result<fs::File> {
    anyhow::ensure!(id_is_one_component(id), "invalid session id");
    let lock_path = dir(root, id).join(".session.lock");
    let file = fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(lock_path)?;
    file.lock()?;
    Ok(file)
}

fn write_unlocked(root: &Path, session: &Session) -> anyhow::Result<()> {
    anyhow::ensure!(id_is_one_component(&session.id), "invalid session id");
    let dir = dir(root, &session.id);
    let tmp = dir.join(format!(".session-{}.tmp", std::process::id()));
    fs::write(&tmp, serde_json::to_vec_pretty(session)?)?;
    fs::rename(tmp, dir.join(RECORD))?;
    Ok(())
}

pub fn write(root: &Path, session: &Session) -> anyhow::Result<()> {
    let _lock = lock_session(root, &session.id)?;
    write_unlocked(root, session)
}

/// Update navigation metadata only if the session record on disk is still live.
/// Prevents a delayed navigation write from resurrecting a closed or expired session.
pub fn update_url_if_live(root: &Path, id: &str, url: &str) -> anyhow::Result<Session> {
    let _lock = lock_session(root, id)?;
    let mut current = read(root, id)?;
    if !current.state.is_live() {
        return Err(anyhow::anyhow!(SessionGone::Ended {
            state: current.state,
            reason: current.end_reason,
            id: current.id,
        }));
    }
    current.url = url.to_string();
    write_unlocked(root, &current)?;
    Ok(current)
}

pub fn read(root: &Path, id: &str) -> anyhow::Result<Session> {
    anyhow::ensure!(id_is_one_component(id), "invalid session id");
    let record: Session = serde_json::from_slice(&fs::read(dir(root, id).join(RECORD))?)?;
    anyhow::ensure!(id == record.id, "session id mismatch");
    Ok(record)
}

pub fn remove(root: &Path, id: &str) -> anyhow::Result<()> {
    anyhow::ensure!(id_is_one_component(id), "invalid session id");
    fs::remove_dir_all(dir(root, id))?;
    Ok(())
}

pub fn list(root: &Path) -> Result<Vec<Session>, anyhow::Error> {
    let sessions = root.join(SESSIONS);
    if !sessions.exists() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for entry in fs::read_dir(&sessions)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        if let Some(id) = entry.file_name().to_str()
            && let Ok(session) = read(root, id)
        {
            out.push(session);
        }
    }
    out.sort_by(|a, b| b.started_at.cmp(&a.started_at));
    Ok(out)
}

pub fn find_by_name(root: &Path, name: &str) -> Option<Session> {
    list(root)
        .unwrap_or_default()
        .into_iter()
        .filter(|s| s.state.is_live() && s.name.as_deref() == Some(name))
        .find_map(|s| open_it(root, s).ok())
}

pub fn find_ended_by_name(root: &Path, name: &str) -> Option<Session> {
    list(root)
        .unwrap_or_default()
        .into_iter()
        .find(|s| !s.state.is_live() && s.name.as_deref() == Some(name))
}

pub fn resolve(root: &Path, selector: Option<&str>) -> Result<Session, SessionGone> {
    let name = selector.unwrap_or_default();
    let session = find_by_name(root, name)
        .or_else(|| read(root, name).ok())
        .ok_or_else(|| SessionGone::Unknown(anyhow::anyhow!("unknown browser session {name}")))?;
    open_it(root, session)
}

fn open_it(root: &Path, session: Session) -> Result<Session, SessionGone> {
    if !session.state.is_live() {
        return Err(SessionGone::Ended {
            state: session.state,
            reason: session.end_reason.clone(),
            id: session.id.clone(),
        });
    }
    if !session.probe() {
        crate::browser::close_proxy_browser(&session);
        let mut dead = session.clone();
        end(
            root,
            &mut dead,
            State::Died,
            "the session's proxy stopped answering",
        );
        return Err(SessionGone::Ended {
            state: State::Died,
            reason: dead.end_reason.clone(),
            id: dead.id,
        });
    }
    Ok(session)
}

#[derive(Debug)]
pub enum SessionGone {
    Unknown(anyhow::Error),
    Ended {
        state: State,
        reason: Option<String>,

        id: String,
    },
}

impl std::fmt::Display for SessionGone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SessionGone::Unknown(e) => write!(f, "{e}"),
            SessionGone::Ended { state, reason, id } => {
                write!(f, "browser session `{id}` {}", state.describe())?;
                if let Some(reason) = reason {
                    write!(f, ": {reason}")?;
                }
                write!(
                    f,
                    ". It will not be restarted automatically. \
                     Open a new one with `jaynet-browser browser open --session <name> <url>`."
                )
            }
        }
    }
}

impl std::error::Error for SessionGone {}

pub fn end(root: &Path, session: &mut Session, state: State, reason: &str) {
    let Ok(_lock) = lock_session(root, &session.id) else {
        return;
    };
    let mut current = read(root, &session.id).unwrap_or_else(|_| session.clone());
    if !current.state.is_live() {
        *session = current;
        return;
    }
    current.state = state;
    current.ended_at = Some(now());
    current.end_reason = Some(reason.to_string());
    current.control = Control::default();
    if write_unlocked(root, &current).is_ok() {
        *session = current;
    }
}

pub fn expire_due(root: &Path) -> Result<Vec<Session>, anyhow::Error> {
    let now_ts = chrono::Utc::now();
    let mut ended = Vec::new();
    for mut session in list(root)? {
        if !session.state.is_live() {
            continue;
        }
        if let Some(expires) = session.expires_at.clone()
            && chrono::DateTime::parse_from_rfc3339(&expires)? <= now_ts
        {
            // Keep the live PID and launch arguments for shutdown before end clears them.
            ended.push(session.clone());
            end(
                root,
                &mut session,
                State::Expired,
                &format!("the session's time limit ({expires}) passed"),
            );
        }
    }
    Ok(ended)
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true)
}

#[cfg(unix)]
fn process_alive(pid: u32) -> bool {
    (2..=i32::MAX as u32).contains(&pid) && unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
}

#[cfg(not(unix))]
fn process_alive(_pid: u32) -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn registry_rejects_path_components() {
        for id in ["", "..", "/tmp", "a/b", "a\\b", ".hidden"] {
            assert!(!id_is_one_component(id));
        }
        assert!(id_is_one_component("br_1abc23"));
    }

    fn dummy_session(id: &str, url: &str) -> Session {
        Session {
            id: id.into(),
            name: Some("work".into()),
            engine: Engine::Chromium,
            url: url.into(),
            started_at: now(),
            expires_at: None,
            ended_at: None,
            state: State::Live,
            end_reason: None,
            project: None,
            restored_from: None,
            storage: Storage::Ephemeral,
            identity: String::new(),
            identity_digest: String::new(),
            policy_digest: "sha256:test".into(),
            scope_digest: String::new(),
            placement: Placement::Host,
            lane: Lane::ProxyObserved,
            confinement: Confinement::Process,
            enclosing_box: None,
            control: Control::default(),
            logs: Logs {
                actions: None,
                requests: None,
            },
            permissive_cors: false,
            proxy: None,
        }
    }

    #[test]
    fn late_navigation_cannot_resurrect_closed_or_expired_session() {
        let root = tempfile::tempdir().unwrap();
        for (state, reason) in [
            (State::Closed, "closed by the user"),
            (State::Expired, "the session's time limit passed"),
        ] {
            let id = new_id(root.path()).unwrap();
            let mut s = dummy_session(&id, "https://example.org/start");
            write(root.path(), &s).unwrap();
            // Live update works while live
            let updated = update_url_if_live(root.path(), &id, "https://example.org/mid").unwrap();
            assert_eq!(updated.url, "https://example.org/mid");
            // Session transitions to terminal state
            end(root.path(), &mut s, state, reason);
            // Delayed navigation write must fail and keep original terminal state/reason
            let err = update_url_if_live(root.path(), &id, "https://example.org/late").unwrap_err();
            assert!(err.to_string().contains(state.describe()));
            let on_disk = read(root.path(), &id).unwrap();
            assert_eq!(on_disk.state, state);
            assert_eq!(on_disk.end_reason.as_deref(), Some(reason));
            assert_eq!(on_disk.url, "https://example.org/mid");
        }
    }
}
