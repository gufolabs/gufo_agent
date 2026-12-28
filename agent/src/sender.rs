// --------------------------------------------------------------------
// Gufo Agent: Openmetrics sender implementation
// --------------------------------------------------------------------
// Copyright (C) 2021-2026, Gufo Labs
// --------------------------------------------------------------------

use crate::{MetricsData, MetricsDb, SenderConfig};
use axum::Router;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum_server::tls_rustls::RustlsConfig;
use common::{AgentError, AgentResult, Labels};
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::server::WebPkiClientVerifier;
use rustls::{RootCertStore, ServerConfig};
use std::fs::{self, File};
use std::io::BufReader;
use std::net::{SocketAddr, SocketAddrV4};
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio::sync::mpsc;

const CONTENT_TYPE: &str = "application/openmetrics-text; version=1.0.0; charset=utf-8";

pub(crate) enum SenderCommand {
    Data(MetricsData),
    SetAgentLabels(Labels),
    Dump,
    Shutdown,
}

pub(crate) struct SenderHttp {
    listen: SocketAddrV4,
    tls_redirect: bool,
}

pub(crate) struct SenderHttps {
    listen: SocketAddrV4,
    cert_path: String,
    key_path: String,
    client_auth_required_path: Option<String>,
}
pub(crate) struct Sender {
    rx: mpsc::Receiver<SenderCommand>,
    tx: mpsc::Sender<SenderCommand>,
    db: MetricsDb,
    dump_metrics: bool,
    http: Option<SenderHttp>,
    https: Option<SenderHttps>,
    path: String,
}

const SENDER_CHANNEL_BUFFER: usize = 10_000;

impl TryFrom<&SenderConfig> for Sender {
    type Error = AgentError;

    fn try_from(value: &SenderConfig) -> Result<Self, Self::Error> {
        if value.r#type != *"openmetrics" {
            return Err(AgentError::ConfigurationError(
                "`sender.type` must be `openmetrics`".into(),
            ));
        }
        if value.mode != *"pull" {
            return Err(AgentError::ConfigurationError(
                "`sender.mode` must be `pull`".into(),
            ));
        }
        // Check HTTP settings
        let http = match &value.listen {
            Some(addr) => Some(SenderHttp {
                listen: addr.parse().map_err(|_| {
                    AgentError::ConfigurationError("Invalid `sender.listen`".to_string())
                })?,
                tls_redirect: value.tls_redirect,
            }),
            None => {
                if value.tls_redirect {
                    return Err(AgentError::ConfigurationError(
                        "`sender.tls_redirect` must not be set when HTTP endpoint is disabled"
                            .into(),
                    ));
                }
                None
            }
        };
        // Check HTTPS settings
        let https = match &value.listen_tls {
            Some(addr) => {
                let key_path = match &value.key_path {
                    Some(path) => path.clone(),
                    None => {
                        return Err(AgentError::ConfigurationError(
                            "`sender.key_path` must be set for HTTPS endpoint".to_string(),
                        ));
                    }
                };
                // Check key_path is readable
                fs::read_to_string(&key_path).map_err(|e| {
                    AgentError::ConfigurationError(format!(
                        "{} file is not readable: {}",
                        key_path, e
                    ))
                })?;
                let cert_path = match &value.cert_path {
                    Some(path) => path.clone(),
                    None => {
                        return Err(AgentError::ConfigurationError(
                            "`sender.cert_path` must be set for HTTPS endpoint".to_string(),
                        ));
                    }
                };
                // Check cert_path is readable
                fs::read_to_string(&cert_path).map_err(|e| {
                    AgentError::ConfigurationError(format!(
                        "{} file is not readable: {}",
                        cert_path, e
                    ))
                })?;
                let client_auth_required_path = match &value.client_auth_requred_path {
                    Some(path) => {
                        // Check path
                        fs::read_to_string(path).map_err(|e| {
                            AgentError::ConfigurationError(format!(
                                "{} file is not readable: {}",
                                path, e
                            ))
                        })?;
                        Some(path.clone())
                    }
                    None => None,
                };
                Some(SenderHttps {
                    listen: addr.parse().map_err(|_| {
                        AgentError::ConfigurationError("Invalid `sender.listen_tls`".to_string())
                    })?,
                    key_path,
                    cert_path,
                    client_auth_required_path,
                })
            }
            None => {
                if value.tls_redirect {
                    return Err(AgentError::ConfigurationError(
                        "`sender.tls_redirect` must not be set when HTTPS endpoint is disabled"
                            .into(),
                    ));
                }
                None
            }
        };
        //
        let (tx, rx) = mpsc::channel::<SenderCommand>(SENDER_CHANNEL_BUFFER);
        Ok(Self {
            rx,
            tx,
            db: MetricsDb::default(),
            path: value.path.to_owned(),
            dump_metrics: false,
            http,
            https,
        })
    }
}

impl Sender {
    // Set dump_metrics status
    pub fn set_dump_metrics(&mut self, status: bool) -> &mut Self {
        self.dump_metrics = status;
        self
    }
    // Get cloned tx channel
    pub fn get_tx(&self) -> mpsc::Sender<SenderCommand> {
        self.tx.clone()
    }
    // Run sender message processing
    pub async fn run(&mut self) {
        log::info!("Running sender");
        self.run_endpoints();
        while let Some(msg) = self.rx.recv().await {
            match msg {
                SenderCommand::Data(data) => {
                    self.db.apply_data(&data).await;
                    if self.dump_metrics {
                        if let Ok(data) = self.db.to_openmetrics_string().await {
                            println!("{}", data)
                        }
                    }
                }
                SenderCommand::SetAgentLabels(labels) => {
                    log::debug!("Set labels to: {:?}", labels);
                    self.db.set_labels(labels).await;
                }
                SenderCommand::Dump => {
                    if let Ok(data) = self.db.to_openmetrics_string().await {
                        println!("{}", data)
                    }
                }
                SenderCommand::Shutdown => break,
            }
        }
        log::info!("Shutting down");
    }
    //
    fn run_endpoints(&self) {
        self.run_http_endpoint();
        self.run_https_endpoint();
    }
    //
    fn run_http_endpoint(&self) {
        if let Some(http) = &self.http {
            let listen = http.listen;
            let route = format!("/{}", &self.path[1..]);
            let db = self.db.clone();
            if http.tls_redirect {
                log::info!(
                    "Starting TLS redirect HTTP endpoint at http://{}/{}",
                    listen,
                    route
                );
                let tls_port = self.https.as_ref().map(|x| x.listen.port()).unwrap_or(443);
                let endpoint = Router::new().route(
                    &route,
                    axum::routing::get(move |request: axum::extract::Request| {
                        Self::tls_redirect_endpoint(tls_port, request)
                    }),
                );
                tokio::spawn(async move {
                    let listener = match TcpListener::bind(listen).await {
                        Ok(listener) => listener,
                        Err(e) => {
                            log::error!("Failed to bind HTTP listener {}: {}", listen, e);
                            return;
                        }
                    };
                    if let Err(e) = axum::serve(listener, endpoint).await {
                        log::error!("HTTP endpoint at {} failed: {}", listen, e);
                    }
                });
            } else {
                log::info!("Starting HTTP endpoint at http://{}/{}", listen, route);
                let endpoint = Router::new().route(
                    &route,
                    axum::routing::get(move || Self::metrics_endpoint(db.clone())),
                );
                tokio::spawn(async move {
                    let listener = match TcpListener::bind(listen).await {
                        Ok(listener) => listener,
                        Err(e) => {
                            log::error!("Failed to bind HTTP listener {}: {}", listen, e);
                            return;
                        }
                    };
                    if let Err(e) = axum::serve(listener, endpoint).await {
                        log::error!("HTTP endpoint at {} failed: {}", listen, e);
                    }
                });
            };
        }
    }

    fn run_https_endpoint(&self) {
        if let Some(https) = &self.https {
            log::info!("Starting HTTPS endpoint at {}", https.listen);
            let listen = https.listen;
            let route = format!("/{}", &self.path[1..]);
            let db = self.db.clone();
            let cert_path = https.cert_path.clone();
            let key_path = https.key_path.clone();
            let client_auth_required_path = https.client_auth_required_path.clone();
            let endpoint = Router::new().route(
                &route,
                axum::routing::get(move || Self::metrics_endpoint(db.clone())),
            );
            tokio::spawn(async move {
                let config = match build_tls_config(
                    &cert_path,
                    &key_path,
                    client_auth_required_path.as_deref(),
                ) {
                    Ok(config) => config,
                    Err(e) => {
                        log::error!("Failed to build TLS config: {}", e);
                        return;
                    }
                };
                let server = axum_server::bind_rustls(
                    SocketAddr::V4(listen),
                    RustlsConfig::from_config(Arc::new(config)),
                );
                if let Err(e) = server.serve(endpoint.into_make_service()).await {
                    log::error!("HTTPS endpoint at {} failed: {}", listen, e);
                }
            });
        }
    }

    async fn tls_redirect_endpoint(tls_port: u16, request: axum::extract::Request) -> Response {
        let host = match request
            .headers()
            .get(axum::http::header::HOST)
            .and_then(|v| v.to_str().ok())
        {
            Some(host) => host.to_string(),
            None => return StatusCode::BAD_REQUEST.into_response(),
        };
        let tls_host = match host.find(':') {
            Some(idx) => &host[..idx],
            None => &host,
        };
        let redirect_url = format!("https://{}:{}{}", tls_host, tls_port, request.uri().path());
        (
            StatusCode::FOUND,
            [(axum::http::header::LOCATION, redirect_url)],
        )
            .into_response()
    }

    async fn metrics_endpoint(db: MetricsDb) -> Response {
        match db.to_openmetrics_string().await {
            Ok(data) => ([(axum::http::header::CONTENT_TYPE, CONTENT_TYPE)], data).into_response(),
            Err(e) => {
                log::error!("Error formatting data: {}", e);
                (StatusCode::INTERNAL_SERVER_ERROR, "").into_response()
            }
        }
    }
}

// Build rustls server configuration from cert/key paths with optional mTLS
fn build_tls_config(
    cert_path: &str,
    key_path: &str,
    client_auth: Option<&str>,
) -> AgentResult<ServerConfig> {
    let cert = load_certs(cert_path)?;
    let key = load_private_key(key_path)?;
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut config = match client_auth {
        Some(path) => {
            let store = Arc::new(load_root_store(path)?);
            let verifier = WebPkiClientVerifier::builder_with_provider(store, provider.clone())
                .build()
                .map_err(|e| AgentError::ConfigurationError(format!("TLS: {}", e)))?;
            ServerConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .map_err(|e| AgentError::ConfigurationError(format!("TLS: {}", e)))?
                .with_client_cert_verifier(verifier)
                .with_single_cert(cert, key)
        }
        None => ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| AgentError::ConfigurationError(format!("TLS: {}", e)))?
            .with_no_client_auth()
            .with_single_cert(cert, key),
    }
    .map_err(|e| AgentError::ConfigurationError(format!("TLS: {}", e)))?;
    config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok(config)
}

// Load PEM-encoded certificates from file
fn load_certs(path: &str) -> AgentResult<Vec<CertificateDer<'static>>> {
    let file =
        File::open(path).map_err(|e| AgentError::ConfigurationError(format!("{}: {}", path, e)))?;
    rustls_pemfile::certs(&mut BufReader::new(file))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| AgentError::ConfigurationError(format!("{}: {}", path, e)))
}

// Load first PEM-encoded private key (PKCS8, RSA or EC) from file
fn load_private_key(path: &str) -> AgentResult<PrivateKeyDer<'static>> {
    let file =
        File::open(path).map_err(|e| AgentError::ConfigurationError(format!("{}: {}", path, e)))?;
    rustls_pemfile::private_key(&mut BufReader::new(file))
        .map_err(|e| AgentError::ConfigurationError(format!("{}: {}", path, e)))?
        .ok_or_else(|| AgentError::ConfigurationError(format!("{}: no private key found", path)))
}

// Load PEM-encoded CA certificates into a root store (mTLS client auth)
fn load_root_store(path: &str) -> AgentResult<RootCertStore> {
    let file =
        File::open(path).map_err(|e| AgentError::ConfigurationError(format!("{}: {}", path, e)))?;
    let mut store = RootCertStore::empty();
    for cert in rustls_pemfile::certs(&mut BufReader::new(file)) {
        let cert = cert.map_err(|e| AgentError::ConfigurationError(format!("{}: {}", path, e)))?;
        store.add(cert).map_err(|_| {
            AgentError::ConfigurationError(format!("{}: invalid CA certificate", path))
        })?;
    }
    Ok(store)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_metrics_endpoint() {
        let response = Sender::metrics_endpoint(MetricsDb::default()).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response
                .headers()
                .get(axum::http::header::CONTENT_TYPE)
                .unwrap(),
            CONTENT_TYPE
        );
    }

    #[tokio::test]
    async fn test_tls_redirect_endpoint() {
        let request = axum::http::Request::builder()
            .uri("/metrics")
            .header(axum::http::header::HOST, "example.com:8080")
            .body(axum::body::Body::empty())
            .unwrap();
        let response = Sender::tls_redirect_endpoint(8443, request).await;
        assert_eq!(response.status(), StatusCode::FOUND);
        assert_eq!(
            response
                .headers()
                .get(axum::http::header::LOCATION)
                .unwrap(),
            "https://example.com:8443/metrics"
        );
    }

    #[tokio::test]
    async fn test_tls_redirect_endpoint_missing_host() {
        let request = axum::http::Request::builder()
            .uri("/metrics")
            .body(axum::body::Body::empty())
            .unwrap();
        let response = Sender::tls_redirect_endpoint(8443, request).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    #[test]
    fn test_build_tls_config() {
        let config =
            build_tls_config("tests/tls/server.pem", "tests/tls/server.key", None).unwrap();
        assert_eq!(
            config.alpn_protocols,
            vec![b"h2".to_vec(), b"http/1.1".to_vec()]
        );
    }

    #[test]
    fn test_build_tls_config_with_client_auth() {
        let config = build_tls_config(
            "tests/tls/server.pem",
            "tests/tls/server.key",
            Some("tests/tls/ca.pem"),
        )
        .unwrap();
        assert_eq!(
            config.alpn_protocols,
            vec![b"h2".to_vec(), b"http/1.1".to_vec()]
        );
    }

    #[test]
    fn test_build_tls_config_bad_key() {
        assert!(build_tls_config("tests/tls/ca.pem", "tests/tls/ca.pem", None).is_err());
    }
}
