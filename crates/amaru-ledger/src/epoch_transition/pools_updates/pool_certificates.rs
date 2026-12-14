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

use amaru_kernel::{
    Epoch, PoolParams, cbor,
    cbor::{DecoderExt, EncoderExt},
};

/// List of registration / retirement updates collected at the end of an epoch.
/// It can be summarized as the effect to perform at the current epoch + the remaining updates to
/// apply in future epochs (these can only be future retirements). See [`PendingPoolCertificates`]
/// for the result of this summarization.
#[derive(Debug, Default, PartialEq, Clone)]
pub struct PoolCertificates(Vec<PoolCertificate>);

impl cbor::encode::Encode<cbor::Storage> for PoolCertificates {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        storage: &mut cbor::Storage,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        // NOTE: We explicitly enforce the use of *indefinite* arrays here because it allows us
        // to extend the serialized data easily without having to deserialise it (`Row::extend`
        // appends a certificate by splicing it in front of the trailing break byte).
        e.begin_array()?;
        for certificate in self.0.iter() {
            e.encode_stored(certificate, storage)?;
        }
        e.end()?;
        Ok(())
    }
}

impl<'b> cbor::decode::Decode<'b, cbor::Storage> for PoolCertificates {
    fn decode(d: &mut cbor::Decoder<'b>, ctx: &mut cbor::Storage) -> Result<Self, cbor::decode::Error> {
        let mut certificates = Vec::new();
        for item in &mut d.array_iter_with(ctx)? {
            certificates.push(item?);
        }
        Ok(Self(certificates))
    }
}

impl PoolCertificates {
    pub fn append(&mut self, certificate: impl Into<PoolCertificate>) {
        self.0.push(certificate.into());
    }

    pub fn with(mut self, certificate: impl Into<PoolCertificate>) -> Self {
        self.0.push(certificate.into());
        self
    }

    /// Collapse stake pool certificates into the state of the pool as of the start of `current_epoch`:
    /// retirements effective in `current_epoch` or earlier are applied. The stable DB is at most k
    /// blocks in the past. So, if a certificate is submitted near the end (i.e. within k blocks) of the
    /// last epoch, then we could be in a situation where we haven't yet processed the registrations
    /// (since they're processed with a delay of k blocks) but have already moved into the next epoch.
    ///
    /// The certificates are folded in submission order, applying two cancellation rules:
    ///
    /// a. Any re-registration that comes after a retirement cancels that retirement.
    /// b. Any retirement that comes after a retirement cancels that previous retirement.
    ///
    pub fn pending_at(&self, current_epoch: Epoch) -> PendingPoolCertificates<'_> {
        use PoolCertificate::*;

        let mut folded = PendingPoolCertificates {
            certificate: None,
            next_certificates: Vec::new(),
            has_resolved_certificates: false,
        };
        // The latest registration, kept in case a retirement that overwrote it is superseded.
        let mut last_registration: Option<&PoolCertificate> = None;

        for certificate in self.0.iter() {
            match certificate {
                // A re-registration that should now be applied. It overwrites any prior update and
                // cancels any pending retirement, including those scheduled for later epochs.
                r @ Registration(_) => {
                    last_registration = Some(r);
                    folded.next_certificates = Vec::new();
                    folded.certificate = Some(certificate);
                }
                Retirement(effective_in) => {
                    if effective_in <= &current_epoch {
                        // A retirement taking effect *now*. It cancels any pool update and supersedes any
                        // earlier retirement.
                        folded.next_certificates = Vec::new();
                        folded.certificate = Some(certificate);
                    } else {
                        // Not effective yet. This certificate is kept for a later epoch. Being submitted afterwards,
                        // it also supersedes any retirement that would otherwise take effect now.
                        if matches!(folded.certificate, Some(Retirement(_))) {
                            // if there was an earlier registration, put it back
                            folded.certificate = last_registration;
                        }
                        folded.next_certificates.push(certificate);
                    }
                }
            }
        }

        folded.has_resolved_certificates = folded.next_certificates.len() < self.0.len();
        folded
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    #[cfg(any(test, feature = "test-utils"))]
    pub fn len(&self) -> usize {
        self.0.len()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum PoolCertificate {
    Registration(Box<PoolParams>),
    Retirement(Epoch),
}

impl From<PoolParams> for PoolCertificate {
    fn from(params: PoolParams) -> Self {
        Self::Registration(Box::new(params))
    }
}

impl From<Box<PoolParams>> for PoolCertificate {
    fn from(params: Box<PoolParams>) -> Self {
        Self::Registration(params)
    }
}

impl From<Epoch> for PoolCertificate {
    fn from(epoch: Epoch) -> Self {
        Self::Retirement(epoch)
    }
}

impl cbor::encode::Encode<cbor::Storage> for PoolCertificate {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        storage: &mut cbor::Storage,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        // This used to be encoded as `(Option<PoolParams>, Epoch)` tuple, where a
        // retirement is an absent parameters update. We now encode in a similar manner to allow
        // decoding from a 'legacy' format more easily.
        match self {
            Self::Registration(params) => {
                e.array(1)?;
                e.encode_stored(params, storage)?;
            }
            Self::Retirement(at) => {
                e.array(2)?;
                e.null()?;
                e.encode_stored(at, storage)?;
            }
        }
        Ok(())
    }
}

impl<'b> cbor::decode::Decode<'b, cbor::Storage> for PoolCertificate {
    fn decode(d: &mut cbor::Decoder<'b>, storage: &mut cbor::Storage) -> Result<Self, cbor::decode::Error> {
        let len = d
            .array()?
            .ok_or_else(|| cbor::decode::Error::message("expected definite length when decoding PoolCertificate"))?;

        if d.datatype()? == cbor::data::Type::Null {
            d.null()?;
            Ok(Self::Retirement(d.decode_stored(storage)?))
        } else {
            let params = d.decode_stored(storage)?;
            if len == 2 {
                d.skip()?; // Legacy epoch that may be present.
            }
            Ok(Self::Registration(params))
        }
    }
}

/// The outcome of collapsing a pool's future parameters at a given epoch.
#[derive(Debug)]
pub struct PendingPoolCertificates<'a> {
    /// New certificate becoming active at the current epoch: either a registration or a retirement.
    certificate: Option<&'a PoolCertificate>,

    /// The certificates that remain relevant beyond the current epoch: pending retirements and any
    /// yet-to-be-applied updates, minus those cancelled by a subsequent certificate.
    next_certificates: Vec<&'a PoolCertificate>,

    has_resolved_certificates: bool,
}

impl<'a> PendingPoolCertificates<'a> {
    pub fn registration(&self) -> Option<&'a PoolParams> {
        if let Some(PoolCertificate::Registration(params)) = self.certificate { Some(params) } else { None }
    }

    pub fn is_retiring(&self) -> bool {
        matches!(self.certificate, Some(PoolCertificate::Retirement(_)))
    }

    pub fn is_retiring_at(&self, epoch: Epoch) -> bool {
        matches!(self.certificate, Some(PoolCertificate::Retirement(e)) if *e == epoch)
    }

    pub fn to_next_certificates(&self) -> PoolCertificates {
        // Only retirements can be applied at a future epoch and they are cheap to clone.
        PoolCertificates(self.next_certificates.iter().copied().cloned().collect())
    }

    pub fn has_resolved_certificates(&self) -> bool {
        self.has_resolved_certificates
    }

    #[cfg(any(test, feature = "test-utils"))]
    pub fn certificate(&self) -> Option<PoolCertificate> {
        self.certificate.cloned()
    }
}

#[cfg(any(test, feature = "test-utils"))]
pub use tests::*;

#[cfg(any(test, feature = "test-utils"))]
mod tests {
    use std::ops::Range;

    use PoolCertificate::*;
    use amaru_kernel::prop_cbor_roundtrip;
    #[cfg(test)]
    use amaru_kernel::{BytesExt, ToStoredCbor};
    use proptest::{collection, prelude::*};

    use super::*;

    prop_cbor_roundtrip!(prop_cbor_roundtrip_pool_certificate, PoolCertificate, any_pool_certificate(Epoch::from(42)); amaru_kernel::cbor::Storage);

    prop_cbor_roundtrip!(prop_cbor_roundtrip_pool_certificates, PoolCertificates, any_pool_certificates(); amaru_kernel::cbor::Storage);

    proptest! {
        // The on-disk format predates this type: certificates must keep encoding exactly like the
        // `(Option<PoolParams>, Epoch)` tuples found in already-stored pool rows.
        #[test]
        fn prop_decodes_legacy_tuple_encoding(certificate in any_pool_certificate(Epoch::from(42))) {
            let legacy: (Option<&PoolParams>, Epoch) = match &certificate {
                Registration(params) => (Some(params), Epoch::new(999)),
                Retirement(at) => (None, *at),
            };

            prop_assert_eq!(legacy.encode_stored_default().decode_stored_default::<PoolCertificate>().unwrap(), certificate)
        }

        // Whatever the submission order and effective epochs, the pool is registered or retired at
        // `current_epoch` exactly as the reference model says.
        #[test]
        fn prop_pending_at(
            certificates in any_pool_certificates_over(0..6, 0..8),
            current_epoch in 0..6u64,
        ) {
            let current_epoch = Epoch::from(current_epoch);
            let pending = certificates.pending_at(current_epoch);

            prop_assert_eq!(pending.certificate(), effective_at(&certificates, current_epoch));

            let next_certificates = pending.to_next_certificates();
            // there are resolved certificates if the next certificates list is shorter than
            // the original list
            prop_assert_eq!(pending.has_resolved_certificates(), next_certificates.len() < certificates.len());

            // the next certificates are the retirements for later epochs that come after the
            // last registration or due retirement
            prop_assert_eq!(next_certificates, next_at(&certificates, current_epoch));
        }

    }

    // HELPERS

    /// Generate a pool certificate for the given epoch
    pub fn any_pool_certificate(epoch: Epoch) -> impl Strategy<Value = PoolCertificate> {
        prop_oneof![Just(Retirement(epoch)), any::<PoolParams>().prop_map(PoolCertificate::from)]
    }

    /// Generate a list of pool certificates (size 1 to 5) across 3 possible epochs
    pub fn any_pool_certificates() -> impl Strategy<Value = PoolCertificates> {
        any_pool_certificates_over(0..3u64, 1..5)
    }

    /// Generate a list of pool certificates, with size in the given range, across several epochs
    fn any_pool_certificates_over(epochs: Range<u64>, len: Range<usize>) -> impl Strategy<Value = PoolCertificates> {
        collection::vec(epochs, len)
            .prop_flat_map(|epochs| {
                epochs.into_iter().map(|e| any_pool_certificate(Epoch::from(e))).collect::<Vec<_>>()
            })
            .prop_map(PoolCertificates)
    }

    /// Compute the effective certificate at the end of an epoch:
    ///  -  A registration cancels any retirement declared before it
    ///  -  A retirement coming after a registration retires the pool if its epoch is before `current_epoch`.
    #[cfg(test)]
    fn effective_at(certificates: &PoolCertificates, current_epoch: Epoch) -> Option<PoolCertificate> {
        let mut registration: Option<&PoolParams> = None;
        let mut retiring: Option<Epoch> = None;

        for certificate in &certificates.0 {
            match certificate {
                Registration(params) => {
                    registration = Some(params);
                    retiring = None;
                }
                Retirement(epoch) => retiring = Some(*epoch),
            }
        }

        match (retiring, registration) {
            (Some(epoch), _) if epoch <= current_epoch => Some(Retirement(epoch)),
            (_, Some(params)) => Some(PoolCertificate::from(params.clone())),
            _ => None,
        }
    }

    /// Compute the certificates that remain after resolving at `current_epoch`.
    ///
    /// A registration, or a retirement that is due, settles the pool for this epoch and drops
    /// everything submitted before it. Only the retirements for later epochs submitted after the
    /// last such certificate remain. This holds even when a later retirement supersedes the due
    /// one, so the effective certificate alone cannot tell where the resolved part ends.
    #[cfg(test)]
    fn next_at(certificates: &PoolCertificates, current_epoch: Epoch) -> PoolCertificates {
        let last_settled = certificates.0.iter().rposition(|certificate| match certificate {
            Registration(_) => true,
            Retirement(epoch) => *epoch <= current_epoch,
        });
        PoolCertificates(certificates.0[last_settled.map_or(0, |ix| ix + 1)..].to_vec())
    }
}
