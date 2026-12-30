//! Session security. The relay routes a bounded five-message handshake.
//! OPAQUE authenticates the target, request, viewer metadata and both TLS
//! certificates. rustls owns the TLS 1.3 traffic keys and record sequences.
//! A paired WebSocket must preserve ordering and never drop encrypted records.
use anyhow::{Context, Result, bail, ensure};
use data_encoding::{BASE64 as B64, HEXUPPER};
use opaque_ke::*;
use rand::rngs::OsRng;
use ring::{digest, hmac, pbkdf2};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    io::{Cursor, Read, Write},
    num::NonZeroU32,
    sync::{Arc, Mutex},
};
use tokio_rustls::rustls::{self, Connection, pki_types::PrivatePkcs8KeyDer};
use tokio_tungstenite::tungstenite::Message;
use zeroize::Zeroizing;

const NAME: &str = "device.yuanlian.invalid";
const ACCOUNT: &[u8] = b"yuanlian/opaque/v1";
pub const UPGRADE: &str = "需要将中继和两端都升级到 v0.15.0 或更高版本，已拒绝明文连接";
const MAX: usize = 34 * 1024 * 1024;
const INVALID: &str = "密码错误或设备验证失败，已停止连接";

struct Suite;
impl CipherSuite for Suite {
    type OprfCs = Ristretto255;
    type KeyExchange = TripleDh<Ristretto255, sha2::Sha512>;
    type Ksf = Stretch;
}
#[derive(Default)]
struct Stretch;
impl ksf::Ksf for Stretch {
    fn hash<L: generic_array::ArrayLength<u8>>(
        &self,
        input: generic_array::GenericArray<u8, L>,
    ) -> std::result::Result<generic_array::GenericArray<u8, L>, errors::InternalError> {
        // OPAQUE has already randomized the input using a fresh OPRF seed per registration.
        let mut output = generic_array::GenericArray::default();
        pbkdf2::derive(
            pbkdf2::PBKDF2_HMAC_SHA512,
            NonZeroU32::new(220_000).unwrap(),
            ACCOUNT,
            &input,
            &mut output,
        );
        Ok(output)
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct Verifier {
    setup: String,
    record: String,
}
impl std::fmt::Debug for Verifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[OPAQUE]")
    }
}
impl Verifier {
    pub fn new(password: &str) -> Result<Self> {
        ensure!(!password.is_empty());
        let setup = ServerSetup::<Suite>::new(&mut OsRng);
        let p = password.as_bytes();
        let a = ClientRegistration::<Suite>::start(&mut OsRng, p)?;
        let b = ServerRegistration::start(&setup, a.message, ACCOUNT)?;
        let c = a
            .state
            .finish(&mut OsRng, p, b.message, Default::default())?;
        let record = ServerRegistration::finish(c.message);
        Ok(Self {
            setup: B64.encode(&setup.serialize()),
            record: B64.encode(&record.serialize()),
        })
    }
}

#[derive(Serialize, Deserialize)]
struct Identity {
    cert: String,
    key: String,
}
#[cfg(any(test, target_os = "linux"))]
#[path = "secure/linux_identity.rs"]
mod linux_identity;
#[cfg(any(target_os = "macos", all(windows,test)))]
pub fn fresh_identity() -> Result<String> {
    Ok(serde_json::to_string(&Identity::new()?)?)
}

impl Identity {
    fn new() -> Result<Self> {
        let pair = rcgen::generate_simple_self_signed(vec![NAME.into()])?;
        Ok(Self {
            cert: B64.encode(pair.cert.der()),
            key: B64.encode(&pair.key_pair.serialize_der()),
        })
    }
    #[cfg(all(target_os = "linux", not(test)))]
    fn load() -> Result<Arc<Self>> {
        // Recheck the collection and profile on every new authentication.
        linux_identity::load(
            &crate::host_config::config_dir(),
            crate::vault::get,
            crate::vault::linux::create_identity,
        ).map(Arc::new)
    }
    #[cfg(any(test, not(target_os = "linux")))]
    fn load() -> Result<Arc<Self>> {
        static CACHE: Mutex<Option<Arc<Identity>>> = Mutex::new(None);
        let mut cache = CACHE.lock().unwrap();
        if let Some(d) = cache.as_ref() {
            return Ok(d.clone());
        }
        let id = crate::vault::account(&crate::host_config::config_dir(), "identity-v1");
        let data = match crate::vault::get(&id).context("无法读取本机凭据库中的设备证书")?
        {
            Some(data) => serde_json::from_str(&Zeroizing::new(data))?,
            None => {
                let identity = Self::new()?;
                crate::vault::put(&id, Some(&Zeroizing::new(serde_json::to_string(&identity)?)))
                    .context("无法保存设备证书，请检查本机凭据库")?;
                identity
            }
        };
        let d = Arc::new(data);
        *cache = Some(d.clone());
        Ok(d)
    }
    fn tls(&self, peer: &[u8], client: bool) -> Result<Connection> {
        let mut roots = rustls::RootCertStore::empty();
        roots.add(peer.to_vec().into())?;
        let certs = vec![decode(&self.cert)?.into()];
        let key = PrivatePkcs8KeyDer::from(decode(&self.key)?).into();
        use rustls::crypto::ring::{cipher_suite::*, kx_group::X25519};
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::CryptoProvider {
            cipher_suites: vec![TLS13_AES_256_GCM_SHA384, TLS13_CHACHA20_POLY1305_SHA256],
            kx_groups: vec![X25519],
            ..rustls::crypto::ring::default_provider()
        });
        let versions = &[&rustls::version::TLS13];
        let mut conn = if client {
            let cfg = rustls::ClientConfig::builder_with_provider(provider)
                .with_protocol_versions(versions)?
                .with_root_certificates(roots)
                .with_client_auth_cert(certs, key)?;
            Connection::Client(rustls::ClientConnection::new(
                Arc::new(cfg),
                NAME.try_into()?,
            )?)
        } else {
            let verify = rustls::server::WebPkiClientVerifier::builder_with_provider(
                Arc::new(roots),
                provider.clone(),
            )
            .build()?;
            let mut cfg = rustls::ServerConfig::builder_with_provider(provider)
                .with_protocol_versions(versions)?
                .with_client_cert_verifier(verify)
                .with_single_cert(certs, key)?;
            cfg.send_tls13_tickets = 0;
            Connection::Server(rustls::ServerConnection::new(Arc::new(cfg))?)
        };
        conn.set_buffer_limit(Some(MAX + 1024 * 1024));
        Ok(conn)
    }
}
fn decode(s: &str) -> Result<Vec<u8>> {
    Ok(B64.decode(s.as_bytes())?)
}
fn fingerprint(cert: &[u8]) -> String {
    HEXUPPER.encode(digest::digest(&digest::SHA256, cert).as_ref())
}
pub fn local_fingerprint() -> Result<String> {
    Ok(fingerprint(&decode(&Identity::load()?.cert)?))
}
fn flush(c: &mut Connection) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    while c.wants_write() {
        ensure!(c.write_tls(&mut buf)? > 0);
    }
    Ok(buf)
}
fn read(c: &mut Connection, data: &[u8]) -> Result<Vec<u8>> {
    ensure!(!data.is_empty() && data.len() <= MAX + 1024 * 1024);
    let mut cur = Cursor::new(data);
    let mut plain = Vec::new();
    while cur.position() < data.len() as u64 {
        ensure!(c.read_tls(&mut cur)? > 0);
        let state = c.process_new_packets()?;
        ensure!(!state.peer_has_closed());
        let n = state.plaintext_bytes_to_read();
        if n > 0 {
            let at = plain.len();
            ensure!(at + n <= MAX);
            plain.resize(at + n, 0);
            c.reader().read_exact(&mut plain[at..])?;
        }
    }
    Ok(plain)
}

pub struct Channel {
    conn: Mutex<Connection>,
    pub fingerprint: String,
    pub cipher: &'static str,
    binding: hmac::Key,
}
impl Channel {
    fn new(c: Connection, peer: &[u8], secret: &[u8]) -> Result<Arc<Self>> {
        ensure!(!c.is_handshaking() && !c.wants_write());
        ensure!(
            c.peer_certificates()
                .and_then(|a| a.first())
                .is_some_and(|der| der.as_ref() == peer),
            INVALID
        );
        let cipher = match c.negotiated_cipher_suite().unwrap().suite() {
            rustls::CipherSuite::TLS13_AES_256_GCM_SHA384 => "AES-256-GCM",
            rustls::CipherSuite::TLS13_CHACHA20_POLY1305_SHA256 => "ChaCha20-Poly1305",
            _ => bail!("TLS 算法不匹配"),
        };
        let key = Zeroizing::new(c.export_keying_material(
            [0u8; 32],
            b"EXPORTER-Yuanlian-session-v1",
            Some(secret),
        )?);
        Ok(Arc::new(Self {
            conn: Mutex::new(c),
            fingerprint: fingerprint(peer),
            cipher,
            binding: hmac::Key::new(hmac::HMAC_SHA256, key.as_ref()),
        }))
    }
    pub fn approval(&self, name: &str, platform: &str) -> String {
        let context = json!(["approved", name, platform]).to_string();
        B64.encode(hmac::sign(&self.binding, context.as_bytes()).as_ref())
    }
    pub fn verify(&self, proof: &Value, name: &str, platform: &str) -> Result<()> {
        let context = json!(["approved", name, platform]).to_string();
        hmac::verify(
            &self.binding,
            context.as_bytes(),
            &decode(proof.as_str().unwrap_or(""))?,
        )
        .map_err(|_| anyhow::anyhow!(INVALID))
    }
    /// Bound to the authenticated session. Never sent to the relay or persisted.
    pub fn resume_password(&self) -> String {
        B64.encode(hmac::sign(&self.binding, b"yuanlian-route-resume-v1").as_ref())
    }
    pub fn token(&self) -> [u8; 32] {
        hmac::sign(&self.binding, b"quic-token")
            .as_ref()
            .try_into()
            .unwrap()
    }
    pub fn bind_offer(&self, cert: &mut Vec<u8>) {
        let tag = hmac::sign(&self.binding, &[b"quic-cert:".as_slice(), cert].concat());
        cert.extend_from_slice(tag.as_ref());
    }
    pub fn check_offer(&self, mut cert: Vec<u8>) -> Result<Vec<u8>> {
        ensure!((160..=2048).contains(&cert.len()));
        let tag = cert.split_off(cert.len() - 32);
        hmac::verify(
            &self.binding,
            &[b"quic-cert:".as_slice(), &cert].concat(),
            &tag,
        )
        .map_err(|_| anyhow::anyhow!(INVALID))?;
        Ok(cert)
    }
    pub fn seal(&self, msg: Message) -> Result<Message> {
        let kind = match msg {
            Message::Text(_) => 1,
            Message::Binary(_) => 2,
            _ => bail!("非法负载"),
        };
        let data = msg.into_data();
        ensure!(data.len() + 5 <= MAX);
        let mut buf = Vec::with_capacity(data.len() + 5);
        buf.push(kind);
        buf.extend_from_slice(&(data.len() as u32).to_be_bytes());
        buf.extend_from_slice(&data);
        let mut c = self.conn.lock().unwrap();
        c.writer().write_all(&buf)?;
        Ok(Message::Binary(flush(&mut c)?.into()))
    }
    pub fn open(&self, bytes: &[u8]) -> Result<Message> {
        let mut buf = read(&mut self.conn.lock().unwrap(), bytes)?;
        ensure!(
            buf.len() >= 5 && u32::from_be_bytes(buf[1..5].try_into()?) as usize == buf.len() - 5
        );
        let kind = buf[0];
        buf.drain(..5);
        match kind {
            1 => Ok(Message::Text(String::from_utf8(buf)?.into())),
            2 => Ok(Message::Binary(buf.into())),
            _ => bail!("非法负载"),
        }
    }
}

enum Stage {
    Start,
    Client(ClientLogin<Suite>),
    Server(ServerLogin<Suite>, Vec<u8>),
    Tls(Connection, Zeroizing<Vec<u8>>),
    Done,
}
pub struct Exchange {
    target: String,
    request: String,
    me: Arc<Identity>,
    peer: Vec<u8>,
    pub viewer: Value,
    stage: Stage,
    pub channel: Option<Arc<Channel>>,
}
impl Exchange {
    pub fn host(target: &str, request: &str) -> Result<Self> {
        ensure!(!target.is_empty() && !request.is_empty() && request.len() <= 128);
        Ok(Self {
            target: target.into(),
            request: request.into(),
            me: Identity::load()?,
            peer: vec![],
            viewer: Value::Null,
            stage: Stage::Start,
            channel: None,
        })
    }
    pub fn viewer(
        target: &str,
        request: &str,
        viewer: Value,
        password: &str,
    ) -> Result<(Self, String)> {
        let mut s = Self::host(target, request)?;
        let a = ClientLogin::<Suite>::start(&mut OsRng, password.as_bytes())?;
        s.stage = Stage::Client(a.state);
        s.viewer = viewer;
        let msg = json!([s.me.cert, B64.encode(&a.message.serialize()), s.viewer]);
        Ok((s, msg.to_string()))
    }
    fn context(&mut self, cert: &Value, client: bool) -> Result<Vec<u8>> {
        let other = cert.as_str().context(INVALID)?;
        self.peer = decode(other)?;
        ensure!((128..=1536).contains(&self.peer.len()) && self.viewer.to_string().len() < 1536);
        let (a, b) = if client {
            (self.me.cert.as_str(), other)
        } else {
            (other, self.me.cert.as_str())
        };
        Ok(serde_json::to_vec(&(
            "yuanlian/v1",
            &self.target,
            &self.request,
            &self.viewer,
            a,
            b,
        ))?)
    }
    pub fn step(
        &mut self,
        data: &str,
        verifier: Option<&Verifier>,
        password: &str,
    ) -> Result<Option<String>> {
        self.step_with_code(data, verifier, password, "")
    }
    pub fn step_with_code(
        &mut self,
        data: &str,
        verifier: Option<&Verifier>,
        password: &str,
        code: &str,
    ) -> Result<Option<String>> {
        ensure!(data.len() <= 16384);
        let m: Value = serde_json::from_str(data)?;
        let bytes = |i: usize| decode(m[i].as_str().context(INVALID)?);
        let out = match std::mem::replace(&mut self.stage, Stage::Done) {
            Stage::Start => {
                let v = verifier.context(INVALID)?;
                self.viewer = m[2].clone();
                let ctx = self.context(&m[0], false)?;
                let setup = ServerSetup::<Suite>::deserialize(&decode(&v.setup)?)?;
                let file = ServerRegistration::<Suite>::deserialize(&decode(&v.record)?)?;
                let b = ServerLogin::start(
                    &mut OsRng,
                    &setup,
                    Some(file),
                    CredentialRequest::deserialize(&bytes(1)?)?,
                    ACCOUNT,
                    ServerLoginParameters {
                        context: Some(&ctx),
                        ..Default::default()
                    },
                )?;
                self.stage = Stage::Server(b.state, ctx);
                json!([self.me.cert, B64.encode(&b.message.serialize())])
            }
            Stage::Client(state) => {
                let ctx = self.context(&m[0], true)?;
                let d = state
                    .finish(
                        &mut OsRng,
                        password.as_bytes(),
                        CredentialResponse::deserialize(&bytes(1)?)?,
                        ClientLoginFinishParameters {
                            context: Some(&ctx),
                            ..Default::default()
                        },
                    )
                    .context(INVALID)?;
                let mut tls = self.me.tls(&self.peer, true)?;
                let hello = flush(&mut tls)?;
                self.stage = Stage::Tls(tls, Zeroizing::new(d.session_key.to_vec()));
                json!([B64.encode(&d.message.serialize()), B64.encode(&hello)])
            }
            Stage::Server(state, ctx) => {
                let d = state
                    .finish(
                        CredentialFinalization::deserialize(&bytes(0)?)?,
                        ServerLoginParameters {
                            context: Some(&ctx),
                            ..Default::default()
                        },
                    )
                    .context(INVALID)?;
                let mut tls = self.me.tls(&self.peer, false)?;
                ensure!(read(&mut tls, &bytes(1)?)?.is_empty() && tls.is_handshaking());
                let hello = flush(&mut tls)?;
                self.stage = Stage::Tls(tls, Zeroizing::new(d.session_key.to_vec()));
                json!([B64.encode(&hello)])
            }
            Stage::Tls(mut tls, key) => {
                ensure!(read(&mut tls, &bytes(0)?)?.is_empty());
                let finish = flush(&mut tls)?;
                self.channel = Some(Channel::new(tls, &self.peer, &key)?);
                if finish.is_empty() {
                    return Ok(None);
                }
                if code.is_empty() {
                    json!([B64.encode(&finish)])
                } else {
                    ensure!(code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit()));
                    let wrapped = self
                        .channel
                        .as_ref()
                        .context(INVALID)?
                        .seal(Message::text(code.to_owned()))?;
                    json!([B64.encode(&finish), B64.encode(&wrapped.into_data())])
                }
            }
            Stage::Done => bail!(INVALID),
        };
        Ok(Some(out.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    pub fn pair() -> (Arc<Channel>, Arc<Channel>) {
        let v = Verifier::new("pw-secret").unwrap();
        let (mut a, msg) =
            Exchange::viewer("123456789", "session", json!({"id":"alice"}), "pw-secret").unwrap();
        let mut b = Exchange::host("123456789", "session").unwrap();
        b.me = Arc::new(Identity::new().unwrap());
        let m = b.step(&msg, Some(&v), "").unwrap().unwrap();
        let m = a.step(&m, None, "pw-secret").unwrap().unwrap();
        let m = b.step(&m, None, "").unwrap().unwrap();
        let m = a.step(&m, None, "").unwrap().unwrap();
        assert!(b.step(&m, None, "").unwrap().is_none());
        (a.channel.unwrap(), b.channel.unwrap())
    }
    #[test]
    fn final_record_carries_second_factor_inside_tls() {
        let v = Verifier::new("first").unwrap();
        let (mut a, msg) =
            Exchange::viewer("123456789", "session", json!({"id":"viewer"}), "first").unwrap();
        let mut b = Exchange::host("123456789", "session").unwrap();
        let m = b.step(&msg, Some(&v), "").unwrap().unwrap();
        let m = a.step(&m, None, "first").unwrap().unwrap();
        let m = b.step(&m, None, "").unwrap().unwrap();
        let m = a.step_with_code(&m, None, "", "987654").unwrap().unwrap();
        assert!(b.step(&m, None, "").unwrap().is_none());
        let last: Value = serde_json::from_str(&m).unwrap();
        let packet = decode(last[1].as_str().unwrap()).unwrap();
        let c = b.channel.unwrap();
        assert_eq!(c.open(&packet).unwrap(), Message::text("987654"));
        let data = a.channel.unwrap().seal(Message::text("next")).unwrap();
        assert_eq!(c.open(&data.into_data()).unwrap(), Message::text("next"));
    }
    #[test]
    fn mutual_tls_and_replay() {
        let (a, b) = pair();
        a.verify(&json!(b.approval("Mac", "macos")), "Mac", "macos")
            .unwrap();
        assert!(
            a.verify(&json!(b.approval("Mac", "macos")), "other", "macos")
                .is_err()
        );
        assert!(a.verify(&json!(""), "", "").is_err());
        assert_eq!(a.token(), b.token());
        let mut cert = vec![7; 400];
        a.bind_offer(&mut cert);
        assert!(b.check_offer(cert.clone()).is_ok());
        cert[1] ^= 1;
        assert!(b.check_offer(cert).is_err());
        let packet = a.seal(Message::text("sensitive-text")).unwrap().into_data();
        assert!(!packet.windows(14).any(|w| w == b"sensitive-text"));
        assert_eq!(b.open(&packet).unwrap(), Message::text("sensitive-text"));
        for n in [1, 131072, 5 * 1024 * 1024] {
            let data = Message::binary(vec![3; n]);
            let bytes = b.seal(data.clone()).unwrap().into_data();
            assert_eq!(a.open(&bytes).unwrap(), data);
        }
        let mut bytes = b
            .seal(Message::text("secret"))
            .unwrap()
            .into_data()
            .to_vec();
        assert!(b.open(&packet).is_err());
        let i = bytes.len() - 1;
        bytes[i] ^= 1;
        assert!(a.open(&bytes).is_err());
    }
    #[test]
    fn wrong_password_or_swapped_request() {
        let v = Verifier::new("pw-secret").unwrap();
        for (p, r) in [("oops", "req"), ("pw-secret", "other")] {
            let (mut a, msg) = Exchange::viewer("123456789", "req", Value::Null, p).unwrap();
            let mut b = Exchange::host("123456789", r).unwrap();
            let m = b.step(&msg, Some(&v), "").unwrap().unwrap();
            assert!(a.step(&m, None, p).is_err());
            assert!(a.channel.is_none() && b.channel.is_none());
        }
    }
}
