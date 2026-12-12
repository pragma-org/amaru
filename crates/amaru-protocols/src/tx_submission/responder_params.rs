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

use std::{
    num::{NonZeroU16, NonZeroU64},
    time::Duration,
};

use amaru_kernel::{NonZeroDuration, cbor};

/// How many of a peer's transactions this node will hold or fetch at once.
///
/// `max_window` caps outstanding tx ids. `fetch_batch_bytes` caps the advertised body bytes in
/// one `RequestTxs`. Either value may be larger than the mux ingress buffer; the responder then
/// asks for fewer ids or fewer bodies per round, so the peer's reply still fits. One advertised
/// transaction that cannot fit in a single reply is rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ResponderParams {
    pub max_window: NonZeroU16,
    pub fetch_batch_bytes: NonZeroU64,
    pub inflight_fetch_timeout: NonZeroDuration,
    pub mempool_insert_timeout: NonZeroDuration,
}

pub const DEFAULT_MAX_OUTSTANDING_TX_IDS: NonZeroU16 =
    NonZeroU16::new(10).expect("DEFAULT_MAX_OUTSTANDING_TX_IDS must be non-zero");

pub const DEFAULT_FETCH_BATCH_BYTES: NonZeroU64 =
    NonZeroU64::new(393_240).expect("DEFAULT_FETCH_BATCH_BYTES must be non-zero");

pub const DEFAULT_INFLIGHT_FETCH_TIMEOUT: NonZeroDuration =
    NonZeroDuration::try_new(Duration::from_secs(10)).expect("DEFAULT_INFLIGHT_FETCH_TIMEOUT must be non-zero");

pub const DEFAULT_MEMPOOL_INSERT_TIMEOUT: NonZeroDuration =
    NonZeroDuration::try_new(Duration::from_secs(5)).expect("DEFAULT_MEMPOOL_INSERT_TIMEOUT must be non-zero");

impl Default for ResponderParams {
    fn default() -> Self {
        Self {
            max_window: DEFAULT_MAX_OUTSTANDING_TX_IDS,
            fetch_batch_bytes: DEFAULT_FETCH_BATCH_BYTES,
            inflight_fetch_timeout: DEFAULT_INFLIGHT_FETCH_TIMEOUT,
            mempool_insert_timeout: DEFAULT_MEMPOOL_INSERT_TIMEOUT,
        }
    }
}

impl ResponderParams {
    pub fn new(max_window: NonZeroU16, fetch_batch_bytes: NonZeroU64) -> Self {
        Self { max_window, fetch_batch_bytes, ..Self::default() }
    }

    pub fn with_inflight_fetch_timeout(mut self, d: NonZeroDuration) -> Self {
        self.inflight_fetch_timeout = d;
        self
    }

    pub fn with_mempool_insert_timeout(mut self, d: NonZeroDuration) -> Self {
        self.mempool_insert_timeout = d;
        self
    }
}

/// Whether the transaction submission initiator should block until it can fulfill a server request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Blocking {
    Yes,
    No,
}

impl<C> cbor::Encode<C> for Blocking {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        _ctx: &mut C,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        match self {
            Blocking::Yes => e.encode(true)?,
            Blocking::No => e.encode(false)?,
        };
        Ok(())
    }
}

impl<'b, C> cbor::Decode<'b, C> for Blocking {
    fn decode(d: &mut cbor::Decoder<'b>, ctx: &mut C) -> Result<Self, cbor::decode::Error> {
        let value = bool::decode(d, ctx)?;
        match value {
            true => Ok(Blocking::Yes),
            false => Ok(Blocking::No),
        }
    }
}

impl From<Blocking> for bool {
    fn from(value: Blocking) -> Self {
        match value {
            Blocking::Yes => true,
            Blocking::No => false,
        }
    }
}
