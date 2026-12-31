use super::NoAnswer;
use anyhow::Result;
use std::io::Read;
use std::time::Duration;
use ureq::tls::{PemItem, RootCerts, TlsConfig, parse_pem};

/// The certificates in `SSL_CERT_FILE`, where that names a file with some, instead of the usual ones.
fn trusted() -> RootCerts {
    let file = std::env::var_os("SSL_CERT_FILE").and_then(|file| std::fs::read(file).ok());
    let own: Vec<_> = (file.iter().flat_map(|text| parse_pem(text)))
        .filter_map(|item| match item {
            Ok(PemItem::Certificate(one)) => Some(one),
            _ => None,
        })
        .collect();
    if own.is_empty() {
        RootCerts::WebPki
    } else {
        own.into()
    }
}

/// The status and body of `url`, from byte `from` on.
pub fn get(url: &str, from: u64) -> Result<(u16, impl Read)> {
    let mut request = ureq::get(url);
    if from > 0 {
        request = request.header("Range", format!("bytes={from}-"));
    }
    // As under Windows. Without them a connection that dies without a word holds the download forever.
    let secs = |n| Some(Duration::from_secs(n));
    let config = request.config().http_status_as_error(false);
    let answer = config
        .timeout_connect(secs(15))
        .timeout_recv_response(secs(30))
        .timeout_per_read(secs(30))
        .tls_config(TlsConfig::builder().root_certs(trusted()).build())
        .build()
        .call()
        .map_err(|e| anyhow::Error::new(NoAnswer(url.into())).context(e.to_string()))?;
    Ok((answer.status().as_u16(), answer.into_body().into_reader()))
}
