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

use std::collections::BTreeMap;

use crate::{Credential, Epoch, PoolId, Proposal, ProposalId, ProtocolVersion, Vote, cbor, cbor::DecoderExt};

// TODO: Move out of the kernel?
//
// Only used in testing
#[derive(Debug)]
pub struct ProposalState {
    pub id: ProposalId,
    pub procedure: Proposal,
    pub proposed_in: Epoch,
    pub expires_after: Epoch,
    pub committee_votes: BTreeMap<Credential, Vote>,
    pub dreps_votes: BTreeMap<Credential, Vote>,
    pub pools_votes: BTreeMap<PoolId, Vote>,
}

impl<'b> cbor::decode::Decode<'b, ProtocolVersion> for ProposalState {
    fn decode(d: &mut cbor::Decoder<'b>, version: &mut ProtocolVersion) -> Result<Self, cbor::decode::Error> {
        d.array()?;
        let id = d.decode_versioned(version)?;
        let committee_votes = d.decode_versioned(version)?;
        let dreps_votes = d.decode_versioned(version)?;
        let pools_votes = d.decode_versioned(version)?;
        let procedure = d.decode_versioned(version)?;
        let proposed_in = d.decode_versioned(version)?;
        let expires_after = d.decode_versioned(version)?;

        Ok(ProposalState { id, procedure, proposed_in, expires_after, dreps_votes, pools_votes, committee_votes })
    }
}
