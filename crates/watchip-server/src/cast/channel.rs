//! A connection to one Cast device: TLS on port 8009, carrying
//! `CastMessage`s with JSON payloads.
//!
//! Cast devices present a self-signed certificate, so it isn't verified
//! (Google's own senders check it against Google's device certificate
//! authority with a separate challenge, which Watchip doesn't need: it only
//! tells the device what to play).
//!
//! Messages are addressed with a source and a destination id: Watchip is
//! always `sender-watchip`; the device itself is `receiver-0`, and a running
//! receiver app has its own id (its "transport id"). Requests carry a
//! `requestId` that the reply repeats.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, anyhow, bail};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tokio::time::Instant;
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::client::danger::{
    HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier,
};
use tokio_rustls::rustls::crypto::{CryptoProvider, aws_lc_rs};
use tokio_rustls::rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use tokio_rustls::rustls::{self, ClientConfig, DigitallySignedStruct, SignatureScheme};

use super::protocol::{CastMessage, MAX_MESSAGE_BYTES, Payload};

pub const SENDER_ID: &str = "sender-watchip";
pub const PLATFORM_ID: &str = "receiver-0";
pub const NS_CONNECTION: &str = "urn:x-cast:com.google.cast.tp.connection";
pub const NS_HEARTBEAT: &str = "urn:x-cast:com.google.cast.tp.heartbeat";
pub const NS_RECEIVER: &str = "urn:x-cast:com.google.cast.receiver";
pub const NS_MEDIA: &str = "urn:x-cast:com.google.cast.media";

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const PING_EVERY: Duration = Duration::from_secs(5);
/// The connection counts as lost when nothing arrives for this long (the
/// device answers every ping).
const SILENCE_LIMIT: Duration = Duration::from_secs(20);

/// A message from the device, with its JSON payload.
#[derive(Debug, Clone)]
pub struct Incoming {
    pub source: String,
    pub namespace: String,
    pub payload: Value,
}

impl Incoming {
    pub fn kind(&self) -> &str {
        self.payload
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default()
    }
}

/// An open connection. Cheap to share; closes when the device goes away,
/// `close` is called, or the last copy is dropped.
pub struct Channel {
    outgoing: mpsc::UnboundedSender<CastMessage>,
    pending: Mutex<HashMap<i64, oneshot::Sender<Incoming>>>,
    next_request: AtomicI64,
    incoming: broadcast::Sender<Incoming>,
    closed: AtomicBool,
    /// Watchip's own address on the connection, which the device can reach.
    pub local_addr: SocketAddr,
    pub peer_addr: SocketAddr,
}

impl Channel {
    pub async fn connect(addr: SocketAddr) -> anyhow::Result<Arc<Self>> {
        let tcp = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(addr))
            .await
            .map_err(|_| anyhow!("no answer from {addr}"))?
            .with_context(|| format!("connecting to {addr}"))?;
        tcp.set_nodelay(true).ok();
        let local_addr = tcp.local_addr()?;
        let connector = TlsConnector::from(Arc::new(tls_config()?));
        let name = ServerName::IpAddress(addr.ip().into());
        let tls = tokio::time::timeout(CONNECT_TIMEOUT, connector.connect(name, tcp))
            .await
            .map_err(|_| anyhow!("{addr} didn't complete the TLS handshake"))?
            .with_context(|| format!("TLS handshake with {addr}"))?;

        let (outgoing, outgoing_rx) = mpsc::unbounded_channel();
        let (incoming, _) = broadcast::channel(64);
        let channel = Arc::new(Self {
            outgoing,
            pending: Mutex::new(HashMap::new()),
            next_request: AtomicI64::new(1),
            incoming,
            closed: AtomicBool::new(false),
            local_addr,
            peer_addr: addr,
        });
        tokio::spawn(run(tls, outgoing_rx, Arc::downgrade(&channel)));
        Ok(channel)
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Relaxed)
    }

    /// Every message from now on, including replies to requests.
    pub fn subscribe(&self) -> broadcast::Receiver<Incoming> {
        self.incoming.subscribe()
    }

    /// Sends a message without waiting for anything.
    pub fn send(&self, destination: &str, namespace: &str, payload: &Value) -> anyhow::Result<()> {
        if self.is_closed() {
            bail!("the connection to the device was lost");
        }
        let message = CastMessage::text(SENDER_ID, destination, namespace, payload.to_string());
        self.outgoing
            .send(message)
            .map_err(|_| anyhow!("the connection to the device was lost"))
    }

    /// Sends a request and waits for the message that answers it.
    pub async fn request(
        &self,
        destination: &str,
        namespace: &str,
        mut payload: Value,
    ) -> anyhow::Result<Incoming> {
        let id = self.next_request.fetch_add(1, Ordering::Relaxed);
        payload["requestId"] = json!(id);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(id, tx);
        if let Err(err) = self.send(destination, namespace, &payload) {
            self.pending.lock().unwrap().remove(&id);
            return Err(err);
        }
        let kind = payload["type"].as_str().unwrap_or("request").to_string();
        match tokio::time::timeout(REQUEST_TIMEOUT, rx).await {
            Ok(Ok(reply)) => Ok(reply),
            Ok(Err(_)) => bail!("the connection to the device was lost"),
            Err(_) => {
                self.pending.lock().unwrap().remove(&id);
                bail!("the device didn't answer {kind}")
            }
        }
    }

    /// Opens a virtual connection to `destination` (the device, or an app
    /// running on it); the device ignores messages to unconnected ids.
    pub fn open(&self, destination: &str) -> anyhow::Result<()> {
        self.send(
            destination,
            NS_CONNECTION,
            &json!({
                "type": "CONNECT",
                "origin": {},
                "userAgent": concat!("Watchip/", env!("CARGO_PKG_VERSION")),
            }),
        )
    }

    /// Closes the connection.
    pub fn close(&self) {
        let _ = self.send(PLATFORM_ID, NS_CONNECTION, &json!({ "type": "CLOSE" }));
        self.closed.store(true, Ordering::Relaxed);
        self.pending.lock().unwrap().clear();
    }

    fn dispatch(&self, message: Incoming) {
        if let Some(id) = message.payload.get("requestId").and_then(Value::as_i64)
            && id != 0
            && let Some(waiter) = self.pending.lock().unwrap().remove(&id)
        {
            let _ = waiter.send(message.clone());
        }
        let _ = self.incoming.send(message);
    }
}

impl Drop for Channel {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Relaxed);
    }
}

/// Reads and writes the TLS stream until the connection ends. Reading
/// has its own task, since a frame read can't be interrupted halfway.
async fn run<S>(
    stream: S,
    mut outgoing: mpsc::UnboundedReceiver<CastMessage>,
    channel: std::sync::Weak<Channel>,
) where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + 'static,
{
    let (mut reader, mut writer) = tokio::io::split(stream);
    let (stop, mut stopped) = watch::channel(false);
    let last_heard = Arc::new(Mutex::new(Instant::now()));
    let (read_done, mut reading_ended) = oneshot::channel::<()>();

    let reading = tokio::spawn({
        let channel = channel.clone();
        let last_heard = last_heard.clone();
        async move {
            let result: anyhow::Result<()> = async {
                loop {
                    let message = tokio::select! {
                        frame = read_frame(&mut reader) => frame?,
                        _ = stopped.changed() => return Ok(()),
                    };
                    *last_heard.lock().unwrap() = Instant::now();
                    let Some(channel) = channel.upgrade() else {
                        return Ok(());
                    };
                    let Payload::Text(text) = &message.payload else {
                        continue;
                    };
                    let incoming = Incoming {
                        source: message.source.clone(),
                        namespace: message.namespace.clone(),
                        payload: serde_json::from_str(text).unwrap_or(Value::Null),
                    };
                    if incoming.namespace == NS_HEARTBEAT && incoming.kind() == "PING" {
                        let pong = CastMessage::text(
                            SENDER_ID,
                            &message.source,
                            NS_HEARTBEAT,
                            r#"{"type":"PONG"}"#,
                        );
                        let _ = channel.outgoing.send(pong);
                        continue;
                    }
                    let platform_closed = incoming.namespace == NS_CONNECTION
                        && incoming.kind() == "CLOSE"
                        && incoming.source == PLATFORM_ID;
                    channel.dispatch(incoming);
                    if platform_closed {
                        return Ok(());
                    }
                }
            }
            .await;
            if let Err(err) = result {
                tracing::debug!("cast connection ended: {err:#}");
            }
            let _ = read_done.send(());
        }
    });

    let mut ping = tokio::time::interval(PING_EVERY);
    let writing: anyhow::Result<()> = async {
        loop {
            tokio::select! {
                message = outgoing.recv() => {
                    let Some(message) = message else { return Ok(()) };
                    writer.write_all(&message.frame()).await?;
                    if is_platform_close(&message) {
                        writer.flush().await?;
                        return Ok(());
                    }
                }
                _ = ping.tick() => {
                    if last_heard.lock().unwrap().elapsed() > SILENCE_LIMIT {
                        bail!("the device stopped answering");
                    }
                    let ping = CastMessage::text(
                        SENDER_ID, PLATFORM_ID, NS_HEARTBEAT, r#"{"type":"PING"}"#,
                    );
                    writer.write_all(&ping.frame()).await?;
                }
                _ = &mut reading_ended => return Ok(()),
            }
        }
    }
    .await;
    if let Err(err) = &writing {
        tracing::debug!("cast connection ended: {err:#}");
    }
    let _ = stop.send(true);
    let _ = writer.shutdown().await;
    let _ = reading.await;
    if let Some(channel) = channel.upgrade() {
        channel.closed.store(true, Ordering::Relaxed);
        channel.pending.lock().unwrap().clear();
        // Lets listeners notice the end even when nothing else arrives.
        let _ = channel.incoming.send(Incoming {
            source: PLATFORM_ID.into(),
            namespace: NS_CONNECTION.into(),
            payload: json!({ "type": "CLOSE", "reason": "connection lost" }),
        });
    }
}

fn is_platform_close(message: &CastMessage) -> bool {
    message.namespace == NS_CONNECTION
        && message.destination == PLATFORM_ID
        && matches!(&message.payload, Payload::Text(t) if t.contains("\"CLOSE\""))
}

async fn read_frame<R: tokio::io::AsyncRead + Unpin>(
    reader: &mut R,
) -> anyhow::Result<CastMessage> {
    let mut len = [0u8; 4];
    reader.read_exact(&mut len).await?;
    let len = u32::from_be_bytes(len) as usize;
    if len > MAX_MESSAGE_BYTES {
        bail!("the device sent a message of {len} bytes");
    }
    let mut body = vec![0u8; len];
    reader.read_exact(&mut body).await?;
    Ok(CastMessage::decode(&body)?)
}

fn tls_config() -> anyhow::Result<ClientConfig> {
    let provider = Arc::new(aws_lc_rs::default_provider());
    let config = ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AnyCertificate(provider)))
        .with_no_client_auth();
    Ok(config)
}

/// Accepts the device's self-signed certificate, while still checking that
/// the handshake was signed with it.
#[derive(Debug)]
struct AnyCertificate(Arc<CryptoProvider>);

impl ServerCertVerifier for AnyCertificate {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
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
