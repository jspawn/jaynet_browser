//! JayNet proxy receipts, compatible with the H5i v0.5.7 request log (Apache-2.0).
use serde::Serialize;
use std::{
    fs::{File, OpenOptions},
    io::{self, Write},
    path::Path,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Instant,
};

pub struct Log {
    file: Mutex<File>,
    next: AtomicU64,
}

#[derive(Clone, Serialize)]
pub struct Request {
    seq: u64,
    method: String,
    url: String,
    initiator: &'static str,
    allowed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub denied_reason: Option<String>,
    #[serde(skip)]
    started: Instant,
}

#[derive(Clone, Serialize)]
struct Row<'a> {
    #[serde(flatten)]
    request: &'a Request,
    at: String,
    phase: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    duration_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true)
}

impl Log {
    pub fn create(path: &Path) -> io::Result<Self> {
        let mut opts = OpenOptions::new();
        opts.append(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        Ok(Self {
            file: Mutex::new(opts.open(path)?),
            next: AtomicU64::new(0),
        })
    }
    fn append(&self, row: &Row<'_>) -> io::Result<()> {
        let mut line = serde_json::to_vec(row)?;
        line.push(b'\n');
        self.file
            .lock()
            .map_err(|_| io::Error::other("receipt lock poisoned"))?
            .write_all(&line)
    }
    // A request may only be forwarded once its decision has been recorded.
    pub fn begin(
        &self,
        method: String,
        url: String,
        initiator: &'static str,
        denied_reason: Option<String>,
    ) -> io::Result<Request> {
        let request = Request {
            seq: self.next.fetch_add(1, Ordering::Relaxed),
            method,
            url,
            initiator,
            allowed: denied_reason.is_none(),
            denied_reason,
            started: Instant::now(),
        };
        let mut row = Row {
            request: &request,
            at: now(),
            phase: "request",
            status: None,
            bytes: None,
            duration_ms: None,
            error: None,
        };
        self.append(&row)?;
        if !request.allowed {
            row.phase = "response";
            row.at = now();
            self.append(&row)?;
        }
        Ok(request)
    }
    pub fn finish(
        &self,
        request: &Request,
        status: Option<u16>,
        bytes: u64,
        error: Option<String>,
    ) -> io::Result<()> {
        self.append(&Row {
            request,
            at: now(),
            phase: "response",
            status,
            bytes: Some(bytes),
            duration_ms: Some(request.started.elapsed().as_millis() as u64),
            error,
        })
    }
}
