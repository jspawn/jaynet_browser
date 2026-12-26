//! A small Chromium CLI for JayNet. Only the listed browser operations are public.
use anyhow::{Result, ensure};
use clap::{Args, Parser, Subcommand};
use h5i::cli::{
    browser::{self, BrowserCommands as Action, ProxyGrants},
    capture_proxy,
};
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
    // The upstream session manager re-executes the current binary for its worker.
    #[command(name = "__capture-proxy", hide = true)]
    Worker(Box<capture_proxy::Args>),
}

#[derive(Args)]
struct Session {
    #[arg(long, short)]
    session: String,
}

#[derive(Subcommand)]
enum Verb {
    /// Start a session restricted to the target origin and explicit grants.
    Open {
        #[command(flatten)]
        id: Session,
        #[arg(long)]
        allow: Vec<String>,
        #[arg(long,default_value_t=300,value_parser=clap::value_parser!(u64).range(1..=3600))]
        expires_in: u64,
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
    /// Stop Chromium and discard captured message bodies.
    Close(Session),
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

impl Verb {
    fn action(self, json: bool) -> Result<Action> {
        Ok(match self {
            Self::Open {
                id,
                allow,
                expires_in,
                new,
                no_loopback,
                url,
            } => {
                let grants = ProxyGrants {
                    allow,
                    expires_in: Some(expires_in),
                    no_loopback: no_loopback
                        || std::env::var("JAYNET_BROWSER_ALLOW_LOOPBACK").as_deref() != Ok("1"),
                    ..Default::default()
                };
                Action::Open {
                    session: Some(id.session),
                    url: web_url(&url)?,
                    new,
                    grants,
                    json,
                }
            }
            Self::List => Action::List { all: false, json },
            Self::Status(id) => Action::Status {
                session: Some(id.session),
                json,
            },
            Self::Snapshot {
                id,
                interactive,
                delta,
            } => Action::Snapshot {
                session: Some(id.session),
                interactive,
                delta,
                url: None,
                json,
            },
            Self::Navigate { id, url } => Action::Navigate {
                session: Some(id.session),
                url: web_url(&url)?,
                json,
            },
            Self::Click { id, target } => Action::Click {
                session: Some(id.session),
                target,
                json,
            },
            Self::Type { id, target, text } => Action::Type {
                session: Some(id.session),
                target,
                text,
                json,
            },
            Self::Press { id, key } => Action::Press {
                session: Some(id.session),
                key,
                json,
            },
            Self::Scroll { id, by } => Action::Scroll {
                session: Some(id.session),
                by,
                json,
            },
            Self::WaitFor { id, selector, text } => Action::WaitFor {
                session: Some(id.session),
                selector,
                text,
                json,
            },
            Self::Screenshot { id, out, full } => Action::Screenshot {
                session: Some(id.session),
                out: Some(out),
                full,
                url: None,
                json,
            },
            Self::Close(id) => Action::Close {
                session: Some(id.session),
                all: false,
                capture_drop: true,
                json,
            },
        })
    }
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Worker(args) => capture_proxy::run(*args),
        Command::Browser { action, json } => browser::run(action.action(json)?),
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
        let Action::Open { grants, .. } = action.action(json).unwrap() else {
            panic!()
        };
        assert!(grants.no_loopback);
        assert_eq!(grants.expires_in, Some(300));
    }
}
