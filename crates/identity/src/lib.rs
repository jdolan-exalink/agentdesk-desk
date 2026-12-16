use argon2::{
    password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::Path;
use thiserror::Error;

pub mod release;

const NOISE_PATTERN: &str = "Noise_XX_25519_ChaChaPoly_BLAKE2s";
const NOISE_MAX_CHUNK_PLAIN: usize = 60 * 1024;
const NOISE_MAX_PAYLOAD: usize = 16 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum IdentityError {
    #[error("cryptographic error: {0}")]
    Crypto(String),
    #[error("noise protocol error: {0}")]
    Noise(#[from] snow::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("invalid framing")]
    InvalidFrame,
    #[error("peer identity: {0}")]
    PeerIdentity(String),
}

/// Prefijo de la prueba de identidad que viaja dentro del handshake Noise.
const PEER_PROOF_MAGIC: &[u8; 4] = b"ADI1";
/// Contexto firmado junto con la clave estática Noise (separa este uso de la clave Ed25519
/// de cualquier otra firma que haga el equipo: registro, tareas, releases).
const PEER_PROOF_CONTEXT: &[u8] = b"agentdesk-noise-static-key:v1:";
const PEER_PROOF_LEN: usize = 4 + 32 + 64;

fn peer_proof_message(noise_static_pub: &[u8]) -> Vec<u8> {
    let mut msg = Vec::with_capacity(PEER_PROOF_CONTEXT.len() + noise_static_pub.len());
    msg.extend_from_slice(PEER_PROOF_CONTEXT);
    msg.extend_from_slice(noise_static_pub);
    msg
}

/// Verifica la prueba de identidad que mandó el otro extremo en el handshake.
///
/// - Payload vacío: el otro extremo es una versión vieja que no manda identidad → `Ok(None)`.
/// - Payload con prueba válida → `Ok(Some(clave pública Ed25519 en hex))`.
/// - Cualquier otra cosa (firma mala, formato raro) → error: nunca se acepta en silencio.
pub fn verify_noise_peer_proof(
    payload: &[u8],
    remote_noise_static: &[u8],
) -> Result<Option<String>, IdentityError> {
    if payload.is_empty() {
        return Ok(None);
    }
    if payload.len() != PEER_PROOF_LEN || &payload[..4] != PEER_PROOF_MAGIC {
        return Err(IdentityError::PeerIdentity("prueba de identidad con formato inválido".into()));
    }
    if remote_noise_static.len() != 32 {
        return Err(IdentityError::PeerIdentity("el otro extremo no presentó clave estática".into()));
    }
    let pk_hex = hex::encode(&payload[4..36]);
    let ok = DeviceIdentity::verify_hex(&pk_hex, &peer_proof_message(remote_noise_static), &payload[36..])?;
    if !ok {
        return Err(IdentityError::PeerIdentity("la firma de identidad del otro extremo no es válida".into()));
    }
    Ok(Some(pk_hex))
}

/// Huella corta y legible de una clave pública Ed25519 (hex): `AB12 CD34 EF56 7890`.
pub fn identity_fingerprint(pubkey_hex: &str) -> String {
    let digest = Sha256::digest(pubkey_hex.trim().to_ascii_lowercase().as_bytes());
    let hex = hex::encode(&digest[..8]).to_uppercase();
    hex.as_bytes()
        .chunks(4)
        .map(|c| std::str::from_utf8(c).unwrap_or(""))
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn generate_high_entropy_token() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn generate_short_code(prefix: &str) -> String {
    let mut bytes = [0u8; 4];
    OsRng.fill_bytes(&mut bytes);
    let num = u32::from_be_bytes(bytes) % 900_000 + 100_000;
    format!("{prefix}-{num}")
}

pub fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hex::encode(hasher.finalize())
}

pub fn hash_password(password: &str) -> Result<String, IdentityError> {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| IdentityError::Crypto(e.to_string()))
}

pub fn verify_password(password: &str, hash: &str) -> Result<bool, IdentityError> {
    let parsed =
        PasswordHash::new(hash).map_err(|e| IdentityError::Crypto(e.to_string()))?;
    Ok(Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok())
}

// ---------------------------------------------------------------------------
// Device Ed25519 Identity + Windows DPAPI Persistence
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize, Deserialize)]
struct StoredIdentity {
    ed25519_seed_hex: String,
}

#[derive(Clone)]
pub struct DeviceIdentity {
    signing_key: SigningKey,
}

impl DeviceIdentity {
    pub fn generate() -> Self {
        let mut seed = [0u8; 32];
        OsRng.fill_bytes(&mut seed);
        Self {
            signing_key: SigningKey::from_bytes(&seed),
        }
    }

    pub fn public_key_hex(&self) -> String {
        hex::encode(self.signing_key.verifying_key().to_bytes())
    }

    pub fn sign(&self, message: &[u8]) -> Vec<u8> {
        self.signing_key.sign(message).to_bytes().to_vec()
    }

    /// Prueba de identidad para el handshake Noise: firma la clave estática Noise de esta
    /// sesión con la identidad Ed25519 del equipo (la misma que conoce el servidor).
    pub fn noise_peer_proof(&self, noise_static_pub: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(PEER_PROOF_LEN);
        out.extend_from_slice(PEER_PROOF_MAGIC);
        out.extend_from_slice(&self.signing_key.verifying_key().to_bytes());
        out.extend_from_slice(&self.sign(&peer_proof_message(noise_static_pub)));
        out
    }

    pub fn verify_hex(
        pubkey_hex: &str,
        message: &[u8],
        signature_bytes: &[u8],
    ) -> Result<bool, IdentityError> {
        let pk_raw = hex::decode(pubkey_hex)
            .map_err(|e| IdentityError::Crypto(e.to_string()))?;
        let pk_arr: [u8; 32] = pk_raw
            .try_into()
            .map_err(|_| IdentityError::Crypto("invalid pubkey length".into()))?;
        let vk = VerifyingKey::from_bytes(&pk_arr)
            .map_err(|e| IdentityError::Crypto(e.to_string()))?;
        let sig_arr: [u8; 64] = signature_bytes
            .try_into()
            .map_err(|_| IdentityError::Crypto("invalid signature length".into()))?;
        let sig = Signature::from_bytes(&sig_arr);
        Ok(vk.verify(message, &sig).is_ok())
    }

    /// Load an existing registration without ever generating a replacement key.
    pub fn load_existing(path: &Path) -> Result<Self, IdentityError> {
        let raw = fs::read(path)?;
        let plain = dpapi_unprotect(&raw).unwrap_or(raw);
        let stored: StoredIdentity = serde_json::from_slice(&plain)?;
        let seed_bytes = hex::decode(stored.ed25519_seed_hex)
            .map_err(|e| IdentityError::Crypto(e.to_string()))?;
        let seed: [u8; 32] = seed_bytes
            .try_into()
            .map_err(|_| IdentityError::Crypto("invalid seed length".into()))?;
        Ok(Self { signing_key: SigningKey::from_bytes(&seed) })
    }

    pub fn load_or_create(path: &Path) -> Result<Self, IdentityError> {
        if path.try_exists()? {
            return Self::load_existing(path);
        }

        let ident = Self::generate();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let stored = StoredIdentity {
            ed25519_seed_hex: hex::encode(ident.signing_key.to_bytes()),
        };
        let plain = serde_json::to_vec(&stored)?;
        let protected = dpapi_protect(&plain).unwrap_or(plain);
        fs::write(path, protected)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
        }
        Ok(ident)
    }
}

/// Cifra un secreto para guardarlo en disco en esta PC y para este usuario
/// (DPAPI en Windows; Keychain / clave local 0600 + ChaCha20Poly1305 en Unix).
pub fn protect_local_secret(plain: &[u8]) -> Option<Vec<u8>> {
    if cfg!(any(windows, unix)) {
        dpapi_protect(plain).ok()
    } else {
        None
    }
}

/// Descifra lo que guardó [`protect_local_secret`].
pub fn unprotect_local_secret(cipher: &[u8]) -> Option<Vec<u8>> {
    if cfg!(any(windows, unix)) {
        dpapi_unprotect(cipher).ok()
    } else {
        None
    }
}

#[cfg(windows)]
fn dpapi_protect(plain: &[u8]) -> Result<Vec<u8>, IdentityError> {
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{
        CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    unsafe {
        let in_blob = CRYPT_INTEGER_BLOB {
            cbData: plain.len() as u32,
            pbData: plain.as_ptr() as *mut u8,
        };
        let mut out_blob = CRYPT_INTEGER_BLOB::default();
        CryptProtectData(
            &in_blob,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
        .map_err(|e| IdentityError::Crypto(format!("CryptProtectData: {e}")))?;

        let slice = std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize);
        let vec = slice.to_vec();
        let _ = LocalFree(HLOCAL(out_blob.pbData as _));
        Ok(vec)
    }
}

#[cfg(windows)]
fn dpapi_unprotect(cipher: &[u8]) -> Result<Vec<u8>, IdentityError> {
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{
        CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    unsafe {
        let in_blob = CRYPT_INTEGER_BLOB {
            cbData: cipher.len() as u32,
            pbData: cipher.as_ptr() as *mut u8,
        };
        let mut out_blob = CRYPT_INTEGER_BLOB::default();
        CryptUnprotectData(
            &in_blob,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
        .map_err(|e| IdentityError::Crypto(format!("CryptUnprotectData: {e}")))?;

        let slice = std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize);
        let vec = slice.to_vec();
        let _ = LocalFree(HLOCAL(out_blob.pbData as _));
        Ok(vec)
    }
}

#[cfg(unix)]
mod unix_crypto {
    use super::*;
    use chacha20poly1305::{
        aead::{Aead, KeyInit},
        ChaCha20Poly1305, Nonce,
    };
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use std::sync::OnceLock;

    const MAGIC: &[u8; 4] = b"ADK1";

    fn fallback_key_path() -> PathBuf {
        #[cfg(target_os = "macos")]
        {
            if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
                return PathBuf::from(home)
                    .join("Library")
                    .join("Application Support")
                    .join("AgentDesk")
                    .join(".local_master.key");
            }
            PathBuf::from("/Library/Application Support/AgentDesk/.local_master.key")
        }
        #[cfg(not(target_os = "macos"))]
        {
            std::env::var_os("XDG_CONFIG_HOME")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    std::env::var_os("HOME")
                        .map(PathBuf::from)
                        .unwrap_or_else(|| PathBuf::from("/tmp"))
                        .join(".config")
                })
                .join("agentdesk")
                .join(".local_master.key")
        }
    }

    #[cfg(target_os = "macos")]
    fn try_keychain_get() -> Option<[u8; 32]> {
        let bytes = security_framework::passwords::get_generic_password(
            "com.exalink.agentdesk",
            "local-secret-master-key",
        )
        .ok()?;
        let raw = hex::decode(String::from_utf8_lossy(&bytes).trim()).ok()?;
        raw.try_into().ok()
    }

    #[cfg(target_os = "macos")]
    fn try_keychain_set(key: &[u8; 32]) -> bool {
        let encoded = hex::encode(key);
        security_framework::passwords::set_generic_password(
            "com.exalink.agentdesk",
            "local-secret-master-key",
            encoded.as_bytes(),
        )
        .is_ok()
    }

    fn load_or_create_master_key() -> [u8; 32] {
        #[cfg(target_os = "macos")]
        if let Some(k) = try_keychain_get() {
            return k;
        }

        let path = fallback_key_path();
        if let Ok(raw) = fs::read(&path) {
            if let Ok(decoded) = hex::decode(String::from_utf8_lossy(&raw).trim()) {
                if let Ok(arr) = <[u8; 32]>::try_from(decoded) {
                    return arr;
                }
            }
        }

        let mut key = [0u8; 32];
        OsRng.fill_bytes(&mut key);

        #[cfg(target_os = "macos")]
        if try_keychain_set(&key) {
            return key;
        }

        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }
        let encoded = hex::encode(key);
        if fs::write(&path, encoded.as_bytes()).is_ok() {
            let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
        }
        key
    }

    fn master_key() -> &'static [u8; 32] {
        static KEY: OnceLock<[u8; 32]> = OnceLock::new();
        KEY.get_or_init(load_or_create_master_key)
    }

    pub fn protect(plain: &[u8]) -> Result<Vec<u8>, IdentityError> {
        let cipher = ChaCha20Poly1305::new(master_key().into());
        let mut nonce_bytes = [0u8; 12];
        OsRng.fill_bytes(&mut nonce_bytes);
        let nonce = Nonce::from_slice(&nonce_bytes);
        let ct = cipher
            .encrypt(nonce, plain)
            .map_err(|e| IdentityError::Crypto(format!("encrypt: {e}")))?;
        let mut out = Vec::with_capacity(4 + 12 + ct.len());
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&nonce_bytes);
        out.extend_from_slice(&ct);
        Ok(out)
    }

    pub fn unprotect(data: &[u8]) -> Result<Vec<u8>, IdentityError> {
        if data.len() < 4 + 12 + 16 || &data[..4] != MAGIC {
            return Err(IdentityError::Crypto("missing ADK1 header".into()));
        }
        let cipher = ChaCha20Poly1305::new(master_key().into());
        let nonce = Nonce::from_slice(&data[4..16]);
        cipher
            .decrypt(nonce, &data[16..])
            .map_err(|e| IdentityError::Crypto(format!("decrypt: {e}")))
    }
}

#[cfg(unix)]
fn dpapi_protect(plain: &[u8]) -> Result<Vec<u8>, IdentityError> {
    unix_crypto::protect(plain)
}

#[cfg(unix)]
fn dpapi_unprotect(cipher: &[u8]) -> Result<Vec<u8>, IdentityError> {
    unix_crypto::unprotect(cipher)
}

#[cfg(not(any(windows, unix)))]
fn dpapi_protect(plain: &[u8]) -> Result<Vec<u8>, IdentityError> {
    Ok(plain.to_vec())
}

#[cfg(not(any(windows, unix)))]
fn dpapi_unprotect(cipher: &[u8]) -> Result<Vec<u8>, IdentityError> {
    Ok(cipher.to_vec())
}

// ---------------------------------------------------------------------------
// Noise_XX E2EE Session Channel (with deterministic chunked framing)
// ---------------------------------------------------------------------------

pub struct NoiseHandshake {
    state: snow::HandshakeState,
    local_static_pub: Vec<u8>,
}

impl NoiseHandshake {
    pub fn new_initiator() -> Result<Self, IdentityError> {
        let builder = snow::Builder::new(NOISE_PATTERN.parse()?);
        let kp = builder.generate_keypair()?;
        let state = builder.local_private_key(&kp.private).build_initiator()?;
        Ok(Self { state, local_static_pub: kp.public })
    }

    pub fn new_responder() -> Result<Self, IdentityError> {
        let builder = snow::Builder::new(NOISE_PATTERN.parse()?);
        let kp = builder.generate_keypair()?;
        let state = builder.local_private_key(&kp.private).build_responder()?;
        Ok(Self { state, local_static_pub: kp.public })
    }

    /// Clave estática Noise (X25519) de este extremo para esta sesión.
    pub fn local_static_public(&self) -> &[u8] {
        &self.local_static_pub
    }

    /// Clave estática Noise del otro extremo (disponible después de leer su `s`).
    pub fn remote_static(&self) -> Option<Vec<u8>> {
        self.state.get_remote_static().map(|k| k.to_vec())
    }

    pub fn write_message(&mut self, payload: &[u8]) -> Result<Vec<u8>, IdentityError> {
        let mut buf = vec![0u8; 4096];
        let n = self.state.write_message(payload, &mut buf)?;
        buf.truncate(n);
        Ok(buf)
    }

    pub fn read_message(&mut self, msg: &[u8]) -> Result<Vec<u8>, IdentityError> {
        let mut buf = vec![0u8; 4096];
        let n = self.state.read_message(msg, &mut buf)?;
        buf.truncate(n);
        Ok(buf)
    }

    pub fn is_finished(&self) -> bool {
        self.state.is_handshake_finished()
    }

    pub fn into_transport(self) -> Result<NoiseChannel, IdentityError> {
        Ok(NoiseChannel {
            transport: self.state.into_transport_mode()?,
        })
    }
}

pub struct NoiseChannel {
    transport: snow::TransportState,
}

impl NoiseChannel {
    /// Encrypts an arbitrarily sized plaintext payload into one or more
    /// length-prefixed Noise transport subframes so frames > 64 KiB work seamlessly.
    /// Wire format: `[u32 chunk_count][ (u32 cipher_len || ciphertext)... ]`
    pub fn encrypt(&mut self, plaintext: &[u8]) -> Result<Vec<u8>, IdentityError> {
        if plaintext.len() > NOISE_MAX_PAYLOAD {
            return Err(IdentityError::InvalidFrame);
        }
        let chunks: Vec<&[u8]> = if plaintext.is_empty() {
            vec![&[]]
        } else {
            plaintext.chunks(NOISE_MAX_CHUNK_PLAIN).collect()
        };

        let mut out = Vec::with_capacity(plaintext.len() + chunks.len() * 24 + 4);
        out.extend_from_slice(&(chunks.len() as u32).to_le_bytes());

        let mut tmp = vec![0u8; NOISE_MAX_CHUNK_PLAIN + 128];
        for chunk in chunks {
            let n = self.transport.write_message(chunk, &mut tmp)?;
            out.extend_from_slice(&(n as u32).to_le_bytes());
            out.extend_from_slice(&tmp[..n]);
        }
        Ok(out)
    }

    pub fn decrypt(&mut self, packet: &[u8]) -> Result<Vec<u8>, IdentityError> {
        if packet.len() < 4 {
            return Err(IdentityError::InvalidFrame);
        }
        let chunk_count = u32::from_le_bytes(packet[0..4].try_into().unwrap()) as usize;
        if chunk_count == 0 || chunk_count > 512 {
            return Err(IdentityError::InvalidFrame);
        }

        let mut cursor = 4usize;
        let mut plain = Vec::new();
        let mut tmp = vec![0u8; NOISE_MAX_CHUNK_PLAIN + 128];

        for _ in 0..chunk_count {
            if cursor + 4 > packet.len() {
                return Err(IdentityError::InvalidFrame);
            }
            let clen =
                u32::from_le_bytes(packet[cursor..cursor + 4].try_into().unwrap()) as usize;
            cursor += 4;
            if clen == 0 || cursor + clen > packet.len() || clen > tmp.len() {
                return Err(IdentityError::InvalidFrame);
            }
            let n = self
                .transport
                .read_message(&packet[cursor..cursor + clen], &mut tmp)?;
            cursor += clen;
            if plain.len() + n > NOISE_MAX_PAYLOAD {
                return Err(IdentityError::InvalidFrame);
            }
            plain.extend_from_slice(&tmp[..n]);
        }
        if cursor != packet.len() {
            return Err(IdentityError::InvalidFrame);
        }
        Ok(plain)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helper_loads_registration_without_creating_or_replacing_it() {
        let path = std::env::temp_dir().join(format!("agentdesk-test-{}", generate_high_entropy_token()));
        assert!(DeviceIdentity::load_existing(&path).is_err());
        assert!(!path.exists());
        let id = DeviceIdentity::load_or_create(&path).unwrap();
        let helper = DeviceIdentity::load_existing(&path).unwrap();
        assert_eq!(id.public_key_hex(), helper.public_key_hex());
        fs::write(&path, b"invalid").unwrap();
        assert!(DeviceIdentity::load_existing(&path).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"invalid");
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn argon2_roundtrip() {
        let h = hash_password("S3cur3-AgentDesk!").unwrap();
        assert!(verify_password("S3cur3-AgentDesk!", &h).unwrap());
        assert!(!verify_password("wrong", &h).unwrap());
    }

    #[test]
    fn ed25519_sign_and_verify() {
        let id = DeviceIdentity::generate();
        let sig = id.sign(b"agentdesk-hello");
        assert!(DeviceIdentity::verify_hex(&id.public_key_hex(), b"agentdesk-hello", &sig).unwrap());
        assert!(!DeviceIdentity::verify_hex(&id.public_key_hex(), b"tampered", &sig).unwrap());
    }

    #[test]
    fn noise_xx_multi_chunk_e2ee_and_tamper_rejection() {
        let mut init = NoiseHandshake::new_initiator().unwrap();
        let mut resp = NoiseHandshake::new_responder().unwrap();

        let m1 = init.write_message(&[]).unwrap();
        resp.read_message(&m1).unwrap();
        let m2 = resp.write_message(&[]).unwrap();
        init.read_message(&m2).unwrap();
        let m3 = init.write_message(&[]).unwrap();
        resp.read_message(&m3).unwrap();

        assert!(init.is_finished() && resp.is_finished());
        let mut tx = init.into_transport().unwrap();
        let mut rx = resp.into_transport().unwrap();

        // 250 KB payload spans multiple 60 KB Noise subframes
        let big: Vec<u8> = (0..250_000).map(|i| (i % 251) as u8).collect();
        let mut cipher = tx.encrypt(&big).unwrap();
        let plain = rx.decrypt(&cipher).unwrap();
        assert_eq!(plain, big);

        // Tamper 1 byte -> must fail AEAD authentication
        let last = cipher.len() - 1;
        cipher[last] ^= 0xFF;
        assert!(rx.decrypt(&cipher).is_err());
    }

    fn run_handshake(
        init_id: Option<&DeviceIdentity>,
        resp_id: Option<&DeviceIdentity>,
    ) -> (Result<Option<String>, IdentityError>, Result<Option<String>, IdentityError>) {
        let mut init = NoiseHandshake::new_initiator().unwrap();
        let mut resp = NoiseHandshake::new_responder().unwrap();
        let m1 = init.write_message(&[]).unwrap();
        resp.read_message(&m1).unwrap();
        let p2 = resp_id.map(|i| i.noise_peer_proof(resp.local_static_public())).unwrap_or_default();
        let m2 = resp.write_message(&p2).unwrap();
        let got2 = init.read_message(&m2).unwrap();
        let seen_by_init = verify_noise_peer_proof(&got2, &init.remote_static().unwrap());
        let p3 = init_id.map(|i| i.noise_peer_proof(init.local_static_public())).unwrap_or_default();
        let m3 = init.write_message(&p3).unwrap();
        let got3 = resp.read_message(&m3).unwrap();
        let seen_by_resp = verify_noise_peer_proof(&got3, &resp.remote_static().unwrap());
        (seen_by_init, seen_by_resp)
    }

    #[test]
    fn noise_peer_identity_is_proven_both_ways() {
        let host = DeviceIdentity::generate();
        let viewer = DeviceIdentity::generate();
        let (a, b) = run_handshake(Some(&viewer), Some(&host));
        assert_eq!(a.unwrap(), Some(host.public_key_hex()));
        assert_eq!(b.unwrap(), Some(viewer.public_key_hex()));
    }

    #[test]
    fn noise_peer_without_identity_is_reported_as_none() {
        let (a, b) = run_handshake(None, None);
        assert_eq!(a.unwrap(), None);
        assert_eq!(b.unwrap(), None);
    }

    #[test]
    fn noise_proof_for_another_static_key_is_rejected() {
        // Un intermediario que reenvía la prueba de otra sesión (firmada sobre otra clave
        // estática Noise) no puede hacerse pasar por el equipo.
        let host = DeviceIdentity::generate();
        let other = NoiseHandshake::new_responder().unwrap();
        let stolen = host.noise_peer_proof(other.local_static_public());
        let mine = NoiseHandshake::new_responder().unwrap();
        assert!(verify_noise_peer_proof(&stolen, mine.local_static_public()).is_err());
        assert!(verify_noise_peer_proof(&stolen, other.local_static_public()).is_ok());
        // Basura en el payload tampoco pasa.
        assert!(verify_noise_peer_proof(b"hola", mine.local_static_public()).is_err());
    }

    #[test]
    fn fingerprint_is_short_and_stable() {
        let fp = identity_fingerprint("AB".repeat(32).as_str());
        assert_eq!(fp, identity_fingerprint(&"ab".repeat(32)));
        assert_eq!(fp.len(), 19);
    }

    #[test]
    fn local_secret_encrypt_decrypt_roundtrip() {
        let plain = b"super-secret-device-password";
        let cipher = protect_local_secret(plain).expect("protect_local_secret must work");
        assert_ne!(cipher.as_slice(), plain);
        let recovered = unprotect_local_secret(&cipher).expect("unprotect_local_secret must work");
        assert_eq!(recovered.as_slice(), plain);
    }
}
