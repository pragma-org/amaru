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

use std::{collections::BTreeMap, net::SocketAddr, sync::Arc, time::Duration};

use amaru_kernel::{NetworkMagic, NonEmptyBytes, Peer, cbor};
use amaru_network::connection::TokioConnections;
use amaru_ouroboros::ConnectionsResource;
use amaru_ouroboros_traits::ConnectionProvider;
use amaru_pure_stage::{
    Effect, Effects, StageGraph,
    simulation::{Blocked, Run, SimulationBuilder},
    tokio::TokioBuilder,
    trace_buffer::TraceBuffer,
};
use futures_util::StreamExt;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    runtime::{Handle, Runtime},
    time::timeout,
};
use tracing_subscriber::EnvFilter;

use crate::{
    handshake::{self, Accept, HandshakeInitiator, HandshakeResponder, Mail, Message, Timeout},
    mux::{self, HandlerMessage, MuxMessage, Sent},
    network_effects::create_connection,
    protocol::{PROTO_HANDSHAKE, Role, ingress_limit},
    protocol_messages::{
        version_data::{PeerSharing, VersionData},
        version_number::VersionNumber,
        version_table::{VersionTable, tests::haskell_ping_propose},
    },
};

#[test]
#[ignore]
fn test_against_node() {
    let _guard = crate::network_effects::register_deserializers();
    let _guard = crate::mux::register_deserializers();
    let _guard = crate::handshake::register_deserializers();

    let network_magic = NetworkMagic::for_testing();

    let _ = tracing_subscriber::fmt().with_env_filter(EnvFilter::from_default_env()).with_test_writer().try_init();

    let rt = Runtime::new().unwrap();

    let conn = TokioConnections::new(65535);
    let conn_id = rt.block_on(async { create_connection(&conn).await }).unwrap();

    let trace_buffer = TraceBuffer::new_shared(1000, 1000000);
    let trace_guard = TraceBuffer::drop_guard(&trace_buffer);
    let mut network = SimulationBuilder::default().with_trace_buffer(trace_buffer);

    network.resources().put::<ConnectionsResource>(Arc::new(conn));

    let mux = network.stage("mux", mux::stage);
    let mux = network.wire_up(mux, mux::State::new(conn_id, &[], Role::Initiator, Peer::for_test(3008)));

    let (output, mut rx) = network.output::<handshake::HandshakeResult>("handshake_result", 10);

    let handshake = network.stage("handshake", handshake::initiator);
    let handshake = network.wire_up(
        handshake,
        handshake::HandshakeInitiator::new(
            mux.clone().without_state(),
            output.clone(),
            VersionTable::v11_and_above(network_magic, true, false),
            Peer::for_test(3008),
        ),
    );

    let handshake_bytes = handshake.contramap(handshake::ingest);

    network
        .preload(
            &mux,
            [MuxMessage::Register {
                protocol: PROTO_HANDSHAKE.erase(),
                frame: mux::Frame::OneCborItem,
                handler: handshake_bytes,
                max_buffer: ingress_limit(PROTO_HANDSHAKE),
            }],
        )
        .unwrap();

    let mut running = network.run(rt.handle());

    running
        .breakpoint("output", move |eff| matches!(eff, Effect::External { at_stage, .. } if at_stage == output.name()));

    running.run(Run::skip_and_resolve()).assert_breakpoint("output");
    running.run(Run::skip_and_resolve());
    rt.block_on(running.await_external_effect());
    let result = rx.try_next().unwrap();
    match result {
        handshake::HandshakeResult::Accepted(version, data) => {
            assert!(version >= VersionNumber::V14, "{version:?}");
            assert_eq!(data, VersionData::new(network_magic, true, PeerSharing::Disabled, false));
        }
        handshake::HandshakeResult::Refused(reason) => panic!("{reason:?}"),
        handshake::HandshakeResult::Query(table) => panic!("{table:?}"),
    }

    trace_guard.defuse();
}

#[test]
#[ignore]
fn test_against_node_with_tokio() {
    let _guard = crate::network_effects::register_deserializers();
    let _guard = crate::mux::register_deserializers();
    let _guard = crate::handshake::register_deserializers();

    let network_magic = NetworkMagic::for_testing();

    let _ = tracing_subscriber::fmt().with_env_filter(EnvFilter::from_default_env()).with_test_writer().try_init();

    let rt = Runtime::new().unwrap();

    let conn = TokioConnections::new(65535);
    let conn_id = rt.block_on(create_connection(&conn)).unwrap();

    let trace_buffer = TraceBuffer::new_shared(1000, 1000000);
    let trace_guard = TraceBuffer::drop_guard(&trace_buffer);
    let mut network = TokioBuilder::default();

    network.resources().put::<ConnectionsResource>(Arc::new(conn));

    let mux = network.stage("mux", mux::stage);
    let mux = network.wire_up(mux, mux::State::new(conn_id, &[], Role::Initiator, Peer::for_test(3008)));

    let (output, mut rx) = network.output::<handshake::HandshakeResult>("handshake_result", 10);

    let handshake = network.stage("handshake", handshake::initiator);
    let handshake = network.wire_up(
        handshake,
        handshake::HandshakeInitiator::new(
            mux.clone().without_state(),
            output.clone(),
            VersionTable::v11_and_above(network_magic, true, false),
            Peer::for_test(3008),
        ),
    );

    let handshake_bytes = handshake.contramap(handshake::ingest);

    network
        .preload(
            &mux,
            [MuxMessage::Register {
                protocol: PROTO_HANDSHAKE.erase(),
                frame: mux::Frame::OneCborItem,
                handler: handshake_bytes,
                max_buffer: ingress_limit(PROTO_HANDSHAKE),
            }],
        )
        .unwrap();

    let running = network.run(rt.handle().clone());

    let result = rt.block_on(rx.next()).unwrap();
    match result {
        handshake::HandshakeResult::Accepted(version, data) => {
            assert!(version >= VersionNumber::V14, "{version:?}");
            assert_eq!(data, VersionData::new(NetworkMagic::MAINNET, true, PeerSharing::Disabled, false));
        }
        handshake::HandshakeResult::Refused(reason) => panic!("{reason:?}"),
        handshake::HandshakeResult::Query(table) => panic!("{table:?}"),
    }

    running.abort();
    trace_guard.defuse();
}

fn mux_segment(protocol: u16, payload: &[u8]) -> Vec<u8> {
    let mut frame = Vec::with_capacity(8 + payload.len());
    frame.extend_from_slice(&0u32.to_be_bytes());
    frame.extend_from_slice(&protocol.to_be_bytes());
    let length = u16::try_from(payload.len()).expect("handshake fits in one mux segment");
    frame.extend_from_slice(&length.to_be_bytes());
    frame.extend_from_slice(payload);
    frame
}

/// A TCP client sends the current Haskell `cardano-cli ping` propose (versions 14, 15, and 16).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn haskell_ping_handshake_negotiates_over_tcp() {
    let _network_guard = crate::network_effects::register_deserializers();
    let _mux_guard = crate::mux::register_deserializers();
    let _handshake_guard = crate::handshake::register_deserializers();

    let magic = NetworkMagic::MAINNET;
    let connections = TokioConnections::new(65536);
    let bound = connections.listen(SocketAddr::from(([127, 0, 0, 1], 0))).await.unwrap();
    let mut tcp = TcpStream::connect(bound).await.unwrap();
    tcp.set_nodelay(true).unwrap();
    let (peer, conn_id) = connections.accept(bound).await.unwrap();

    let trace_buffer = TraceBuffer::new_shared(1000, 1_000_000);
    let trace_guard = TraceBuffer::drop_guard(&trace_buffer);
    let mut graph = TokioBuilder::default().with_trace_buffer(trace_buffer);
    graph.resources().put::<ConnectionsResource>(Arc::new(connections));

    let mux = graph.stage("mux", mux::stage);
    let mux = graph.wire_up(
        mux,
        mux::State::new(
            conn_id,
            &[(PROTO_HANDSHAKE.responder().erase(), ingress_limit(PROTO_HANDSHAKE.responder()))],
            Role::Responder,
            peer,
        ),
    );

    let (output, mut rx) = graph.output::<handshake::HandshakeResult>("handshake_result", 10);
    let handshake = graph.stage("handshake", handshake::responder);
    let handshake = graph.wire_up(
        handshake,
        handshake::HandshakeResponder::new(
            mux.clone().without_state(),
            output,
            VersionTable::v11_and_above(magic, false, true),
            peer,
        ),
    );
    graph
        .preload(
            &mux,
            [MuxMessage::Register {
                protocol: PROTO_HANDSHAKE.responder().erase(),
                frame: mux::Frame::OneCborItem,
                handler: handshake.contramap(handshake::ingest),
                max_buffer: ingress_limit(PROTO_HANDSHAKE),
            }],
        )
        .unwrap();

    let running = graph.run(Handle::current());
    let propose = haskell_ping_propose(magic.as_u64());
    tcp.write_all(&mux_segment(0, &propose)).await.unwrap();
    tcp.flush().await.unwrap();

    let read = async {
        let mut header = [0u8; 8];
        tcp.read_exact(&mut header).await.unwrap();
        let mut protocol = bytes::BytesMut::new();
        PROTO_HANDSHAKE.responder().erase().encode(&mut protocol);
        assert_eq!(&header[4..6], protocol.as_ref());
        let length = u16::from_be_bytes([header[6], header[7]]) as usize;
        let mut payload = vec![0u8; length];
        tcp.read_exact(&mut payload).await.unwrap();
        payload
    };
    let (stage_result, payload) =
        timeout(Duration::from_secs(5), async { tokio::join!(rx.next(), read) }).await.expect("handshake over tcp");
    running.abort();
    trace_guard.defuse();

    let agreed = VersionData::new(magic, true, PeerSharing::Disabled, false);
    assert_eq!(stage_result, Some(handshake::HandshakeResult::Accepted(VersionNumber::V15, agreed.clone())));

    let message: Message = cbor::from_cbor_no_leftovers(&payload).expect("accept message");
    assert_eq!(message, Message::Accept(Accept(VersionNumber::V15, agreed)));
}

async fn mux_ack(state: (), msg: MuxMessage, eff: Effects<MuxMessage>) {
    if let MuxMessage::Send(_, _, cr) = msg {
        eff.send(&cr, Sent).await;
    }
    state
}

fn one_version(magic: NetworkMagic) -> (VersionTable<VersionData>, VersionData) {
    let data = VersionData::new(magic, false, PeerSharing::Disabled, false);
    let table = VersionTable { values: BTreeMap::from([(VersionNumber::V14, data.clone())]), unknown: BTreeMap::new() };
    (table, data)
}

fn install_sim() -> (Runtime, SimulationBuilder) {
    let _guards = (
        crate::network_effects::register_deserializers(),
        crate::mux::register_deserializers(),
        crate::handshake::register_deserializers(),
    );
    std::mem::forget(_guards);
    (Runtime::new().unwrap(), SimulationBuilder::default())
}

#[test]
fn initiator_times_out_without_a_reply() {
    let (rt, mut network) = install_sim();
    let (table, _data) = one_version(NetworkMagic::PREPROD);
    let mux = network.stage("mux", mux_ack);
    let mux_ref = mux.sender();
    let _mux = network.wire_up(mux, ());
    let out = network.stage("out", async |inbox: Vec<handshake::HandshakeResult>, _msg, _eff| inbox);
    let out = network.wire_up(out, Vec::new());
    let hs = network.stage("handshake", handshake::initiator);
    let hs = network.wire_up(hs, HandshakeInitiator::new(mux_ref, (*out).clone(), table, Peer::for_test(3001)));
    network.preload(&hs, [handshake::ingest(HandlerMessage::Registered(PROTO_HANDSHAKE.erase()))]).unwrap();
    let mut running = network.run(rt.handle());
    running.run(Run::default()).assert_sleeping();
    let blocked = running.run(Run::skip_wakeups());
    assert!(matches!(blocked, Blocked::Terminated(_)), "{blocked:?}");
}

#[test]
fn responder_times_out_without_a_proposal() {
    let (rt, mut network) = install_sim();
    let (table, _data) = one_version(NetworkMagic::PREPROD);
    let mux = network.stage("mux", mux_ack);
    let mux_ref = mux.sender();
    let _mux = network.wire_up(mux, ());
    let out = network.stage("out", async |inbox: Vec<handshake::HandshakeResult>, _msg, _eff| inbox);
    let out = network.wire_up(out, Vec::new());
    let hs = network.stage("handshake", handshake::responder);
    let hs = network.wire_up(hs, HandshakeResponder::new(mux_ref, (*out).clone(), table, Peer::for_test(3001)));
    network.preload(&hs, [handshake::ingest(HandlerMessage::Registered(PROTO_HANDSHAKE.responder().erase()))]).unwrap();
    let mut running = network.run(rt.handle());
    running.run(Run::default()).assert_sleeping();
    let blocked = running.run(Run::skip_wakeups());
    assert!(matches!(blocked, Blocked::Terminated(_)), "{blocked:?}");
}

#[test]
fn initiator_reply_cancels_the_timeout() {
    let (rt, mut network) = install_sim();
    let (table, data) = one_version(NetworkMagic::PREPROD);
    let mux = network.stage("mux", mux_ack);
    let mux_ref = mux.sender();
    let _mux = network.wire_up(mux, ());
    let out = network.stage("out", async |mut inbox: Vec<handshake::HandshakeResult>, msg, _eff| {
        inbox.push(msg);
        inbox
    });
    let out = network.wire_up(out, Vec::new());
    let hs = network.stage("handshake", handshake::initiator);
    let hs = network.wire_up(hs, HandshakeInitiator::new(mux_ref, (*out).clone(), table, Peer::for_test(3001)));
    network.preload(&hs, [handshake::ingest(HandlerMessage::Registered(PROTO_HANDSHAKE.erase()))]).unwrap();
    let mut running = network.run(rt.handle());
    running.run(Run::default()).assert_sleeping();
    let message = Message::Accept(Accept(VersionNumber::V14, data.clone()));
    running.enqueue_msg(&hs, [handshake::ingest(HandlerMessage::FromNetwork(NonEmptyBytes::encode(&message)))]);
    running.run(Run::skip_wakeups()).assert_idle();
    let got = running.get_state(&out).expect("collector");
    assert_eq!(got, &vec![handshake::HandshakeResult::Accepted(VersionNumber::V14, data)]);
    running.enqueue_msg(&hs, [Mail::Timeout(Timeout)]);
    running.run(Run::skip_wakeups()).assert_idle();
}
