// Copyright 2024 PRAGMA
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

use amaru_iter_borrow::IterBorrow;
use amaru_kernel::{
    CertificatePointer, Lovelace, PoolId, PoolParams, cbor,
    cbor::{DecoderExt, EncoderExt},
};

use crate::epoch_transition::pools_updates::{PoolCertificate, PoolCertificates};

/// Iterator used to browse rows from the Pools column. Meant to be referenced using qualified imports.
pub type Iter<'a, 'b> = IterBorrow<'a, 'b, Key, Option<Row>>;

pub type Value = (PoolParams, CertificatePointer, Lovelace);

pub type Key = PoolId;

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub registered_at: CertificatePointer,
    pub deposit: Lovelace,
    pub current_params: PoolParams,
    pub pending_certificates: PoolCertificates,
}

impl Row {
    pub fn new(registered_at: CertificatePointer, deposit: Lovelace, current_params: PoolParams) -> Self {
        Self { registered_at, deposit, current_params, pending_certificates: Default::default() }
    }

    /// Returns the pool id
    pub fn id(&self) -> PoolId {
        self.current_params.id
    }

    #[expect(clippy::panic)]
    pub fn extend(mut bytes: Vec<u8>, certificate: PoolCertificate) -> Vec<u8> {
        let tail = bytes.split_off(bytes.len() - 1);
        assert_eq!(tail, vec![0xFF], "invalid pool tail");
        cbor::Encoder::new(&mut bytes)
            .encode_stored(certificate, &cbor::Storage)
            .unwrap_or_else(|e| panic!("unable to encode pool params to CBOR: {e:?}"));
        [bytes, tail].concat()
    }
}

impl cbor::encode::Encode<cbor::Storage> for Row {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        storage: &mut cbor::Storage,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.array(4)?;
        e.encode_stored(self.registered_at, storage)?;
        e.encode_stored(self.deposit, storage)?;
        e.encode_stored(&self.current_params, storage)?;
        e.encode_stored(&self.pending_certificates, storage)?;
        Ok(())
    }
}

impl<'a> cbor::decode::Decode<'a, cbor::Storage> for Row {
    fn decode(d: &mut cbor::Decoder<'a>, storage: &mut cbor::Storage) -> Result<Self, cbor::decode::Error> {
        d.array()?;
        let registered_at = d.decode_stored(storage)?;
        let deposit = d.decode_stored(storage)?;
        let current_params = d.decode_stored(storage)?;
        let pending_certificates = d.decode_stored(storage)?;
        Ok(Row { registered_at, deposit, current_params, pending_certificates })
    }
}

#[cfg(any(test, feature = "test-utils"))]
pub mod tests {
    #[cfg(test)]
    use amaru_kernel::BytesExt;
    use proptest::prelude::*;

    use super::*;
    #[cfg(test)]
    use crate::epoch_transition::pools_updates::any_pool_certificate;
    use crate::epoch_transition::pools_updates::any_pool_certificates;

    // Generate arbitrary `Row`, good for serialization for not for logic.
    pub fn any_row() -> impl Strategy<Value = Row> {
        (any::<PoolParams>(), any_pool_certificates(), any::<CertificatePointer>(), any::<Lovelace>()).prop_map(
            |(current_params, pending_certificates, registered_at, deposit)| Row {
                current_params,
                pending_certificates,
                registered_at,
                deposit,
            },
        )
    }

    proptest! {
        #[test]
        fn prop_decode_after_extend(row in any_row(), certificate in any_pool_certificate(amaru_kernel::Epoch::from(100))) {
            use amaru_kernel::ToStoredCbor;

            let bytes_extended = Row::extend(row.encode_stored_default(), certificate.clone());
            let row_extended: Row = bytes_extended.decode_stored_default_no_leftovers().unwrap();

            let mut pending_certificates = row.pending_certificates.clone();
            pending_certificates.append(certificate);
            let expected = Row {
                pending_certificates,
                ..row
            };

            prop_assert_eq!(row_extended, expected);
        }
    }
}
