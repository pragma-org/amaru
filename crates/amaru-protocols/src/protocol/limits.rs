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

//! Node-to-node mux ingress limits.
//!
//! [`ingress_limit`] is what `Register` installs. On the direction that receives bulk bytes it is
//! the `maximumIngressQueue` from ouroboros-network (`Cardano.Network.NodeToNode`): pipelined block
//! bodies, chain-sync headers, tx-submission replies, or a peer-sharing address list. Those match
//! network-spec table 3.15 except block-fetch, where the spec prints 230_686_940 and cardano-node
//! evaluates `addSafetyMargin (max (10 * 2_097_154) (100 * 90_112))`. Handshake is the 4×1440-byte
//! transmission unit from `byteLimitsHandshake` (the spec leaves that row blank). The other
//! direction only receives requests, so its queue is the largest request that direction accepts.
//!
//! [`early_mini_protocol_buffers`] is installed before `Register`. The mux reader is already
//! running during handshake, and a segment for an id that is not buffered fails the connection. A
//! peer may send its opening request in that window. Those caps hold that request, not the bulk
//! queue. `Register` then replaces the cap with [`ingress_limit`].

use super::{
    Erased, KnownProtocol, PROTO_HANDSHAKE, PROTO_N2N_BLOCK_FETCH, PROTO_N2N_CHAIN_SYNC, PROTO_N2N_KEEP_ALIVE,
    PROTO_N2N_PEER_SHARE, PROTO_N2N_TX_SUB, ProtocolId, RoleT,
};

const fn safety(bytes: usize) -> usize {
    bytes + bytes / 10
}

const fn larger(left: usize, right: usize) -> usize {
    if left > right { left } else { right }
}

/// Worst-case canonical CBOR size of `NetworkPoint::Specific`: a 2-element array, a `u64` slot, and
/// a 32-byte hash.
const NETWORK_POINT_MAX_BYTES: usize = 1 + 9 + 34;

/// Canonical CBOR size of one block-fetch `RequestRange`: a 3-element array, tag 0, and two points.
const REQUEST_RANGE_MAX_BYTES: usize = 1 + 1 + 2 * NETWORK_POINT_MAX_BYTES;

/// How many block-fetch `RequestRange`s a client may have in flight.
///
/// The Haskell block-fetch client pipelines range requests to this depth.
pub const BLOCKFETCH_REQUEST_PIPELINE: usize = 100;

/// Chain-sync `FindIntersect` points the request queue will hold.
///
/// Honest clients send an exponential sample, a few dozen points on a real chain. 128 covers that
/// sample and a pipelined run of `RequestNext`.
pub const CHAIN_SYNC_INTERSECT_POINTS: usize = 128;

/// CBOR size of `FindIntersect` with `points` worst-case points.
const fn find_intersect_bytes(points: usize) -> usize {
    let array_header = if points < 24 {
        1
    } else if points < 256 {
        2
    } else {
        3
    };
    1 + 1 + array_header + points * NETWORK_POINT_MAX_BYTES
}

/// Handshake messages must fit in one TCP initial window (4 × 1440).
pub const HANDSHAKE_INGRESS: usize = 4 * 1440;

/// Chain-sync initiator: `addSafetyMargin (chainSyncPipeliningHighMark * 1400)` with high mark 300.
pub const CHAIN_SYNC_INGRESS: usize = safety(300 * 1400);

/// Chain-sync responder: one `FindIntersect` of [`CHAIN_SYNC_INTERSECT_POINTS`] points.
pub const CHAIN_SYNC_REQUEST_INGRESS: usize = safety(find_intersect_bytes(CHAIN_SYNC_INTERSECT_POINTS));

/// Block-fetch initiator: cardano-node's `blockFetchProtocolLimits` at the default pipeline depth.
pub const BLOCK_FETCH_INGRESS: usize = safety(larger(10 * 2_097_154, 100 * 90_112));

/// Block-fetch responder: [`BLOCKFETCH_REQUEST_PIPELINE`] `RequestRange`s.
pub const BLOCK_FETCH_REQUEST_INGRESS: usize = safety(BLOCKFETCH_REQUEST_PIPELINE * REQUEST_RANGE_MAX_BYTES);

/// Tx-submission v2, both directions once the handler is registered: `addSafetyMargin (10 * (44 + 65_540))`.
///
/// The responder does not ask for a `ReplyTxIds` or `ReplyTxs` larger than this. A configured
/// batch that would not fit is requested across smaller rounds. The initiator receives `RequestTxs`,
/// a list of ids bounded by the same reply budget, so it keeps this queue. Before `Register` the
/// responder buffer is only [`OPENING_REQUEST_INGRESS`], enough for `Init`.
pub const TX_SUBMISSION_INGRESS: usize = safety(10 * (44 + 65_540));

/// Keep-alive, both directions once the handler is registered: `addSafetyMargin 1280`.
pub const KEEP_ALIVE_INGRESS: usize = safety(1280);

/// Peer-sharing initiator: one TCP initial window, enough for 255 addresses plus CBOR overhead.
pub const PEER_SHARING_INGRESS: usize = 4 * 1440;

/// One small opening request (`Init`, `KeepAlive`, `ShareRequest`) plus headroom for a longer
/// integer encoding. Also the live peer-sharing responder queue, which only receives `ShareRequest`.
pub const OPENING_REQUEST_INGRESS: usize = 64;

const _: () = {
    assert!(NETWORK_POINT_MAX_BYTES == 44);
    assert!(REQUEST_RANGE_MAX_BYTES == 90);
    assert!(BLOCK_FETCH_REQUEST_INGRESS == 9_900);
    assert!(find_intersect_bytes(CHAIN_SYNC_INTERSECT_POINTS) == 5_636);
    assert!(CHAIN_SYNC_REQUEST_INGRESS == 6_199);
    assert!(HANDSHAKE_INGRESS == 5_760);
    assert!(CHAIN_SYNC_INGRESS == 462_000);
    assert!(BLOCK_FETCH_INGRESS == 23_068_694);
    assert!(TX_SUBMISSION_INGRESS == 721_424);
    assert!(KEEP_ALIVE_INGRESS == 1_408);
    assert!(PEER_SHARING_INGRESS == 5_760);
    assert!(OPENING_REQUEST_INGRESS == 64);
};

/// Ingress buffer installed when `protocol`'s handler is registered.
///
/// Unknown mini-protocol numbers return 0. Callers only pass the node-to-node protocols this
/// node registers; a 0 limit makes the mux drop bytes for that id.
pub fn ingress_limit<R: RoleT>(protocol: ProtocolId<R>) -> usize {
    use KnownProtocol::*;
    let Ok(proto) = KnownProtocol::try_from(protocol) else {
        return 0;
    };
    let requests = protocol.is_responder();
    match proto {
        Handshake => HANDSHAKE_INGRESS,
        ChainSync if requests => CHAIN_SYNC_REQUEST_INGRESS,
        ChainSync => CHAIN_SYNC_INGRESS,
        BlockFetch if requests => BLOCK_FETCH_REQUEST_INGRESS,
        BlockFetch => BLOCK_FETCH_INGRESS,
        TxSubmission => TX_SUBMISSION_INGRESS,
        KeepAlive => KEEP_ALIVE_INGRESS,
        PeerShare if requests => OPENING_REQUEST_INGRESS,
        PeerShare => PEER_SHARING_INGRESS,
    }
}

/// Protocol ids whose bytes the mux holds until `Register`.
///
/// The peer's opening request arrives on the responder id. Other initiator ids are omitted: a
/// segment there before `Register` fails the connection, because this node has not sent a request
/// yet. Handshake is buffered in both directions so `Propose` or `Accept` can arrive before the
/// handshake handler is registered. Peer sharing is included when this side offers it.
pub fn early_mini_protocol_buffers(peer_sharing: bool) -> Vec<(ProtocolId<Erased>, usize)> {
    let mut buffers = vec![
        (PROTO_HANDSHAKE.erase(), HANDSHAKE_INGRESS),
        (PROTO_HANDSHAKE.responder().erase(), HANDSHAKE_INGRESS),
        (PROTO_N2N_CHAIN_SYNC.responder().erase(), CHAIN_SYNC_REQUEST_INGRESS),
        (PROTO_N2N_BLOCK_FETCH.responder().erase(), BLOCK_FETCH_REQUEST_INGRESS),
        (PROTO_N2N_TX_SUB.responder().erase(), OPENING_REQUEST_INGRESS),
        (PROTO_N2N_KEEP_ALIVE.responder().erase(), OPENING_REQUEST_INGRESS),
    ];
    if peer_sharing {
        buffers.push((PROTO_N2N_PEER_SHARE.responder().erase(), OPENING_REQUEST_INGRESS));
    }
    buffers
}

#[cfg(test)]
mod tests {
    use amaru_kernel::{HeaderHash, NetworkPoint, Slot, to_cbor};

    use super::*;
    use crate::{
        blockfetch::{Message as BlockFetch, RequestRange},
        keepalive::{Cookie, Message as KeepAlive},
        peer_sharing::Message as PeerShare,
        tx_submission::Message as TxSubmission,
    };

    fn max_point() -> NetworkPoint {
        NetworkPoint::Specific(Slot::from(u64::MAX), HeaderHash::new([0xff; 32]))
    }

    #[test]
    fn encoded_opening_requests_match_the_budgets() {
        assert_eq!(to_cbor(&max_point()).len(), NETWORK_POINT_MAX_BYTES);

        let range: BlockFetch = RequestRange { from: max_point(), through: max_point() }.into();
        let range_bytes = to_cbor(&range);
        assert_eq!(range_bytes.len(), REQUEST_RANGE_MAX_BYTES);
        assert!(BLOCKFETCH_REQUEST_PIPELINE * range_bytes.len() <= BLOCK_FETCH_REQUEST_INGRESS);
        assert_eq!(safety(BLOCKFETCH_REQUEST_PIPELINE * range_bytes.len()), BLOCK_FETCH_REQUEST_INGRESS);

        assert!(to_cbor(&TxSubmission::Init).len() <= OPENING_REQUEST_INGRESS);
        assert!(to_cbor(&KeepAlive::KeepAlive(Cookie::from(u16::MAX))).len() <= OPENING_REQUEST_INGRESS);
        assert!(to_cbor(&PeerShare::ShareRequest { amount: u8::MAX }).len() <= OPENING_REQUEST_INGRESS);
    }

    #[test]
    fn early_buffers_hold_opening_requests_only() {
        let with_sharing = early_mini_protocol_buffers(true);
        let installed = |buffers: &[(ProtocolId<Erased>, usize)], id: ProtocolId<Erased>| -> Option<usize> {
            buffers.iter().find(|(proto, _)| *proto == id).map(|(_, n)| *n)
        };

        assert_eq!(installed(&with_sharing, PROTO_HANDSHAKE.erase()), Some(HANDSHAKE_INGRESS));
        assert_eq!(installed(&with_sharing, PROTO_HANDSHAKE.responder().erase()), Some(HANDSHAKE_INGRESS));
        assert_eq!(installed(&with_sharing, PROTO_N2N_CHAIN_SYNC.erase()), None);
        assert_eq!(
            installed(&with_sharing, PROTO_N2N_CHAIN_SYNC.responder().erase()),
            Some(CHAIN_SYNC_REQUEST_INGRESS)
        );
        assert_eq!(installed(&with_sharing, PROTO_N2N_BLOCK_FETCH.erase()), None);
        assert_eq!(
            installed(&with_sharing, PROTO_N2N_BLOCK_FETCH.responder().erase()),
            Some(BLOCK_FETCH_REQUEST_INGRESS)
        );
        assert_eq!(installed(&with_sharing, PROTO_N2N_TX_SUB.erase()), None);
        assert_eq!(installed(&with_sharing, PROTO_N2N_TX_SUB.responder().erase()), Some(OPENING_REQUEST_INGRESS));
        assert_eq!(installed(&with_sharing, PROTO_N2N_KEEP_ALIVE.erase()), None);
        assert_eq!(installed(&with_sharing, PROTO_N2N_KEEP_ALIVE.responder().erase()), Some(OPENING_REQUEST_INGRESS));
        assert_eq!(installed(&with_sharing, PROTO_N2N_PEER_SHARE.erase()), None);
        assert_eq!(installed(&with_sharing, PROTO_N2N_PEER_SHARE.responder().erase()), Some(OPENING_REQUEST_INGRESS));

        let total: usize = with_sharing.iter().map(|(_, n)| *n).sum();
        assert_eq!(total, 27_811);
        assert!(total < 32 * 1024);

        let without_sharing = early_mini_protocol_buffers(false);
        assert_eq!(installed(&without_sharing, PROTO_N2N_PEER_SHARE.responder().erase()), None);
        assert_eq!(without_sharing.iter().map(|(_, n)| *n).sum::<usize>(), total - OPENING_REQUEST_INGRESS);
    }

    #[test]
    fn ingress_limit_follows_the_direction_that_receives_the_bytes() {
        assert_eq!(ingress_limit(PROTO_HANDSHAKE), HANDSHAKE_INGRESS);
        assert_eq!(ingress_limit(PROTO_HANDSHAKE.responder()), HANDSHAKE_INGRESS);

        assert_eq!(ingress_limit(PROTO_N2N_CHAIN_SYNC), CHAIN_SYNC_INGRESS);
        assert_eq!(ingress_limit(PROTO_N2N_CHAIN_SYNC.responder()), CHAIN_SYNC_REQUEST_INGRESS);

        assert_eq!(ingress_limit(PROTO_N2N_BLOCK_FETCH), BLOCK_FETCH_INGRESS);
        assert_eq!(ingress_limit(PROTO_N2N_BLOCK_FETCH.responder()), BLOCK_FETCH_REQUEST_INGRESS);

        assert_eq!(ingress_limit(PROTO_N2N_TX_SUB), TX_SUBMISSION_INGRESS);
        assert_eq!(ingress_limit(PROTO_N2N_TX_SUB.responder()), TX_SUBMISSION_INGRESS);

        assert_eq!(ingress_limit(PROTO_N2N_KEEP_ALIVE), KEEP_ALIVE_INGRESS);
        assert_eq!(ingress_limit(PROTO_N2N_KEEP_ALIVE.responder()), KEEP_ALIVE_INGRESS);

        assert_eq!(ingress_limit(PROTO_N2N_PEER_SHARE), PEER_SHARING_INGRESS);
        assert_eq!(ingress_limit(PROTO_N2N_PEER_SHARE.responder()), OPENING_REQUEST_INGRESS);
    }
}
