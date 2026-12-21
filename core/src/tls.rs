use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, ServerConfig, SignatureScheme};

use crate::http::{self, ReadWrite};

pub struct TlsContext {
    pub server: Arc<ServerConfig>,
    pub client: Arc<ClientConfig>,
    pub fingerprint: String,
}

static CTX: OnceLock<TlsContext> = OnceLock::new();

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{:02x}", b)).collect()
}

/// Loads (or creates) a self-signed certificate and builds the rustls configs.
pub fn init(save_dir: &str, data_dir: &str) -> &'static TlsContext {
    CTX.get_or_init(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let base = if data_dir.is_empty() {
            Path::new(save_dir)
                .parent()
                .unwrap_or_else(|| Path::new("/tmp"))
                .to_path_buf()
        } else {
            Path::new(data_dir).to_path_buf()
        };
        let _ = std::fs::create_dir_all(&base);
        let cert_path = base.join("tls_cert.der");
        let key_path = base.join("tls_key.der");

        let loaded = (|| {
            let cert = std::fs::read(&cert_path).ok()?;
            let key = std::fs::read(&key_path).ok()?;
            Some((cert, key))
        })();

        let (cert_der, key_der) = match loaded {
            Some(pair) => pair,
            None => {
                let generated = rcgen::generate_simple_self_signed(vec!["localsend.lite".to_string()])
                    .expect("cert generation");
                let cert = generated.cert.der().as_ref().to_vec();
                let key = generated.key_pair.serialize_der();
                let _ = std::fs::write(&cert_path, &cert);
                let _ = std::fs::write(&key_path, &key);
                (cert, key)
            }
        };

        let fingerprint = hex(ring::digest::digest(&ring::digest::SHA256, &cert_der).as_ref());

        let server = ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(cert_der.clone())],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key_der.clone())),
            )
            .expect("server tls config");

        let provider = rustls::crypto::ring::default_provider();
        let client = ClientConfig::builder()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AcceptAnyCert(Arc::new(provider))))
            .with_client_auth_cert(
                vec![CertificateDer::from(cert_der.clone())],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key_der.clone())),
            )
            .expect("client tls config");

        TlsContext {
            server: Arc::new(server),
            client: Arc::new(client),
            fingerprint,
        }
    })
}

pub fn context() -> Option<&'static TlsContext> {
    CTX.get()
}

pub fn connect(host: &str, port: u16, tls: bool, timeout: Duration) -> io::Result<Box<dyn ReadWrite>> {
    let tcp = http::connect_tcp(host, port, timeout)?;
    if !tls {
        return Ok(Box::new(tcp));
    }
    let ctx = context().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "TLS not initialised"))?;
    let name = match host.parse::<std::net::IpAddr>() {
        Ok(ip) => ServerName::IpAddress(ip.into()),
        Err(_) => ServerName::try_from(host.to_string())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "bad server name"))?,
    };
    let conn = rustls::ClientConnection::new(ctx.client.clone(), name)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    Ok(Box::new(rustls::StreamOwned::new(conn, tcp)))
}

pub fn wrap_server(tcp: TcpStream) -> io::Result<Box<dyn ReadWrite>> {
    let ctx = context().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "TLS not initialised"))?;
    let conn = rustls::ServerConnection::new(ctx.server.clone())
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    Ok(Box::new(rustls::StreamOwned::new(conn, tcp)))
}

#[derive(Debug)]
struct AcceptAnyCert(Arc<rustls::crypto::CryptoProvider>);

impl ServerCertVerifier for AcceptAnyCert {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        // LocalSend identifies peers by fingerprint and uses self-signed certs.
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

/// Convenience for callers that need a plain owned stream.
pub fn _assert_traits(mut s: Box<dyn ReadWrite>) -> usize {
    let mut buf = [0u8; 1];
    let _ = s.read(&mut buf);
    let _ = s.write(&buf);
    0
}
