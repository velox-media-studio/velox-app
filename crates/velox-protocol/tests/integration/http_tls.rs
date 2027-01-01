use rcgen::{
    BasicConstraints, CertificateParams, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use sha2::{Digest, Sha256};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;
use velox_protocol::{HttpClient, HttpConfig, ProtocolError};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn self_signed(names: Vec<String>) -> (CertificateDer<'static>, Vec<u8>, String) {
    let certified = rcgen::generate_simple_self_signed(names).unwrap();
    let cert_der = certified.cert.der().clone();
    let fingerprint = hex(&Sha256::digest(cert_der.as_ref()));
    (cert_der, certified.signing_key.serialize_der(), fingerprint)
}

fn ca_signed(names: Vec<String>) -> (CertificateDer<'static>, Vec<u8>, Vec<u8>) {
    let ca_key = KeyPair::generate().unwrap();
    let mut ca_params = CertificateParams::new(Vec::<String>::new()).unwrap();
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca_params.key_usages = vec![
        KeyUsagePurpose::KeyCertSign,
        KeyUsagePurpose::CrlSign,
        KeyUsagePurpose::DigitalSignature,
    ];
    let ca_cert = ca_params.self_signed(&ca_key).unwrap();
    let leaf_key = KeyPair::generate().unwrap();
    let mut leaf_params = CertificateParams::new(names).unwrap();
    leaf_params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    let issuer = Issuer::from_params(&ca_params, &ca_key);
    let leaf_cert = leaf_params.signed_by(&leaf_key, &issuer).unwrap();
    let leaf_der = leaf_cert.der().clone();
    (leaf_der, leaf_key.serialize_der(), ca_cert.der().to_vec())
}

type RedirectFn = Arc<dyn Fn(&str, &str) -> Option<String> + Send + Sync>;

#[derive(Debug)]
struct FixedResolver(Arc<CertifiedKey>);
impl ResolvesServerCert for FixedResolver {
    fn resolve(&self, _hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        Some(Arc::clone(&self.0))
    }
}

async fn start_tls_server_on<F>(
    bind: &str,
    cert_der: CertificateDer<'static>,
    key_bytes: Vec<u8>,
    redirect: F,
) -> String
where
    F: Fn(&str, &str) -> Option<String> + Send + Sync + 'static,
{
    let redirect: RedirectFn = Arc::new(redirect);
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let key_der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key_bytes));
    let signing_key = provider.key_provider.load_private_key(key_der).unwrap();
    let certified = CertifiedKey::new(vec![cert_der], signing_key);
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(FixedResolver(Arc::new(certified))));
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind(bind).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let addr_text = if addr.is_ipv6() {
        format!("[{}]:{}", addr.ip(), addr.port())
    } else {
        addr.to_string()
    };
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else {
                break;
            };
            let acceptor = acceptor.clone();
            let redirect = Arc::clone(&redirect);
            let addr_text = addr_text.clone();
            tokio::spawn(async move {
                let Ok(mut stream) = acceptor.accept(tcp).await else {
                    return;
                };
                let mut buf = vec![0u8; 4096];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("/");
                if let Some(location) = redirect(&addr_text, path) {
                    let response = format!(
                        "HTTP/1.1 301 Moved Permanently\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    );
                    let _ = stream.write_all(response.as_bytes()).await;
                } else {
                    let response =
                        "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok";
                    let _ = stream.write_all(response.as_bytes()).await;
                }
                let _ = stream.shutdown().await;
            });
        }
    });
    if addr.is_ipv6() {
        format!("https://[{}]:{}", addr.ip(), addr.port())
    } else {
        format!("https://{addr}")
    }
}

#[tokio::test]
async fn tls_default_verification_reports_certificate_and_pinning_works() {
    let (cert, key, fingerprint) = self_signed(vec!["localhost".to_string()]);
    let base = start_tls_server_on("127.0.0.1:0", cert, key, |_addr, path| {
        if path == "/redirect" {
            Some("http://127.0.0.1:1/x".to_string())
        } else {
            None
        }
    })
    .await;
    let unpinned = HttpClient::new(HttpConfig::default()).unwrap();
    let err = unpinned
        .read_small(&format!("{base}/file"), 10)
        .await
        .unwrap_err();
    match err {
        ProtocolError::CertificateUntrusted(info) => {
            assert_eq!(info.sha256, fingerprint);
            assert!(!info.subject.is_empty());
            assert!(!info.not_before.is_empty());
            assert!(!info.not_after.is_empty());
        }
        other => panic!("expected certificate error, got {other:?}"),
    }
    let wrong = HttpClient::new_for_url(
        HttpConfig::default().with_pinned_cert_sha256("00".repeat(32)),
        &base,
    )
    .unwrap();
    let err = wrong
        .read_small(&format!("{base}/file"), 10)
        .await
        .unwrap_err();
    assert!(matches!(err, ProtocolError::CertificateUntrusted(_)));

    let pinned = HttpClient::new_for_url(
        HttpConfig::default().with_pinned_cert_sha256(fingerprint.clone()),
        &base,
    )
    .unwrap();
    assert_eq!(
        &pinned
            .read_small(&format!("{base}/file"), 10)
            .await
            .unwrap()[..],
        b"ok"
    );

    let err = pinned
        .read_small(&format!("{base}/redirect"), 10)
        .await
        .unwrap_err();
    assert!(matches!(err, ProtocolError::InvalidResponse(_)));
    assert!(err.to_string().contains("https to http"));
}

#[tokio::test]
async fn pinned_origin_redirect_to_ca_signed_origin_uses_normal_verification() {
    let (pinned_cert, pinned_key, fingerprint) = self_signed(vec!["localhost".to_string()]);
    let (leaf_cert, leaf_key, ca_der) = ca_signed(vec!["localhost".to_string()]);
    let target_base = start_tls_server_on("127.0.0.1:0", leaf_cert.clone(), leaf_key, |_, _| None)
        .await
        .replace("127.0.0.1", "localhost");
    let target_url = format!("{target_base}/target");
    let origin = start_tls_server_on("127.0.0.1:0", pinned_cert, pinned_key, move |_, path| {
        if path == "/jump" {
            Some(target_url.clone())
        } else {
            None
        }
    })
    .await;
    let client = HttpClient::new_for_url(
        HttpConfig::default()
            .with_pinned_cert_sha256(fingerprint.clone())
            .with_root_certificate(ca_der),
        &origin,
    )
    .unwrap();
    let body = client
        .read_small(&format!("{origin}/jump"), 10)
        .await
        .unwrap();
    assert_eq!(&body[..], b"ok");
}

#[tokio::test]
async fn same_pinned_cert_on_another_host_is_rejected() {
    let (cert, key, fingerprint) = self_signed(vec!["localhost".to_string()]);
    let origin = start_tls_server_on("127.0.0.1:0", cert.clone(), key.clone(), |_, _| None).await;
    let other = start_tls_server_on("[::1]:0", cert, key, |_, _| None).await;
    let client = HttpClient::new_for_url(
        HttpConfig::default().with_pinned_cert_sha256(fingerprint),
        &origin,
    )
    .unwrap();
    assert_eq!(
        &client
            .read_small(&format!("{origin}/file"), 10)
            .await
            .unwrap()[..],
        b"ok"
    );
    let err = client
        .read_small(&format!("{other}/file"), 10)
        .await
        .unwrap_err();
    assert!(
        matches!(err, ProtocolError::CertificateUntrusted(_)),
        "same cert on another host must be rejected: {err:?}"
    );
}

#[tokio::test]
async fn pinned_cert_without_private_key_cannot_handshake() {
    let (cert, _key, fingerprint) = self_signed(vec!["localhost".to_string()]);
    let wrong_key = KeyPair::generate().unwrap().serialize_der();
    let url = start_tls_server_on("127.0.0.1:0", cert, wrong_key, |_, _| None).await;
    let client = HttpClient::new_for_url(
        HttpConfig::default().with_pinned_cert_sha256(fingerprint),
        &url,
    )
    .unwrap();
    let result = client.read_small(&format!("{url}/file"), 10).await;
    assert!(
        result.is_err(),
        "handshake with wrong private key must fail"
    );
}

#[tokio::test]
async fn ipv6_pinned_certificate_and_slash_only_downgrade_rewrite() {
    let (cert, key, fingerprint) = self_signed(vec!["localhost".to_string()]);
    let base = start_tls_server_on("[::1]:0", cert, key, |addr, path| {
        if path == "/dir" {
            Some(format!("http://{addr}/dir/"))
        } else {
            None
        }
    })
    .await;
    let unpinned = HttpClient::new(HttpConfig::default()).unwrap();
    let err = unpinned
        .read_small(&format!("{base}/file"), 10)
        .await
        .unwrap_err();
    match err {
        ProtocolError::CertificateUntrusted(info) => assert_eq!(info.sha256, fingerprint),
        other => panic!("expected certificate error, got {other:?}"),
    }
    let pinned = HttpClient::new_for_url(
        HttpConfig::default().with_pinned_cert_sha256(fingerprint),
        &base,
    )
    .unwrap();
    assert_eq!(
        &pinned
            .read_small(&format!("{base}/file"), 10)
            .await
            .unwrap()[..],
        b"ok"
    );
    assert_eq!(
        &pinned.read_small(&format!("{base}/dir"), 10).await.unwrap()[..],
        b"ok"
    );
}
