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

use std::{cmp::Ordering, fmt, marker::PhantomData};

use super::with_original_bytes::serde_bytes;
use crate::{IndefiniteArray, cbor, from_cbor_no_leftovers, tee, to_cbor};

/// A purported CBOR encoding of `T`, which is only decoded on demand.
///
/// Reading one from a decoder checks that it is a well-formed CBOR item, but not that it is a valid `T`.
/// Comparisons are on the bytes, so two encodings of the same value can differ.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(transparent, bound = "")]
pub struct Encoded<T> {
    #[serde(with = "serde_bytes")]
    bytes: Vec<u8>,
    _phantom: PhantomData<fn() -> T>,
}

impl<T> Encoded<T> {
    pub fn new(value: &T) -> Self
    where
        T: cbor::Encode<()>,
    {
        Self::from_bytes(to_cbor(value))
    }

    fn from_bytes(bytes: Vec<u8>) -> Self {
        Self { bytes, _phantom: PhantomData }
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn decode(&self) -> Result<T, cbor::decode::Error>
    where
        T: for<'d> cbor::Decode<'d, ()>,
    {
        from_cbor_no_leftovers(&self.bytes)
    }
}

impl<T: cbor::Encode<()>> Encoded<Vec<T>> {
    /// Encode a list as an indefinite-length array.
    pub fn indefinite(items: &[T]) -> Self {
        Self::from_bytes(to_cbor(&IndefiniteArray(items)))
    }
}

impl<T> fmt::Debug for Encoded<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Encoded({} bytes)", self.bytes.len())
    }
}

impl<T> Clone for Encoded<T> {
    fn clone(&self) -> Self {
        Self::from_bytes(self.bytes.clone())
    }
}

impl<T> PartialEq for Encoded<T> {
    fn eq(&self, other: &Self) -> bool {
        self.bytes == other.bytes
    }
}

impl<T> Eq for Encoded<T> {}

impl<T> PartialOrd for Encoded<T> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl<T> Ord for Encoded<T> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.bytes.cmp(&other.bytes)
    }
}

impl<'d, T, C> cbor::Decode<'d, C> for Encoded<T> {
    fn decode(d: &mut cbor::Decoder<'d>, _ctx: &mut C) -> Result<Self, cbor::decode::Error> {
        let ((), bytes) = tee(d, |d| d.skip())?;
        Ok(Self::from_bytes(bytes.to_vec()))
    }
}

impl<T, C> cbor::Encode<C> for Encoded<T> {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        _ctx: &mut C,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.writer_mut().write_all(&self.bytes).map_err(cbor::encode::Error::write)
    }
}

#[cfg(test)]
mod tests {
    use super::Encoded;
    use crate::{from_cbor_no_leftovers, to_cbor};

    #[test]
    fn an_invalid_value_is_only_refused_on_demand() {
        let not_a_list = to_cbor(&"a");
        let encoded: Encoded<Vec<u64>> = from_cbor_no_leftovers(&not_a_list).unwrap();
        assert!(encoded.decode().is_err());
    }
}
