//! The network side: Jev over hoa's client, `--jobs` calls in flight, never resent.

use core::num::{NonZeroU64, NonZeroUsize};
use std::path::Path;
use std::sync::Arc;

use gavel_core::run::Oracle;
use hoa::jev::client::JevClient;
use hoa::jev::types::RequestOptions;
use hoa::transport::credentials::Credentials;
use hoa::transport::http1::Limits;
use hoa::transport::timeout::Timeouts;
use rustls::pki_types::CertificateDer;
use rustls::pki_types::pem::PemObject;

/// A live oracle.
#[derive(Debug)]
pub struct Live {
    client: Arc<JevClient>,
    runtime: tokio::runtime::Runtime,
}

/// The key, from `--key-file` or the `TYPESAFE_API_KEY` variable. Never printed or recorded.
fn credentials(key_file: Option<&Path>) -> Result<Credentials, String> {
    let value = match key_file {
        Some(path) => {
            let text = std::fs::read_to_string(path).map_err(|_| "cannot read --key-file")?;
            text.lines()
                .find_map(|line| {
                    let line = line.trim();
                    line.strip_prefix("export ")
                        .unwrap_or(line)
                        .strip_prefix("TYPESAFE_API_KEY=")
                        .map(|v| v.trim_matches(|c| c == '"' || c == '\'').to_owned())
                })
                .ok_or("no TYPESAFE_API_KEY= line in --key-file")?
        }
        None => std::env::var("TYPESAFE_API_KEY")
            .map_err(|_| "set TYPESAFE_API_KEY or give --key-file")?,
    };
    Credentials::bearer(&value).map_err(|_| "the key is not a usable bearer token".into())
}

fn tls(bundle: &Path) -> Result<Arc<rustls::ClientConfig>, String> {
    let mut roots = rustls::RootCertStore::empty();
    let bad = || format!("no certificates in {}", bundle.display());
    for certificate in CertificateDer::pem_file_iter(bundle).map_err(|_| bad())? {
        let _added = roots.add(certificate.map_err(|_| bad())?);
    }
    if roots.is_empty() {
        return Err(bad());
    }
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|_| "TLS setup failed")?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(Arc::new(config))
}

impl Live {
    /// Builds the client. `timeout_ms` bounds every phase of each call.
    ///
    /// # Errors
    /// A message for stderr; it never holds any part of the key.
    pub fn new(
        key_file: Option<&Path>,
        ca_bundle: &Path,
        timeout_ms: u64,
        max_reply_bytes: usize,
    ) -> Result<Self, String> {
        let total = NonZeroU64::new(timeout_ms).ok_or("--timeout-ms must be positive")?;
        let limits = Limits {
            timeouts: Timeouts {
                connect: total,
                tls: total,
                response_header: total,
                total,
                stream_idle: total,
            },
            max_response_bytes: NonZeroUsize::new(max_reply_bytes).ok_or("bad reply limit")?,
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| "could not start the runtime")?;
        let client = JevClient::new(tls(ca_bundle)?, credentials(key_file)?, limits);
        Ok(Self {
            client: Arc::new(client),
            runtime,
        })
    }
}

impl Oracle for Live {
    /// All requests at once (the caller's window is `--jobs`), answers matched back by index.
    fn ask(&mut self, requests: &[Vec<u8>]) -> Vec<Result<Vec<u8>, String>> {
        let mut out: Vec<Result<Vec<u8>, String>> = vec![Err("missing".into()); requests.len()];
        self.runtime.block_on(async {
            let mut calls = tokio::task::JoinSet::new();
            for (i, body) in requests.iter().cloned().enumerate() {
                let client = Arc::clone(&self.client);
                let _handle = calls.spawn(async move {
                    let sent = client.infer(&body, RequestOptions::default()).await;
                    (
                        i,
                        sent.map(|r| r.raw().to_vec())
                            .map_err(|e| e.kind.name().to_owned()),
                    )
                });
            }
            for _ in 0..requests.len() {
                if let Some(Ok((i, reply))) = calls.join_next().await
                    && let Some(slot) = out.get_mut(i)
                {
                    *slot = reply;
                }
            }
        });
        out
    }
}

/// Stands in for Jev under `--replay`: the engine never calls it.
#[derive(Debug)]
pub struct Offline;

impl Oracle for Offline {
    fn ask(&mut self, requests: &[Vec<u8>]) -> Vec<Result<Vec<u8>, String>> {
        vec![Err("offline".into()); requests.len()]
    }
}
