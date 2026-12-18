// Copyright 2026 PRAGMA
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

//! Reading and writing cardano-cli JSON text envelopes.
//!
//! A text envelope is a JSON object with a `type`, a `description` and a `cborHex`
//! field holding the hex-encoded CBOR serialisation of the wrapped entity.

use std::{fs, io, path::Path};

use amaru_kernel::cbor;
use amaru_observability::trace;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use zeroize::Zeroizing;

/// An entity that cardano-cli writes as a text envelope.
pub trait HasEnvelope {
    /// Accepted values of the envelope's `type` field.
    const ACCEPTED_TYPES: &'static [&'static str];
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Envelope {
    r#type: String,
    description: String,
    cbor_hex: Zeroizing<String>,
}

/// Wrap an already encoded CBOR payload in a cardano-cli text envelope.
pub fn encode_envelope(kind: &str, description: &str, payload: &[u8]) -> io::Result<Zeroizing<Vec<u8>>> {
    let envelope = Envelope {
        r#type: kind.to_owned(),
        description: description.to_owned(),
        cbor_hex: Zeroizing::new(hex::encode(payload)),
    };
    // Reserve room for the entire hex string so a reallocation cannot leave a copy of the key behind.
    let mut json = Zeroizing::new(Vec::with_capacity(envelope.cbor_hex.len() + kind.len() + description.len() + 128));
    serde_json::to_writer_pretty(&mut *json, &envelope)?;
    json.push(b'\n');
    Ok(json)
}

/// Metadata for a key stored as a single CBOR byte string.
pub struct KeyEnvelope {
    pub(crate) name: &'static str,
    description: &'static str,
}

impl KeyEnvelope {
    pub fn encode(&self, bytes: &[u8]) -> io::Result<Zeroizing<Vec<u8>>> {
        let mut payload = Zeroizing::new(Vec::with_capacity(bytes.len() + 9));
        cbor::Encoder::new(&mut *payload).bytes(bytes).map_err(io::Error::other)?;
        encode_envelope(self.name, self.description, &payload)
    }
}

pub const COLD_SIGNING_KEY: KeyEnvelope =
    KeyEnvelope { name: "StakePoolSigningKey_ed25519", description: "Stake Pool Operator Signing Key" };
pub const COLD_VERIFICATION_KEY: KeyEnvelope =
    KeyEnvelope { name: "StakePoolVerificationKey_ed25519", description: "Stake Pool Operator Verification Key" };
pub const PAYMENT_SIGNING_KEY: KeyEnvelope =
    KeyEnvelope { name: "PaymentSigningKeyShelley_ed25519", description: "Payment Signing Key" };
pub const PAYMENT_VERIFICATION_KEY: KeyEnvelope =
    KeyEnvelope { name: "PaymentVerificationKeyShelley_ed25519", description: "Payment Verification Key" };
pub const STAKE_SIGNING_KEY: KeyEnvelope =
    KeyEnvelope { name: "StakeSigningKeyShelley_ed25519", description: "Stake Signing Key" };
pub const STAKE_VERIFICATION_KEY: KeyEnvelope =
    KeyEnvelope { name: "StakeVerificationKeyShelley_ed25519", description: "Stake Verification Key" };
pub(crate) const KES_SIGNING_KEY: KeyEnvelope =
    KeyEnvelope { name: "KesSigningKey_ed25519_kes_2^6", description: "KES Signing Key" };
pub const KES_VERIFICATION_KEY: KeyEnvelope =
    KeyEnvelope { name: "KesVerificationKey_ed25519_kes_2^6", description: "KES Verification Key" };
pub(crate) const VRF_SIGNING_KEY: KeyEnvelope =
    KeyEnvelope { name: "VrfSigningKey_PraosVRF", description: "VRF Signing Key" };
pub const VRF_VERIFICATION_KEY: KeyEnvelope =
    KeyEnvelope { name: "VrfVerificationKey_PraosVRF", description: "VRF Verification Key" };
pub const OPERATIONAL_CERTIFICATE: &str = "NodeOperationalCertificate";
pub const ISSUE_COUNTER: &str = "NodeOperationalCertificateIssueCounter";

/// Read a cardano-cli text envelope file and decode the entity it wraps.
///
/// The `type` field must be one of [`HasEnvelope::ACCEPTED_TYPES`], and the CBOR payload
/// must decode as `T` with no bytes left over. Intermediate buffers are zeroed on drop,
/// so the helper also suits signing keys.
pub fn read_envelope<C, T: for<'d> cbor::Decode<'d, C> + HasEnvelope>(
    file: impl AsRef<Path>,
    ctx: &mut C,
) -> Result<T, ReadEnvelopeError> {
    let path = file.as_ref();
    let bytes = Zeroizing::new(fs::read(path)?);
    // Serde also accepts positional arrays for structs. A text envelope must be an object.
    if !bytes.trim_ascii_start().starts_with(b"{") {
        return Err(ReadEnvelopeError::ExpectedObject);
    }
    let envelope: Envelope = serde_json::from_slice(&bytes)?;
    if !T::ACCEPTED_TYPES.contains(&envelope.r#type.as_str()) {
        return Err(ReadEnvelopeError::UnexpectedType { accepted: T::ACCEPTED_TYPES, found: envelope.r#type });
    }
    if !envelope.cbor_hex.len().is_multiple_of(2) {
        return Err(hex::FromHexError::OddLength.into());
    }
    let mut payload = Zeroizing::new(vec![0u8; envelope.cbor_hex.len() / 2]);
    hex::decode_to_slice(envelope.cbor_hex.as_bytes(), &mut payload)?;
    let mut decoder = cbor::Decoder::new(&payload);
    let value = decoder.decode_with(ctx)?;
    if decoder.position() != payload.len() {
        return Err(ReadEnvelopeError::TrailingBytes(payload.len() - decoder.position()));
    }
    trace!(io::envelope::LEGACY, envelope_type = envelope.r#type, path = path.to_string_lossy());
    Ok(value)
}

/// The text envelope file could not be read or its payload was refused.
#[derive(Debug, Error)]
pub enum ReadEnvelopeError {
    #[error("unexpected envelope type: expected one of {accepted:?}, found {found:?}")]
    UnexpectedType { accepted: &'static [&'static str], found: String },
    #[error("envelope payload has {0} trailing bytes")]
    TrailingBytes(usize),
    #[error("failed to read file: {0}")]
    Io(#[from] std::io::Error),
    #[error("expected a cardano-cli JSON text envelope object")]
    ExpectedObject,
    #[error("malformed cardano-cli JSON text envelope: {0}")]
    Json(#[from] serde_json::Error),
    #[error("envelope hex is malformed: {0}")]
    Hex(#[from] hex::FromHexError),
    #[error("envelope CBOR is malformed: {0}")]
    Cbor(#[from] cbor::decode::Error),
}
