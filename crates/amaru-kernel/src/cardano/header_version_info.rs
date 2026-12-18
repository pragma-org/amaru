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

use crate::cbor;

/// The versions that a block producer reports in the header, from Dijkstra on:
///
/// `[highest_supported_major_version, self_reported_software_tag]`.
///
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HeaderVersionInfo {
    /// Highest major protocol version that the producer supports.
    /// It is not the version of the block itself.
    pub highest_supported_major_version: u32,

    /// Free-form tag that identifies the software of the producer.
    pub self_reported_software_tag: u32,
}

impl<C> cbor::Encode<C> for HeaderVersionInfo {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        _ctx: &mut C,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.array(2)?.u32(self.highest_supported_major_version)?.u32(self.self_reported_software_tag)?;
        Ok(())
    }
}

impl<'b, C> cbor::Decode<'b, C> for HeaderVersionInfo {
    fn decode(d: &mut cbor::Decoder<'b>, _ctx: &mut C) -> Result<Self, cbor::decode::Error> {
        cbor::heterogeneous_array(d, |d, assert_len| {
            assert_len(2)?;
            Ok(Self { highest_supported_major_version: d.u32()?, self_reported_software_tag: d.u32()? })
        })
    }
}
