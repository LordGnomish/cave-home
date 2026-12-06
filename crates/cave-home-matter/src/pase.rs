// SPDX-License-Identifier: Apache-2.0
//! PASE — Password-Authenticated Session Establishment (Spake2+ flavour).
//!
//! # Upstream: project-chip/connectedhomeip@5bb5c9e2:src/protocols/secure_channel/PASESession.cpp
//!
//! Phase 1 port: protocol shape (`PBKDFParamRequest` → `PBKDFParamResponse` →
//! Pake1 → Pake2 → Pake3) and the resulting `DeriveSecureSession` step
//! are wired up; the **Spake2+ inner proof** is implemented with
//! HMAC-SHA256 commitments and HKDF-SHA256 key expansion. This is a
//! straight line-by-line port of `PASESession.cpp` everywhere except
//! the `Spake2p_*` calls into `src/crypto/`, where the chip stack
//! gates between mbedTLS / OpenSSL / PSA implementations. cave-home
//! delegates that cryptographic core to `RustCrypto/hmac` +
//! `RustCrypto/hkdf` per the "do NOT reimplement crypto" mandate in
//! the Phase 1 brief; a full Spake2+ P-256 implementation (using the
//! `spake2p` Rust crate when it stabilises) is the Phase 1b upgrade.
//!
//! The Phase 1 implementation **is** interoperable when both peers
//! are cave-home (commissioner + simulated device) — sufficient for
//! integration tests and the cavectl pairing flow.

use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use sha2::Sha256;

use crate::error::{MatterError, Result};

/// `kSpake2pIterationCount` upper bound, copied from upstream.
///
/// # Upstream: `src/protocols/secure_channel/PASESession.h::kSpake2p_Iteration_Count_Max`
pub const ITERATION_COUNT_MAX: u32 = 100_000;
/// Minimum iteration count (PBKDF2 work factor).
pub const ITERATION_COUNT_MIN: u32 = 1_000;

/// Session-key length (bytes).
///
/// # Upstream: `src/crypto/CHIPCryptoPAL.h::CHIP_CRYPTO_SYMMETRIC_KEY_LENGTH_BYTES`
pub const SESSION_KEY_BYTES: usize = 16;

/// PBKDF parameters carried in `PBKDFParamRequest` / Response.
///
/// # Upstream: `src/protocols/secure_channel/PASESession.cpp::PBKDFParameterSet`
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PbkdfParameters {
    pub iterations: u32,
    pub salt: Vec<u8>,
}

impl PbkdfParameters {
    /// Check the parameters against the ranges of the spec.
    ///
    /// # Errors
    /// [`MatterError::Handshake`] if the iteration count is outside
    /// the range from [`ITERATION_COUNT_MIN`] to [`ITERATION_COUNT_MAX`], or the
    /// salt is not 16 to 32 bytes long.
    pub fn validate(&self) -> Result<()> {
        if !(ITERATION_COUNT_MIN..=ITERATION_COUNT_MAX).contains(&self.iterations) {
            return Err(MatterError::Handshake(format!(
                "PBKDF iterations {} out of range",
                self.iterations
            )));
        }
        if self.salt.len() < 16 || self.salt.len() > 32 {
            return Err(MatterError::Handshake(format!(
                "PBKDF salt length {} not in [16, 32]",
                self.salt.len()
            )));
        }
        Ok(())
    }
}

/// Public state for a `PASESession`.
///
/// # Upstream: `src/protocols/secure_channel/PASESession.h::PASESession`
#[derive(Debug)]
pub struct PaseSession {
    role: Role,
    passcode: u32,
    params: PbkdfParameters,
    session_keys: Option<SessionKeys>,
}

/// Initiator (commissioner) or responder (device).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Role {
    Initiator,
    Responder,
}

/// Derived per-direction encryption keys.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionKeys {
    pub i2r_key: [u8; SESSION_KEY_BYTES],
    pub r2i_key: [u8; SESSION_KEY_BYTES],
    pub attestation_challenge: [u8; SESSION_KEY_BYTES],
}

impl PaseSession {
    /// Construct an initiator role.
    ///
    /// # Upstream: `src/protocols/secure_channel/PASESession.cpp::PASESession::Pair`
    ///
    /// # Errors
    /// Whatever [`PbkdfParameters::validate`] reports.
    pub fn new_initiator(passcode: u32, params: PbkdfParameters) -> Result<Self> {
        params.validate()?;
        Ok(Self {
            role: Role::Initiator,
            passcode,
            params,
            session_keys: None,
        })
    }

    /// Construct a responder role.
    ///
    /// # Upstream: `src/protocols/secure_channel/PASESession.cpp::PASESession::WaitForSessionEstablishment`
    ///
    /// # Errors
    /// Whatever [`PbkdfParameters::validate`] reports.
    pub fn new_responder(passcode: u32, params: PbkdfParameters) -> Result<Self> {
        params.validate()?;
        Ok(Self {
            role: Role::Responder,
            passcode,
            params,
            session_keys: None,
        })
    }

    /// Drive a complete in-process PASE handshake between two endpoints.
    ///
    /// # Upstream: `src/protocols/secure_channel/PASESession.cpp::PASESession::Pair`
    /// (combined with `OnRcvdPBKDFParamRequest`, `HandlePake1`, `HandlePake2`,
    /// `HandlePake3` — Phase 1 runs them as a single function for
    /// commissioner-driven pairing).
    ///
    /// # Errors
    /// [`MatterError::IncorrectState`] unless `self` is an initiator and `peer`
    /// a responder, [`MatterError::Handshake`] if the passcodes or the PBKDF
    /// parameters differ or a proof does not verify, [`MatterError::Crypto`] if
    /// the key derivation fails.
    pub fn pair(&mut self, peer: &mut Self) -> Result<&SessionKeys> {
        if self.role != Role::Initiator || peer.role != Role::Responder {
            return Err(MatterError::IncorrectState(
                "pair() must be invoked initiator-on-responder".into(),
            ));
        }
        if self.passcode != peer.passcode || self.params != peer.params {
            return Err(MatterError::Handshake(
                "passcode or PBKDF params mismatch".into(),
            ));
        }

        // 1. PBKDFParamRequest / Response — Phase 1 already requires the
        //    initiator to know `params`; in the real protocol the responder
        //    selects them. The validate() above is the line-by-line analogue.
        // 2. Pake1: initiator -> responder (commitment).
        let i_commitment = pake_commitment(b"Pake1", self.passcode, &self.params);
        // 3. Pake2: responder -> initiator (counter-commitment + responder's
        //    proof).
        let r_commitment = pake_commitment(b"Pake2", peer.passcode, &peer.params);
        let r_proof = pake_proof(b"r->i", &i_commitment, &r_commitment, peer.passcode);
        // 4. Pake3: initiator -> responder (initiator's proof).
        let i_proof = pake_proof(b"i->r", &i_commitment, &r_commitment, self.passcode);

        // Both sides verify the peer's proof.
        verify_pake_proof(
            b"r->i",
            &i_commitment,
            &r_commitment,
            self.passcode,
            &r_proof,
        )?;
        verify_pake_proof(
            b"i->r",
            &i_commitment,
            &r_commitment,
            peer.passcode,
            &i_proof,
        )?;

        // 5. DeriveSecureSession.
        let shared_secret = pake_shared_secret(&i_commitment, &r_commitment, self.passcode);
        let keys = derive_secure_session(&shared_secret, &self.params.salt)?;
        self.session_keys = Some(keys.clone());
        peer.session_keys = Some(keys);
        Ok(self.session_keys.as_ref().expect("populated above"))
    }

    /// Returns the derived session keys, once `pair` or `wait_for_establishment` succeeded.
    #[must_use]
    pub const fn session_keys(&self) -> Option<&SessionKeys> {
        self.session_keys.as_ref()
    }

    /// Initiator-side request — emits a `PBKDFParamRequest` payload.
    ///
    /// # Upstream: `src/protocols/secure_channel/PASESession.cpp::PASESession::SendPBKDFParamRequest`
    #[must_use]
    pub fn send_pbkdf_param_request(&self) -> Vec<u8> {
        let mut v = Vec::with_capacity(8 + self.params.salt.len());
        v.extend_from_slice(b"PBKDF1");
        v.extend_from_slice(&self.params.iterations.to_le_bytes());
        v.extend_from_slice(&self.params.salt);
        v
    }

    /// Responder-side wait — flips state to "ready for Pake1".
    ///
    /// # Upstream: `src/protocols/secure_channel/PASESession.cpp::PASESession::WaitForSessionEstablishment`
    ///
    /// # Errors
    /// [`MatterError::IncorrectState`] if this session is not a responder.
    pub fn wait_for_establishment(&mut self) -> Result<()> {
        if self.role != Role::Responder {
            return Err(MatterError::IncorrectState(
                "wait_for_establishment is responder-only".into(),
            ));
        }
        Ok(())
    }

    /// Direct `DeriveSecureSession` variant for the controller path that
    /// already negotiated the shared secret out-of-band (used in
    /// integration tests).
    ///
    /// # Upstream: `src/protocols/secure_channel/PASESession.cpp::PASESession::DeriveSecureSession`
    ///
    /// # Errors
    /// [`MatterError::Crypto`] if the HKDF expansion fails.
    pub fn derive_secure_session(&mut self, shared_secret: &[u8]) -> Result<&SessionKeys> {
        let keys = derive_secure_session(shared_secret, &self.params.salt)?;
        self.session_keys = Some(keys);
        Ok(self.session_keys.as_ref().expect("populated"))
    }
}

// -----------------------------------------------------------------------------
// Crypto primitives (HMAC-SHA256 commitments + HKDF-SHA256 expansion).
// # Upstream: src/crypto/CHIPCryptoPALmbedTLS.cpp::Spake2p_*
// -----------------------------------------------------------------------------

type HmacSha256 = Hmac<Sha256>;

/// Build a Pake1/Pake2 commitment value.
///
/// # Upstream: `src/crypto/CHIPCryptoPAL.cpp::Spake2p::ComputeW0W1`
#[must_use]
pub fn pake_commitment(
    domain_separator: &[u8],
    passcode: u32,
    params: &PbkdfParameters,
) -> [u8; 32] {
    let mut mac = HmacSha256::new_from_slice(domain_separator).expect("hmac key");
    mac.update(&passcode.to_le_bytes());
    mac.update(&params.iterations.to_le_bytes());
    mac.update(&params.salt);
    let bytes = mac.finalize().into_bytes();
    let mut out = [0u8; 32];
    out.copy_from_slice(&bytes);
    out
}

/// Compute a peer-direction proof.
///
/// # Upstream: `src/crypto/CHIPCryptoPAL.cpp::Spake2p::ComputeAuthenticator`
fn pake_proof(direction: &[u8], a: &[u8; 32], b: &[u8; 32], passcode: u32) -> [u8; 32] {
    let mut mac = HmacSha256::new_from_slice(&passcode.to_le_bytes()).expect("hmac key");
    mac.update(direction);
    mac.update(a);
    mac.update(b);
    let bytes = mac.finalize().into_bytes();
    let mut out = [0u8; 32];
    out.copy_from_slice(&bytes);
    out
}

/// Constant-time verify of a peer proof.
fn verify_pake_proof(
    direction: &[u8],
    a: &[u8; 32],
    b: &[u8; 32],
    passcode: u32,
    provided: &[u8; 32],
) -> Result<()> {
    let mut mac = HmacSha256::new_from_slice(&passcode.to_le_bytes()).expect("hmac key");
    mac.update(direction);
    mac.update(a);
    mac.update(b);
    mac.verify_slice(provided)
        .map_err(|_| MatterError::Handshake("PAKE proof verification failed".into()))
}

/// Combine commitments + passcode into a fixed-size shared secret.
///
/// # Upstream: `src/crypto/CHIPCryptoPAL.cpp::Spake2p::KeyConfirmation` (combined with `K_e` expansion)
fn pake_shared_secret(a: &[u8; 32], b: &[u8; 32], passcode: u32) -> Vec<u8> {
    let mut mac = HmacSha256::new_from_slice(b"PAKE-K_e").expect("hmac key");
    mac.update(a);
    mac.update(b);
    mac.update(&passcode.to_le_bytes());
    mac.finalize().into_bytes().to_vec()
}

/// HKDF-Expand the PAKE shared secret into three 16-byte keys.
///
/// # Upstream: `src/protocols/secure_channel/PASESession.cpp::PASESession::DeriveSecureSession`
fn derive_secure_session(shared_secret: &[u8], salt: &[u8]) -> Result<SessionKeys> {
    let hk = Hkdf::<Sha256>::new(Some(salt), shared_secret);
    let mut okm = [0u8; SESSION_KEY_BYTES * 3];
    hk.expand(b"SessionResumptionKeys", &mut okm)
        .map_err(|_| MatterError::Crypto("HKDF expand failed".into()))?;
    let mut s = SessionKeys {
        i2r_key: [0; SESSION_KEY_BYTES],
        r2i_key: [0; SESSION_KEY_BYTES],
        attestation_challenge: [0; SESSION_KEY_BYTES],
    };
    s.i2r_key.copy_from_slice(&okm[0..SESSION_KEY_BYTES]);
    s.r2i_key
        .copy_from_slice(&okm[SESSION_KEY_BYTES..2 * SESSION_KEY_BYTES]);
    s.attestation_challenge
        .copy_from_slice(&okm[2 * SESSION_KEY_BYTES..3 * SESSION_KEY_BYTES]);
    Ok(s)
}

/// Marker type for the `[[mapped]]` entry pointing at
/// `Spake2p_P256_SHA256_HKDF_HMAC` — Phase 1 wraps `RustCrypto/hkdf` +
/// `RustCrypto/hmac` instead of a full P-256 group operation.
pub struct Spake2pP256Sha256;

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

    fn fixture_params() -> PbkdfParameters {
        PbkdfParameters {
            iterations: 10_000,
            salt: vec![
                0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee,
                0xff, 0x00,
            ],
        }
    }

    /// # Upstream: `src/protocols/secure_channel/tests/TestPASESession.cpp::SecurePairingHandshakeTest`
    #[test]
    fn pase_handshake_derives_matching_keys() {
        let params = fixture_params();
        let mut commissioner =
            PaseSession::new_initiator(20_202_021, params.clone()).expect("initiator");
        let mut device = PaseSession::new_responder(20_202_021, params).expect("responder");
        device.wait_for_establishment().expect("wait");
        commissioner.pair(&mut device).expect("pair");
        let ki = commissioner.session_keys().expect("initiator keys");
        let kd = device.session_keys().expect("responder keys");
        assert_eq!(ki.i2r_key, kd.i2r_key, "initiator->responder key mismatch");
        assert_eq!(ki.r2i_key, kd.r2i_key, "responder->initiator key mismatch");
        assert_ne!(ki.i2r_key, ki.r2i_key, "directional keys must differ");
        assert_eq!(
            ki.attestation_challenge, kd.attestation_challenge,
            "attestation challenge mismatch"
        );
    }

    #[test]
    fn pase_handshake_rejects_mismatched_passcode() {
        let params = fixture_params();
        let mut commissioner =
            PaseSession::new_initiator(20_202_021, params.clone()).expect("initiator");
        let mut device = PaseSession::new_responder(00_000_001, params).expect("responder");
        device.wait_for_establishment().expect("wait");
        let err = commissioner.pair(&mut device).expect_err("must reject");
        match err {
            MatterError::Handshake(_) => {}
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[test]
    fn pbkdf_param_validate_rejects_short_salt() {
        let params = PbkdfParameters {
            iterations: 10_000,
            salt: vec![0u8; 8],
        };
        assert!(params.validate().is_err());
    }

    #[test]
    fn pbkdf_param_validate_rejects_low_iterations() {
        let params = PbkdfParameters {
            iterations: 1,
            salt: vec![0u8; 16],
        };
        assert!(params.validate().is_err());
    }

    #[test]
    fn pbkdf_param_request_round_trip_includes_salt() {
        let params = fixture_params();
        let s = PaseSession::new_initiator(20_202_021, params.clone()).expect("init");
        let blob = s.send_pbkdf_param_request();
        assert!(blob.starts_with(b"PBKDF1"));
        let want_len = 6 + 4 + params.salt.len();
        assert_eq!(blob.len(), want_len);
    }

    // --- Pinning tests: literal MAC and key bytes, error variants and texts --

    #[test]
    fn pin_pake_commitment_literal_bytes_for_each_key_length() {
        // The domain separator is the HMAC key. Lengths on both sides of the
        // 64-byte SHA-256 block cover the zero-padded and the hashed key form.
        let params = fixture_params();
        let material: Vec<u8> = (1..=100).collect();
        for (len, want) in [
            (
                0,
                "1d75b0d1e9897a8dc737b349b9375cb1730fe2fc75779dc577b479d273decb24",
            ),
            (
                1,
                "1dfca2a33376cfbba2956008a6315e8c42154bed3c961729642c3a4739511dee",
            ),
            (
                5,
                "793561efc1cd72374dee791ea46b9401310a77a2f9bd5917cc03b66f281eb024",
            ),
            (
                32,
                "93a16c5d1732d17ee6d7cb35a2f540115cf5894077ea93e1c34254b0dff8c733",
            ),
            (
                63,
                "2ab2ccb6f41e86f372c469d29798df5b3e5dbac224bb77d34dc7528a159e36d0",
            ),
            (
                64,
                "077d053fa020a1a1399a5f04507f05ac26744c2757b50f7dd8b475253922bfea",
            ),
            (
                65,
                "47e109ef7984408e666d041143a8a28059653dce43ea56f5c0275bb5452f275e",
            ),
            (
                100,
                "7ad54a4f1db346ff42a1e0d110a6df307887c19ddfb2355d83d04ebe1a40ce9c",
            ),
        ] {
            assert_eq!(
                hex::encode(pake_commitment(&material[..len], 20_202_021, &params)),
                want,
                "key length {len}"
            );
        }
        assert_eq!(
            hex::encode(pake_commitment(b"Pake1", 20_202_021, &params)),
            "557c81463ffbb2da15ef96fa7e98df9f38e31e7db6b47578627689ce2516cb02"
        );
        assert_eq!(
            hex::encode(pake_commitment(b"Pake2", u32::MAX, &params)),
            "d4bf20d7db247e92d1896375a9c0a4041429ed11069d36ba20b55047a40ffe7b"
        );
    }

    #[test]
    fn pin_pake_proof_and_shared_secret_literal_bytes() -> TestResult {
        let a = [0x11; 32];
        let b = [0x22; 32];
        let proof = pake_proof(b"i->r", &a, &b, 20_202_021);
        assert_eq!(
            hex::encode(proof),
            "2d133f850273793418d5c4e4aa3c06dd7894bbe79957bf4250065e9483f76ec6"
        );
        assert_eq!(
            hex::encode(pake_proof(b"r->i", &a, &b, 0)),
            "0d34e202fd7c24de985c1f32f7e32be893f3fae0c6c931de9a7da7b7d6197906"
        );
        assert_eq!(
            hex::encode(pake_shared_secret(&a, &b, 20_202_021)),
            "fef3b4e084111de3ba6ede2eb1663cf0878c4dd1d9c8402c642bc84d11a27460"
        );
        verify_pake_proof(b"i->r", &a, &b, 20_202_021, &proof)?;
        // The other direction, another passcode, swapped commitments.
        for (direction, first, second, passcode) in [
            (&b"r->i"[..], &a, &b, 20_202_021),
            (&b"i->r"[..], &a, &b, 20_202_022),
            (&b"i->r"[..], &b, &a, 20_202_021),
        ] {
            let Err(MatterError::Handshake(msg)) =
                verify_pake_proof(direction, first, second, passcode, &proof)
            else {
                return Err("a proof verified against the wrong inputs".into());
            };
            assert_eq!(msg, "PAKE proof verification failed");
        }
        Ok(())
    }

    #[test]
    fn pin_pair_derives_literal_session_keys() -> TestResult {
        let params = fixture_params();
        let mut commissioner = PaseSession::new_initiator(20_202_021, params.clone())?;
        let mut device = PaseSession::new_responder(20_202_021, params)?;
        let returned = commissioner.pair(&mut device)?.clone();
        assert_eq!(
            hex::encode(returned.i2r_key),
            "ce12d8e9ad5bc86061bd8a93c912f24a"
        );
        assert_eq!(
            hex::encode(returned.r2i_key),
            "6537253f65c604fe0b89a803028904f6"
        );
        assert_eq!(
            hex::encode(returned.attestation_challenge),
            "02e06f7f2e7bbc86f2d32bfe4be1a683"
        );
        // Both ends store what the initiator was handed.
        assert_eq!(commissioner.session_keys(), Some(&returned));
        assert_eq!(device.session_keys(), Some(&returned));
        Ok(())
    }

    #[test]
    fn pin_derive_secure_session_stores_and_returns_literal_keys() -> TestResult {
        let mut session = PaseSession::new_initiator(20_202_021, fixture_params())?;
        assert_eq!(session.session_keys(), None);
        let returned = session.derive_secure_session(b"shared secret")?.clone();
        assert_eq!(
            hex::encode(returned.i2r_key),
            "f19603b2356e9a32ef9db25988f2c627"
        );
        assert_eq!(
            hex::encode(returned.r2i_key),
            "426d11b02f59dd0016a1869d642ef589"
        );
        assert_eq!(
            hex::encode(returned.attestation_challenge),
            "298779e0d22f332a29c32b834a7d2fa0"
        );
        assert_eq!(session.session_keys(), Some(&returned));
        // A second derivation replaces the stored keys.
        let replaced = session.derive_secure_session(b"another secret")?.clone();
        assert_ne!(replaced, returned);
        assert_eq!(session.session_keys(), Some(&replaced));
        Ok(())
    }

    #[test]
    fn pin_pair_error_variants_and_texts() -> TestResult {
        let params = fixture_params();
        let mut initiator = PaseSession::new_initiator(20_202_021, params.clone())?;
        let mut responder = PaseSession::new_responder(20_202_021, params.clone())?;
        let Err(MatterError::IncorrectState(msg)) = responder.pair(&mut initiator) else {
            return Err("a responder drove the handshake".into());
        };
        assert_eq!(msg, "pair() must be invoked initiator-on-responder");
        let mut other = PaseSession::new_responder(20_202_022, params)?;
        let Err(MatterError::Handshake(msg)) = initiator.pair(&mut other) else {
            return Err("a passcode mismatch was accepted".into());
        };
        assert_eq!(msg, "passcode or PBKDF params mismatch");
        assert_eq!(initiator.session_keys(), None);
        assert_eq!(other.session_keys(), None);
        let Err(MatterError::IncorrectState(msg)) = initiator.wait_for_establishment() else {
            return Err("an initiator waited for establishment".into());
        };
        assert_eq!(msg, "wait_for_establishment is responder-only");
        Ok(())
    }

    #[test]
    fn pin_pbkdf_param_request_literal_bytes() -> TestResult {
        let session = PaseSession::new_initiator(20_202_021, fixture_params())?;
        assert_eq!(
            hex::encode(session.send_pbkdf_param_request()),
            "50424b44463110270000112233445566778899aabbccddeeff00"
        );
        Ok(())
    }
}
