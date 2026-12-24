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

use crate::{DRep, Lovelace, PoolId, ProtocolVersion, VecSet, cbor, cbor::DecoderExt};

#[derive(Debug)]
pub struct Account {
    pub rewards_and_deposit: Option<(Lovelace, Lovelace)>,
    pub pointers: VecSet<(u64, u64, u64)>,
    pub pool: Option<PoolId>,
    pub drep: Option<DRep>,
}

impl<'b> cbor::decode::Decode<'b, ProtocolVersion> for Account {
    fn decode(d: &mut cbor::Decoder<'b>, version: &mut ProtocolVersion) -> Result<Self, cbor::decode::Error> {
        d.array()?;
        Ok(Account {
            rewards_and_deposit: d.decode_versioned(version)?,
            pointers: d.decode_versioned(version)?,
            pool: d.decode_versioned(version)?,
            drep: d.decode_versioned(version)?,
        })
    }
}
