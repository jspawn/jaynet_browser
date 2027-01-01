//! Adapted for JayNet Browser from H5i v0.5.7 (Apache-2.0). See NOTICE.
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Holder {
    Agent,
    Human,
}

impl Holder {
    pub fn as_str(self) -> &'static str {
        match self {
            Holder::Agent => "agent",
            Holder::Human => "human",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Control {
    pub holder: Holder,
    pub since: String,
    #[serde(default)]
    pub needs_resnapshot: bool,
    #[serde(default)]
    pub handoff_gen: u64,
}

impl Default for Control {
    fn default() -> Self {
        Control {
            holder: Holder::Agent,
            since: now(),
            needs_resnapshot: false,
            handoff_gen: 0,
        }
    }
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

pub const CONTROL_JSON: &str = "control.json";

fn path(env_dir: &Path) -> PathBuf {
    env_dir.join(CONTROL_JSON)
}

pub fn read(env_dir: &Path) -> Control {
    match std::fs::read(path(env_dir)) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Control::default(),
        Ok(bytes) => {
            if let Ok(control) = serde_json::from_slice(&bytes) {
                return control;
            }
        }
        Err(_) => {}
    }
    // A damaged or partially written handoff never grants permission to act.
    Control {
        holder: Holder::Human,
        ..Control::default()
    }
}

pub fn snapshotted_for(
    env_dir: &Path,
    expected_since: &str,
    expected_gen: u64,
) -> Result<Control, anyhow::Error> {
    let lock = std::fs::File::open(env_dir)?;
    lock.lock()?;
    let mut c = read(env_dir);
    if c.holder == Holder::Human
        || !c.needs_resnapshot
        || c.since != expected_since
        || c.handoff_gen != expected_gen
    {
        return Ok(c);
    }
    c.needs_resnapshot = false;
    let tmp = env_dir.join(format!(".control-{}.tmp", std::process::id()));
    std::fs::write(&tmp, serde_json::to_vec_pretty(&c)?)?;
    std::fs::rename(tmp, path(env_dir))?;
    Ok(c)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Allowed,
    HeldByHuman,
    NeedsResnapshot,
}

impl Verdict {
    pub fn explain(&self) -> Option<String> {
        match self {
            Verdict::Allowed => None,
            Verdict::HeldByHuman => Some(
                "browser control is held by a human — automation is paused. \
                 Wait, or ask them to hand it back (`jaynet-browser browser status` shows who holds it)."
                    .into(),
            ),

            Verdict::NeedsResnapshot => Some(
                "control was handed back after a human used the browser, so the page may have \
                 moved: every @ref from your last snapshot is stale. Re-snapshot before acting \
                 (`jaynet-browser browser snapshot --session <name>`)."
                    .into(),
            ),
        }
    }
}

pub fn check(env_dir: &Path, mutating: bool) -> Verdict {
    let c = read(env_dir);
    if c.holder == Holder::Human && mutating {
        return Verdict::HeldByHuman;
    }
    if c.needs_resnapshot && mutating {
        return Verdict::NeedsResnapshot;
    }
    Verdict::Allowed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshotted_for_ignores_newer_handoff_or_different_session() {
        let dir1 = tempfile::tempdir().unwrap();
        let dir2 = tempfile::tempdir().unwrap();
        let initial = Control {
            holder: Holder::Agent,
            since: "2027-01-01T10:00:00Z".into(),
            needs_resnapshot: true,
            handoff_gen: 1,
        };
        std::fs::write(
            dir1.path().join(CONTROL_JSON),
            serde_json::to_vec(&initial).unwrap(),
        )
        .unwrap();

        // Simulate a newer handoff arriving between snapshot capture and ack.
        let newer = Control {
            holder: Holder::Agent,
            since: "2027-01-01T10:01:00Z".into(),
            needs_resnapshot: true,
            handoff_gen: 2,
        };
        std::fs::write(
            dir1.path().join(CONTROL_JSON),
            serde_json::to_vec(&newer).unwrap(),
        )
        .unwrap();
        let after = snapshotted_for(dir1.path(), &initial.since, initial.handoff_gen).unwrap();
        assert!(after.needs_resnapshot);
        assert!(read(dir1.path()).needs_resnapshot);

        // Matching the newer generation clears it cleanly.
        let cleared = snapshotted_for(dir1.path(), &newer.since, newer.handoff_gen).unwrap();
        assert!(!cleared.needs_resnapshot);
        assert!(!read(dir1.path()).needs_resnapshot);

        // Same-name replacement in another session dir keeps its fresh-snapshot requirement.
        std::fs::write(
            dir2.path().join(CONTROL_JSON),
            serde_json::to_vec(&newer).unwrap(),
        )
        .unwrap();
        let _ = snapshotted_for(dir1.path(), &newer.since, newer.handoff_gen).unwrap();
        assert!(read(dir2.path()).needs_resnapshot);
    }
}
