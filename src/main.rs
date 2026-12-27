//! A small Chromium CLI for JayNet. Only the listed browser operations are public.
use anyhow::{Result, ensure};
use clap::{Args, Parser, Subcommand};
mod browser;
mod capture_proxy;
mod control;
mod output;
mod policy;
mod reader;
mod receipts;
mod session;
use std::path::PathBuf;

#[derive(Parser)]
#[command(version, about = "JayNet Browser — isolated Chromium sessions")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Open, read, interact with and close named Chromium sessions.
    Browser {
        #[arg(long, global = true)]
        json: bool,
        #[command(subcommand)]
        action: Verb,
    },
    // The session manager re-executes the current binary for its worker.
    #[command(name = "__capture-proxy", hide = true)]
    Worker(Box<capture_proxy::Args>),
}

#[derive(Args)]
struct Session {
    #[arg(long, short, value_parser=session_name)]
    session: String,
}

#[derive(Subcommand)]
enum Verb {
    /// Read a page once, using Rust Markdown or a Chromium snapshot.
    Read(reader::Options),
    /// Start a session restricted to the target origin and explicit grants.
    Open {
        #[command(flatten)]
        id: Session,
        #[arg(long)]
        allow: Vec<String>,
        #[arg(long,default_value_t=300,value_parser=clap::value_parser!(u64).range(1..=3600))]
        expires_in: u64,
        /// Compatibility with JayNet callers. Open always requires an unused name.
        #[arg(long)]
        new: bool,
        #[arg(long)]
        no_loopback: bool,
        url: String,
    },
    List,
    Status(Session),
    Snapshot {
        #[command(flatten)]
        id: Session,
        #[arg(long)]
        interactive: bool,
        #[arg(long)]
        delta: bool,
    },
    Navigate {
        #[command(flatten)]
        id: Session,
        url: String,
    },
    Click {
        #[command(flatten)]
        id: Session,
        target: String,
    },
    Type {
        #[command(flatten)]
        id: Session,
        target: String,
        text: String,
    },
    Press {
        #[command(flatten)]
        id: Session,
        key: String,
    },
    Scroll {
        #[command(flatten)]
        id: Session,
        #[arg(allow_negative_numbers = true)]
        by: i64,
    },
    WaitFor {
        #[command(flatten)]
        id: Session,
        #[arg(long, required_unless_present = "text", conflicts_with = "text")]
        selector: Option<String>,
        #[arg(long)]
        text: Option<String>,
    },
    Screenshot {
        #[command(flatten)]
        id: Session,
        #[arg(long)]
        out: PathBuf,
        #[arg(long)]
        full: bool,
    },
    /// Stop Chromium and close the session. Request receipts are retained.
    Close(Session),
}

fn session_name(name: &str) -> Result<String, String> {
    if name.len() <= 128
        && name.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
    {
        Ok(name.into())
    } else {
        Err("expected 1–128 ASCII letters, digits, underscores, dots or hyphens, starting with a letter, digit or underscore".into())
    }
}

fn web_url(raw: &str) -> Result<String> {
    let url = url::Url::parse(raw)?;
    ensure!(
        matches!(url.scheme(), "https" | "http")
            && url.has_host()
            && url.username().is_empty()
            && url.password().is_none(),
        "expected an HTTP(S) URL without credentials"
    );
    Ok(url.to_string())
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Worker(args) => capture_proxy::run(*args),
        Command::Browser { action, json } => browser::run(action, json)
            .map_err(|e| anyhow::anyhow!("{}", output::scrub_text(&format!("{e:#}")))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn cli_is_consistent() {
        Cli::command().debug_assert();
    }
    #[test]
    fn web_urls_only() {
        for input in [
            "file:///etc/hosts",
            "javascript:void(0)",
            "https://user:pass@example.org",
            "about:blank",
        ] {
            assert!(web_url(input).is_err());
        }
        assert_eq!(
            web_url("https://example.org").unwrap(),
            "https://example.org/"
        );
    }
    #[test]
    fn commands_are_scoped() {
        for argv in [
            "browser close",
            "browser status -s ../other",
            "browser open --session s --expires-in 0 https://example.org",
            "browser wait-for -s s",
            "browser eval",
            "plugin",
            "box",
        ] {
            assert!(
                Cli::try_parse_from(
                    std::iter::once("jaynet-browser").chain(argv.split_whitespace())
                )
                .is_err()
            );
        }
    }
    #[test]
    fn explicit_no_loopback_and_bounded_session() {
        let Command::Browser { action, json } = Cli::try_parse_from([
            "jaynet-browser",
            "browser",
            "open",
            "--session",
            "demo",
            "--no-loopback",
            "--",
            "https://example.org",
        ])
        .unwrap()
        .command
        else {
            panic!()
        };
        assert!(!json);
        assert!(matches!(
            action,
            Verb::Open {
                no_loopback: true,
                expires_in: 300,
                ..
            }
        ));
    }
}
