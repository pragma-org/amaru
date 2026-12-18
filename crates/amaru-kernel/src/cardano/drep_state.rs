// Copyright 2025 PRAGMA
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

use crate::{
    Anchor, Credential, Epoch, Lovelace, ProtocolVersion, VecSet, cbor, cbor::DecoderExt,
    utils::cbor::SerialisedAsArray,
};

#[derive(Debug)]
pub struct DRepState {
    pub expiry: Epoch,
    pub anchor: Option<Box<Anchor>>,
    pub deposit: Lovelace,
    pub delegators: VecSet<Credential>,
}

impl<'b> cbor::decode::Decode<'b, ProtocolVersion> for DRepState {
    fn decode(d: &mut cbor::Decoder<'b>, version: &mut ProtocolVersion) -> Result<Self, cbor::decode::Error> {
        d.array()?;
        Ok(DRepState {
            expiry: d.decode_versioned(version)?,
            anchor: d.decode_versioned::<SerialisedAsArray<_>>(version)?.0,
            deposit: d.decode_versioned(version)?,
            delegators: d.decode_versioned(version)?,
        })
    }
}
