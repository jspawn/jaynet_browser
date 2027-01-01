//! Adapted from H5i v0.5.7 src/cli/capture_proxy.rs (Apache-2.0).
use crate::{policy::Policy, receipts};
use clap::Parser;
use http_body_util::{BodyExt as _, Limited};
use hudsucker::certificate_authority::CertificateAuthority;
use hudsucker::certificate_authority::RcgenAuthority;
use hudsucker::hyper::{self, Method, Uri, body::Incoming, header, service::service_fn};
use hudsucker::hyper::{Request, Response, StatusCode};
use hudsucker::rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, IsCa, Issuer, KeyPair,
};
use hudsucker::rustls::crypto::aws_lc_rs;
use hyper_util::{
    client::legacy::Client,
    rt::{TokioExecutor, TokioIo},
};
use std::{convert::Infallible, time::Duration};
use tokio::time::timeout;
type Body = http_body_util::Full<hyper::body::Bytes>;
type Connector = hyper_rustls::HttpsConnector<
    hyper_util::client::legacy::connect::HttpConnector<crate::policy::Resolver>,
>;
const LIMIT: usize = 8 * 1024 * 1024;
const WAIT: Duration = Duration::from_secs(30);
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Parser, Debug)]
#[command(name = "jaynet-browser __capture-proxy")]
pub struct Args {
    #[arg(long)]
    pub target: String,
    #[arg(long)]
    pub ready_file: PathBuf,
    #[arg(long)]
    pub proxy_file: PathBuf,
    #[arg(long)]
    pub ca_cert: PathBuf,

    #[arg(long)]
    pub receipts: PathBuf,
    #[arg(long)]
    pub allow: Vec<String>,
    #[arg(long)]
    pub no_loopback: bool,
    /// Exit at this RFC 3339 time: the session's `--expires-in`, kept by the
    /// proxy itself so it ends whoever marks the record.
    #[arg(long = "expires-at", value_name = "TIME")]
    pub expires_at: String,
}

#[derive(Clone)]
struct Handler {
    policy: Arc<Policy>,
    log: Arc<receipts::Log>,
    client: Client<Connector, Body>,
    ca: Arc<RcgenAuthority>,
    requests: Arc<tokio::sync::Semaphore>,
}

fn error(status: StatusCode) -> Response<Body> {
    Response::builder()
        .status(status)
        .body(Body::from(status.as_str().to_owned()))
        .unwrap()
}

impl Handler {
    async fn forward(
        &self,
        req: Request<Incoming>,
        authority: Option<hyper::http::uri::Authority>,
    ) -> Response<Body> {
        let (mut parts, body) = req.into_parts();
        let url = if let Some(authority) = authority {
            let path = parts.uri.path_and_query().map_or("/", |v| v.as_str());
            format!("https://{authority}{path}")
        } else {
            parts.uri.to_string()
        };
        let parsed = url::Url::parse(&url).ok();
        let reason =
            if parts.method == Method::CONNECT || parts.headers.contains_key(header::UPGRADE) {
                Some("Unsupported upgrade".into())
            } else if let Some(u) = &parsed {
                self.policy.check(u).reason().map(str::to_owned)
            } else {
                Some("Invalid URL".into())
            };
        let initiator = if parts
            .headers
            .get("sec-fetch-dest")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.eq_ignore_ascii_case("document"))
            && parts
                .headers
                .get("sec-fetch-mode")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.eq_ignore_ascii_case("navigate"))
        {
            "document"
        } else {
            "subresource"
        };
        let Ok(record) = self
            .log
            .begin(parts.method.to_string(), url, initiator, reason)
        else {
            return error(StatusCode::INSUFFICIENT_STORAGE);
        };
        if record.denied_reason.is_some() {
            return error(StatusCode::FORBIDDEN);
        }
        let result = timeout(WAIT, async {
            let _permit = self
                .requests
                .try_acquire()
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
            let body = Limited::new(body, LIMIT)
                .collect()
                .await
                .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?;
            // Send the canonical address that passed policy. Never trust an inner Host.
            parts.uri = parsed
                .unwrap()
                .as_str()
                .parse::<Uri>()
                .map_err(|_| StatusCode::BAD_REQUEST)?;
            for h in [
                "host",
                "proxy-authorization",
                "proxy-connection",
                "connection",
                "transfer-encoding",
            ] {
                parts.headers.remove(h);
            }
            parts.version = hyper::Version::HTTP_11;
            let res = self
                .client
                .request(Request::from_parts(parts, Body::from(body.to_bytes())))
                .await
                .map_err(|_| StatusCode::BAD_GATEWAY)?;
            let (mut parts, body) = res.into_parts();
            parts.headers.remove(header::TRANSFER_ENCODING);
            let data = Limited::new(body, LIMIT)
                .collect()
                .await
                .map_err(|_| StatusCode::BAD_GATEWAY)?
                .to_bytes();
            Ok((data.len(), Response::from_parts(parts, Body::from(data))))
        })
        .await
        .unwrap_or(Err(StatusCode::GATEWAY_TIMEOUT));
        let (bytes, response, failure) = match result {
            Ok((n, r)) => (n, r, None),
            Err(status) => (0, error(status), Some(status.to_string())),
        };
        let _ = self.log.finish(
            &record,
            Some(response.status().as_u16()),
            bytes as u64,
            failure,
        );
        response
    }

    // Terminate CONNECT locally. Only parsed HTTP requests may use the checked
    // connector. There is no raw TCP forwarding path, even for malformed TLS.
    async fn outer(
        self,
        mut req: Request<Incoming>,
        slot: Arc<tokio::sync::OwnedSemaphorePermit>,
    ) -> Result<Response<Body>, Infallible> {
        if req.method() != Method::CONNECT {
            return Ok(self.forward(req, None).await);
        }
        let authority = req.uri().authority().cloned();
        let target = format!("https://{}/", req.uri());
        let allowed = authority.is_some()
            && !req.headers().contains_key(header::UPGRADE)
            && url::Url::parse(&target).is_ok_and(|u| self.policy.check(&u).is_allowed());
        let Ok(record) = self.log.begin(
            "CONNECT".into(),
            target,
            "subresource",
            (!allowed).then(|| "CONNECT refused".into()),
        ) else {
            return Ok(error(StatusCode::INSUFFICIENT_STORAGE));
        };
        if !allowed {
            return Ok(error(StatusCode::FORBIDDEN));
        }
        let authority = authority.unwrap();
        let upgrade = hyper::upgrade::on(&mut req);
        tokio::spawn(async move {
            let _slot = slot;
            let handshake = timeout(Duration::from_secs(10), async {
                let io = TokioIo::new(upgrade.await.ok()?);
                tokio_rustls::TlsAcceptor::from(self.ca.gen_server_config(&authority).await)
                    .accept(io)
                    .await
                    .ok()
            })
            .await;
            let Ok(Some(tls)) = handshake else {
                let _ = self
                    .log
                    .finish(&record, None, 0, Some("TLS handshake failed".into()));
                return;
            };
            let _ = self.log.finish(&record, Some(200), 0, None);
            let service = service_fn(move |req| {
                let h = self.clone();
                let a = authority.clone();
                async move { Ok::<_, Infallible>(h.forward(req, Some(a)).await) }
            });
            let builder = hyper_util::server::conn::auto::Builder::new(TokioExecutor::new());
            let _ = timeout(
                Duration::from_secs(120),
                builder.serve_connection(TokioIo::new(tls), service),
            )
            .await;
        });
        Ok(Response::new(Body::default()))
    }
}

fn make_ca(cert_path: &PathBuf) -> anyhow::Result<Issuer<'static, KeyPair>> {
    let mut params = CertificateParams::new(Vec::<String>::new())?;
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let mut name = DistinguishedName::new();
    name.push(DnType::CommonName, "jaynet-browser session capture proxy");
    params.distinguished_name = name;
    let key = KeyPair::generate()?;
    let cert = params.self_signed(&key)?;
    std::fs::write(cert_path, cert.pem())?;

    #[cfg(unix)]
    {
        let path = cert_path;
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(Issuer::new(params, key))
}

pub fn run(args: Args) -> anyhow::Result<()> {
    {
        let at = &args.expires_at;
        let at = chrono::DateTime::parse_from_rfc3339(at)
            .map_err(|e| anyhow::anyhow!("--expires-at {at:?} is not an RFC 3339 time: {e}"))?;
        let left = (at.with_timezone(&chrono::Utc) - chrono::Utc::now())
            .to_std()
            .unwrap_or_default();
        let proxy_path = args.proxy_file.clone();
        let parent = std::env::var("JAYNET_ONESHOT_PARENT")
            .ok()
            .and_then(|v| v.parse::<i32>().ok());
        std::thread::spawn(move || {
            let start = std::time::Instant::now();
            while start.elapsed() < left {
                #[cfg(unix)]
                if parent.is_some_and(|pid| unsafe { libc::getppid() != pid }) {
                    break;
                }
                std::thread::sleep(
                    left.saturating_sub(start.elapsed())
                        .min(Duration::from_millis(500)),
                );
            }
            if let Some(dir) = proxy_path.parent()
                && let Some(root) = dir.parent().and_then(|p| p.parent())
                && let Some(id) = dir.file_name().and_then(|i| i.to_str())
                && let Ok(session) = crate::session::read(root, id)
                && session.control.pid == Some(std::process::id())
            {
                crate::browser::close_proxy_browser(&session);
            }
            std::process::exit(0);
        });
    }
    let log = Arc::new(receipts::Log::create(&args.receipts)?);
    let public_only =
        args.no_loopback || std::env::var("JAYNET_BROWSER_ALLOW_LOOPBACK").as_deref() != Ok("1");
    let policy = crate::policy::build(&args.allow, &args.target, public_only)?;
    let issuer = make_ca(&args.ca_cert)?;
    let ca = RcgenAuthority::new(issuer, 1_000, aws_lc_rs::default_provider());
    let proxy_file = args.proxy_file.clone();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async move {
        let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
        let address = listener.local_addr()?;

        use hyper_rustls::ConfigBuilderExt;
        let tls = hudsucker::rustls::ClientConfig::builder_with_provider(Arc::new(
            aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()?
        .with_webpki_roots()
        .with_no_client_auth();
        let mut http = hyper_util::client::legacy::connect::HttpConnector::new_with_resolver(
            crate::policy::Resolver(public_only),
        );
        http.enforce_http(false);
        http.set_connect_timeout(Some(Duration::from_secs(10)));
        let connector = hyper_rustls::HttpsConnectorBuilder::new()
            .with_tls_config(tls)
            .https_or_http()
            .enable_http1()
            .enable_http2()
            .wrap_connector(http);
        let handler = Handler {
            policy: Arc::new(policy),
            log,
            client: Client::builder(TokioExecutor::new()).build(connector),
            ca: Arc::new(ca),
            requests: Arc::new(tokio::sync::Semaphore::new(16)),
        };
        let slots = Arc::new(tokio::sync::Semaphore::new(64));
        std::fs::write(&proxy_file, format!("http://{address}\n"))?;
        std::fs::write(&args.ready_file, "ready")?;
        loop {
            let slot = Arc::new(slots.clone().acquire_owned().await?);
            let (stream, _) = listener.accept().await?;
            let h = handler.clone();
            tokio::spawn(async move {
                let service = service_fn(move |req| h.clone().outer(req, slot.clone()));
                let _ = timeout(
                    Duration::from_secs(120),
                    hyper::server::conn::http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), service)
                        .with_upgrades(),
                )
                .await;
            });
        }
    })
}
