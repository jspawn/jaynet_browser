//! Adapted from H5i v0.5.7 src/cli/capture_proxy.rs (Apache-2.0).
use crate::{policy::Policy, receipts};
use clap::Parser;
use http_body_util::{BodyExt as _, Limited};
use hudsucker::certificate_authority::RcgenAuthority;
use hudsucker::hyper::{Request, Response, StatusCode};
use hudsucker::rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, IsCa, Issuer, KeyPair,
};
use hudsucker::rustls::crypto::aws_lc_rs;
use hudsucker::{Body, HttpContext, HttpHandler, Proxy, RequestOrResponse};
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
    request: Option<receipts::Request>,
}

impl Handler {
    fn finish(&mut self, status: Option<u16>, bytes: u64, error: Option<String>) {
        if let Some(request) = self.request.take()
            && let Err(err) = self.log.finish(&request, status, bytes, error)
        {
            eprintln!("could not log proxy response: {err}");
        }
    }
}

impl HttpHandler for Handler {
    async fn handle_request(
        &mut self,
        _ctx: &HttpContext,
        req: Request<Body>,
    ) -> RequestOrResponse {
        // The WebSocket connector has its own DNS path. Limit this client to HTTP(S).
        let connect = req.method() == hudsucker::hyper::Method::CONNECT;
        let denied = connect
            && !req
                .uri()
                .authority()
                .and_then(|a| url::Url::parse(&format!("https://{a}/")).ok())
                .is_some_and(|url| self.policy.check(&url).is_allowed());
        if denied || req.headers().contains_key("upgrade") {
            return Response::builder()
                .status(StatusCode::FORBIDDEN)
                .body(Body::from("Blocked by browser policy"))
                .unwrap()
                .into();
        }
        if connect {
            return req.into();
        }
        let (parts, body) = req.into_parts();
        let method = parts.method.as_str().to_string();
        let url = parts.uri.to_string();

        let body = match Limited::new(body, 8 * 1024 * 1024).collect().await {
            Ok(body) => body.to_bytes(),
            Err(error) => {
                return Response::builder()
                    .status(StatusCode::BAD_REQUEST)
                    .body(Body::from(format!(
                        "jaynet-browser could not read the request body: {error}"
                    )))
                    .expect("static proxy response")
                    .into();
            }
        };
        let reason = match url::Url::parse(&url) {
            Ok(parsed) => self.policy.check(&parsed).reason().map(str::to_owned),
            Err(_) => Some("invalid HTTP URL".to_owned()),
        };
        let record = match self.log.begin(method, url, reason) {
            Ok(record) => record,
            Err(error) => {
                return Response::builder()
                    .status(StatusCode::INSUFFICIENT_STORAGE)
                    .body(Body::from(format!(
                        "jaynet-browser refused an unrecorded request: {error}"
                    )))
                    .expect("static proxy response")
                    .into();
            }
        };
        if let Some(reason) = record.denied_reason {
            return Response::builder()
                .status(StatusCode::FORBIDDEN)
                .body(Body::from(reason))
                .expect("static response")
                .into();
        }
        self.request = Some(record);
        Request::from_parts(parts, Body::from(body)).into()
    }

    async fn handle_response(&mut self, _ctx: &HttpContext, res: Response<Body>) -> Response<Body> {
        let (parts, body) = res.into_parts();
        let status = parts.status.as_u16();

        let body = match Limited::new(body, 8 * 1024 * 1024).collect().await {
            Ok(body) => body.to_bytes(),
            Err(error) => {
                self.finish(None, 0, Some(error.to_string()));
                return Response::builder()
                    .status(StatusCode::BAD_GATEWAY)
                    .body(Body::from(format!(
                        "jaynet-browser could not read the response body: {error}"
                    )))
                    .expect("static proxy response");
            }
        };
        self.finish(Some(status), body.len() as u64, None);
        Response::from_parts(parts, Body::from(body))
    }

    async fn handle_error(
        &mut self,
        _ctx: &HttpContext,
        error: hudsucker::hyper_util::client::legacy::Error,
    ) -> Response<Body> {
        self.finish(None, 0, Some(error.to_string()));
        Response::builder()
            .status(StatusCode::BAD_GATEWAY)
            .body(Body::from(
                "jaynet-browser could not reach the upstream server",
            ))
            .expect("static proxy response")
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
        std::thread::spawn(move || {
            std::thread::sleep(left);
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
        let connector = hyper_rustls::HttpsConnectorBuilder::new()
            .with_tls_config(tls)
            .https_or_http()
            .enable_http1()
            .enable_http2()
            .wrap_connector(http);
        let proxy = Proxy::builder()
            .with_listener(listener)
            .with_ca(ca)
            .with_http_connector(connector)
            .with_http_handler(Handler {
                policy: Arc::new(policy),
                log,
                request: None,
            })
            .build()?;
        std::fs::write(&proxy_file, format!("http://{address}\n"))?;
        std::fs::write(&args.ready_file, "ready")?;
        proxy.start().await.map_err(anyhow::Error::from)
    })
}
