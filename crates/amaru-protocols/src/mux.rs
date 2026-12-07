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

#[expect(clippy::disallowed_types)]
use std::collections::HashMap;
use std::{
    cell::RefCell,
    collections::{VecDeque, hash_map::Entry},
    num::{NonZeroU16, NonZeroUsize},
    time::{Duration, SystemTime},
};

use amaru_kernel::{NonEmptyBytes, Peer, cbor};
use amaru_observability::{Instrument, debug, debug_span, error, info, trace, warn};
use amaru_ouroboros::ConnectionId;
use amaru_pure_stage::{Effects, Instant, OrTerminateWith, SendData, StageRef, TryInStage};
use anyhow::Context;
use bytes::{Buf, BufMut, Bytes, BytesMut, TryGetError};

use crate::{
    network_effects::{Network, NetworkOps},
    protocol::{Erased, KnownProtocol, ProtocolId, Role, RoleT, ingress_limit},
};

pub fn register_deserializers() -> amaru_pure_stage::DeserializerGuards {
    vec![
        amaru_pure_stage::register_data_deserializer::<MuxMessage>().boxed(),
        amaru_pure_stage::register_data_deserializer::<NonEmptyBytes>().boxed(),
        amaru_pure_stage::register_data_deserializer::<State>().boxed(),
        amaru_pure_stage::register_data_deserializer::<HandlerMessage>().boxed(),
        amaru_pure_stage::register_data_deserializer::<Sent>().boxed(),
        amaru_pure_stage::register_data_deserializer::<Read>().boxed(),
        amaru_pure_stage::register_data_deserializer::<ReaderState>().boxed(),
        amaru_pure_stage::register_data_deserializer::<OutgoingSdu>().boxed(),
        amaru_pure_stage::register_data_deserializer::<Peer>().boxed(),
        amaru_pure_stage::register_data_deserializer::<(ConnectionId, StageRef<MuxMessage>, Role, Peer)>().boxed(),
    ]
}

const MAX_SEGMENT_SIZE: usize = 65535;

/// Assembly and send budget for the first non-empty SDU on a bearer (the handshake segment).
pub const SDU_TIMEOUT_HANDSHAKE: Duration = Duration::from_secs(10);
/// Assembly and send budget for every SDU after that first one.
pub const SDU_TIMEOUT_ESTABLISHED: Duration = Duration::from_secs(30);
/// Inbound wait for the first byte of the first SDU. Later gaps between segments are unbounded.
pub const INBOUND_FIRST_BYTE_TIMEOUT: Duration = Duration::from_secs(5);

/// Bulk mailbox of the mux stage.
///
/// A hot duplex connection runs up to ten handlers. One `Send` and one `WantNext`
/// from each, plus `FromNetwork` and `Written`, is 22; 24 leaves room for a
/// `Register` in the same burst.
pub const MUX_MAILBOX_SIZE: usize = 24;

const HEADER_LEADING_EDGE: NonZeroUsize = NonZeroUsize::MIN;
const HEADER_REST: NonZeroUsize = const {
    let ret = NonZeroUsize::new(7).expect("non-zero");
    assert!(matches!(HEADER_LEADING_EDGE.checked_add(ret.get()), Some(HEADER_LEN)));
    ret
};

/// microseconds part of the wall clock time
#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Timestamp(u32);

impl Timestamp {
    pub fn now() -> Self {
        #[expect(clippy::expect_used)]
        Self(
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .expect("system time is not supposed to be before the UNIX epoch")
                .as_micros() as u32,
        )
    }

    fn encode(self, buffer: &mut BytesMut) {
        buffer.put_u32(self.0);
    }

    pub fn from_instant(instant: Instant) -> Self {
        Self(instant.sim_elapsed().as_micros() as u32)
    }

    fn decode(buffer: &mut Bytes) -> Result<Self, TryGetError> {
        Ok(Self(buffer.try_get_u32()?))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Frame {
    /// Each message is a single CBOR item.
    ///
    /// Framing only measures that item's byte length. Nested structure is skipped iteratively, so a
    /// deeply nested payload cannot overflow the stack at the mux layer.
    OneCborItem,
    /// No message parsing, just buffer the data
    Buffer,
}

impl Frame {
    /// Pull one complete message off `data` according to this framing policy.
    ///
    /// `OneCborItem` uses minicbor's iterative skip. An incomplete item returns `Ok(None)` and
    /// leaves `data` unchanged.
    pub fn try_consume(&self, data: &mut BytesMut) -> Result<Option<NonEmptyBytes>, cbor::decode::Error> {
        match self {
            Frame::OneCborItem => take_one_cbor_item(data),
            Frame::Buffer => Ok(None),
        }
    }
}

fn take_one_cbor_item(data: &mut BytesMut) -> Result<Option<NonEmptyBytes>, cbor::decode::Error> {
    let len = {
        let mut decoder = cbor::Decoder::new(data);
        match decoder.skip() {
            Ok(()) => decoder.position(),
            Err(e) if e.is_end_of_input() => return Ok(None),
            Err(e) => return Err(e),
        }
    };
    let item = data.copy_to_bytes(len);
    #[expect(clippy::expect_used)]
    Ok(Some(item.try_into().expect("guaranteed by CBOR standard")))
}

#[cfg(test)]
mod one_cbor_item_tests {
    use std::thread;

    use test_case::test_case;

    use super::*;

    /// The stack a spawned thread gets by default, and therefore what a connection's worker frames
    /// inbound bytes on. `.cargo/config.toml` raises `RUST_MIN_STACK` for cargo-launched processes
    const DEFAULT_STACK: usize = 2 * 1024 * 1024;

    fn consume(bytes: &[u8]) -> Result<(Option<NonEmptyBytes>, BytesMut), cbor::decode::Error> {
        let mut data = BytesMut::from(bytes);
        let item = Frame::OneCborItem.try_consume(&mut data)?;
        Ok((item, data))
    }

    #[test]
    fn empty_is_incomplete() {
        let (item, rest) = consume(&[]).unwrap();
        assert_eq!(item, None);
        assert!(rest.is_empty());
    }

    #[test]
    fn incomplete_array_waits() {
        let (item, rest) = consume(&[0x81]).unwrap();
        assert_eq!(item, None);
        assert_eq!(&rest[..], &[0x81]);
    }

    #[test]
    fn incomplete_bytes_wait() {
        let (item, rest) = consume(&[0x45, 0x01, 0x02]).unwrap();
        assert_eq!(item, None);
        assert_eq!(&rest[..], &[0x45, 0x01, 0x02]);
    }

    #[test]
    fn complete_int_leaves_the_next_item() {
        let (item, rest) = consume(&[0x01, 0x02]).unwrap();
        assert_eq!(item, Some(NonEmptyBytes::from_slice(&[0x01]).unwrap()));
        assert_eq!(&rest[..], &[0x02]);
    }

    #[test]
    fn nested_array_is_one_item() {
        let bytes = [0x81, 0x81, 0x00, 0x02];
        let (item, rest) = consume(&bytes).unwrap();
        assert_eq!(item.unwrap().as_ref(), &[0x81, 0x81, 0x00]);
        assert_eq!(&rest[..], &[0x02]);
    }

    #[test]
    fn indefinite_array_is_one_item() {
        let bytes = [0x9f, 0x01, 0xff, 0x02];
        let (item, rest) = consume(&bytes).unwrap();
        assert_eq!(item.unwrap().as_ref(), &[0x9f, 0x01, 0xff]);
        assert_eq!(&rest[..], &[0x02]);
    }

    #[test]
    fn tagged_byte_string_is_not_parsed_as_nested_cbor() {
        // Tag 24 wrapping a 1-byte string of `0xff`. The inner bytes are not a CBOR item; framing
        // still takes the complete outer item.
        let bytes = [0xd8, 24, 0x41, 0xff];
        let (item, rest) = consume(&bytes).unwrap();
        assert_eq!(item.unwrap().as_ref(), &bytes);
        assert!(rest.is_empty());
    }

    #[test]
    fn invalid_additional_info_is_an_error() {
        assert!(consume(&[0x1c]).is_err());
    }

    /// A regression aborts the test binary rather than reporting a failure.
    #[test_case(&[0x81], &[]; "definite arrays")]
    #[test_case(&[0x9f], &[0xff]; "indefinite arrays")]
    #[test_case(&[0xa1, 0x00], &[]; "definite maps")]
    #[test_case(&[0xbf, 0x00], &[0xff]; "indefinite maps")]
    fn deep_nesting_does_not_overflow_the_stack(open: &'static [u8], close: &'static [u8]) {
        const DEPTH: usize = 100_000;
        const LEAF: u8 = 0x00;

        let test = move || {
            let mut bytes = Vec::with_capacity((open.len() + close.len()) * DEPTH + 1);
            for _ in 0..DEPTH {
                bytes.extend_from_slice(open);
            }
            bytes.push(LEAF);
            for _ in 0..DEPTH {
                bytes.extend_from_slice(close);
            }

            let (item, rest) = consume(&bytes).unwrap();
            assert_eq!(item.unwrap().as_ref(), bytes.as_slice());
            assert!(rest.is_empty());
        };

        thread::Builder::new().stack_size(DEFAULT_STACK).spawn(test).unwrap().join().unwrap();
    }
}

#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum HandlerMessage {
    Registered(ProtocolId<Erased>),
    FromNetwork(NonEmptyBytes),
}

/// Mux citizen after an initiator has sent `MsgDone`. Any further frame is a protocol error.
async fn done_trap(peer: Peer, msg: HandlerMessage, eff: Effects<HandlerMessage>) -> Peer {
    match msg {
        HandlerMessage::Registered(_) => peer,
        HandlerMessage::FromNetwork(_) => {
            error!(
                protocols::mux::FAILED,
                peer,
                role = "trap",
                operation = "after_done",
                error = "frame after MsgDone"
            );
            eff.terminate().await;
        }
    }
}

pub async fn install_done_trap<M: SendData>(
    muxer: &StageRef<MuxMessage>,
    protocol: ProtocolId<Erased>,
    peer: Peer,
    eff: &Effects<M>,
    tombstone: M,
) {
    let trap = eff.stage("done-trap", done_trap).await;
    let trap = eff.supervise(trap, tombstone);
    let trap = eff.wire_up(trap, peer).await;
    eff.send(
        muxer,
        MuxMessage::Register {
            protocol,
            frame: Frame::OneCborItem,
            handler: trap,
            max_buffer: crate::protocol::ingress_limit(protocol),
        },
    )
    .await;
}

#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Sent;

/// Ask the reader for the next segment. The assembly budget lives in `ReaderState`.
#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Read;

/// Reader stage state. `first_sdu` stays set until a non-empty handshake segment has been assembled.
#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct ReaderState {
    conn: ConnectionId,
    muxer: StageRef<MuxMessage>,
    role: Role,
    peer: Peer,
    first_sdu: bool,
}

/// One mux SDU to write, with the assembly/send timer that applies to that write.
#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct OutgoingSdu {
    pub data: NonEmptyBytes,
    pub timeout: Duration,
}

#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum MuxMessage {
    /// Register the given protocol with its ID so that data will be fed into it
    ///
    /// Note that the handler explicitly needs to request each network message by sending `WantNext`.
    /// This is necessary to allow proper handling of TCP simultaneous open in the handshake protocol.
    Register { protocol: ProtocolId<Erased>, frame: Frame, handler: StageRef<HandlerMessage>, max_buffer: usize },
    /// Buffer incoming data for this protocol ID up to the given limit
    /// (this should be followed by Register eventually, to then consume the data)
    ///
    /// Setting the size to zero means that data are dropped without begin buffered
    /// and without tearing down the connection.
    Buffer(ProtocolId<Erased>, usize),
    /// Send the given message on the protocol ID and notify when enqueued in TCP buffer
    Send(ProtocolId<Erased>, NonEmptyBytes, StageRef<Sent>),
    /// internal message coming from the TCP stream reader
    FromNetwork(Timestamp, ProtocolId<Erased>, NonEmptyBytes),
    /// Notify that the segment has been written to the TCP stream
    Written,
    /// Permit the next invocation of the Protocol with data from the network.
    WantNext(ProtocolId<Erased>),
    /// Reading or writing error occurred
    Terminate,
}

impl MuxMessage {
    /// Register a handler for individual CBOR messages with the protocol's ingress limit.
    pub fn register_cbor(protocol: ProtocolId<Erased>, handler: StageRef<HandlerMessage>) -> Self {
        Self::Register { protocol, frame: Frame::OneCborItem, handler, max_buffer: ingress_limit(protocol) }
    }
}

#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct State {
    conn: Connection,
    muxer: Muxer,
    sending: bool,
    peer: Peer,
}

#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
enum Connection {
    Unint(ConnectionId),
    Init(StageRef<OutgoingSdu>, StageRef<Read>),
}

impl State {
    /// Create a new state with the given connection ID, buffering the given protocols.
    ///
    /// Upon receiving the first message, the stage starts reading from the network.
    /// Bytes for a protocol in `buffer` (or named later by [`MuxMessage::Buffer`]) are held
    /// until `Register` installs its handler. Bytes for any other protocol fail the connection.
    pub fn new(conn: ConnectionId, buffer: &[(ProtocolId<Erased>, usize)], role: Role, peer: Peer) -> Self {
        let mut muxer = Muxer::new(role);
        for &(proto_id, limit) in buffer {
            #[expect(clippy::expect_used)]
            muxer.buffer(proto_id, limit).expect("no buffered data yet");
        }
        Self { conn: Connection::Unint(conn), muxer, sending: false, peer }
    }

    pub async fn init(
        &mut self,
        eff: &mut Effects<MuxMessage>,
    ) -> (&mut Muxer, &mut bool, &StageRef<OutgoingSdu>, &StageRef<Read>) {
        match &mut self.conn {
            Connection::Unint(conn) => {
                let writer = eff
                    .stage(
                        format!("writer-{}", conn),
                        move |(conn, muxer, role, peer): (ConnectionId, StageRef<MuxMessage>, Role, Peer),
                              OutgoingSdu { data, timeout }: OutgoingSdu,
                              eff| async move {
                            Network::new(&eff)
                                .send(conn, data, Some(timeout))
                                .or_terminate_with(&eff, async |err| {
                                    error!(
                                        protocols::mux::FAILED,
                                        role = role.to_string(),
                                        operation = "send",
                                        peer,
                                        error = err.to_string()
                                    );
                                })
                                .await;
                            eff.send(&muxer, MuxMessage::Written).await;
                            (conn, muxer, role, peer)
                        },
                    )
                    .await;
                let writer = eff.supervise(writer, MuxMessage::Terminate);
                let writer = eff.wire_up(writer, (*conn, eff.me(), self.muxer.role(), self.peer)).await;
                let reader = eff.stage(format!("reader-{}", conn), read_segment).await;
                let reader = eff.supervise(reader, MuxMessage::Terminate);
                let reader =
                    eff.wire_up(reader, ReaderState::first(*conn, eff.me(), self.muxer.role(), self.peer)).await;
                eff.send(&reader, Read).await;
                self.conn = Connection::Init(writer, reader);
            }
            Connection::Init(..) => {}
        }
        let Connection::Init(writer, reader) = &self.conn else { unreachable!() };
        (&mut self.muxer, &mut self.sending, writer, reader)
    }
}

pub async fn stage(mut state: State, msg: MuxMessage, mut eff: Effects<MuxMessage>) -> State {
    let peer = state.peer;
    let (muxer, sending, writer, reader) = state.init(&mut eff).await;

    handle_msg(msg, &eff, muxer, sending, writer, reader)
        .await
        .or_terminate(&eff, async |error| {
            use std::fmt::Write;
            let mut err = String::new();
            for error in error.chain() {
                if !err.is_empty() {
                    err.push_str(" <- ");
                }
                write!(&mut err, "{}", error).ok();
            }
            warn!(
                protocols::mux::FAILED,
                peer,
                role = muxer.role().to_string().to_string().to_string().to_string(),
                operation = "muxing",
                error = err.to_string()
            );
        })
        .await;

    state
}

async fn handle_msg(
    msg: MuxMessage,
    eff: &Effects<MuxMessage>,
    muxer: &mut Muxer,
    sending: &mut bool,
    writer: &StageRef<OutgoingSdu>,
    reader: &StageRef<Read>,
) -> anyhow::Result<()> {
    match msg {
        MuxMessage::Register { protocol, frame, handler, max_buffer } => {
            muxer.register(protocol, frame, max_buffer, handler, eff).await
        }
        MuxMessage::Buffer(proto_id, limit) => muxer.buffer(proto_id, limit),
        MuxMessage::Send(proto_id, bytes, sent) => {
            trace!(protocols::mux::protocol::SEND, proto_id = proto_id.to_string(), bytes = bytes.len().get() as u64);
            muxer.outgoing(proto_id, bytes.into(), sent);
            if !*sending && let Some((proto_id, bytes)) = muxer.next_segment(eff).await {
                *sending = true;
                let header = muxer.encode_header(eff, proto_id, &bytes).await;
                let timeout = muxer.take_send_budget();
                eff.send(writer, OutgoingSdu { data: header, timeout }).await;
            }
            Ok(())
        }
        MuxMessage::FromNetwork(timestamp, proto_id, bytes) => {
            trace!(
                protocols::mux::protocol::RECEIVED,
                proto_id = proto_id.to_string(),
                bytes = bytes.len().get() as u64
            );
            muxer
                .received(timestamp, proto_id.opposite(), bytes.into(), eff)
                .await
                .with_context(|| format!("reading network message for protocol {}", proto_id))?;
            eff.send(reader, Read).await;
            Ok(())
        }
        MuxMessage::WantNext(proto_id) => {
            muxer.want_next(proto_id, eff).await.with_context(|| format!("reading message for protocol {}", proto_id))
        }
        MuxMessage::Written => {
            *sending = false;
            if let Some((proto_id, bytes)) = muxer.next_segment(eff).await {
                *sending = true;
                let header = muxer.encode_header(eff, proto_id, &bytes).await;
                let timeout = muxer.take_send_budget();
                eff.send(writer, OutgoingSdu { data: header, timeout }).await;
            }
            Ok(())
        }
        MuxMessage::Terminate => {
            debug!(protocols::mux::TERMINATING, role = muxer.role().to_string().to_string().to_string().to_string());
            eff.terminate().await;
        }
    }
}

impl ReaderState {
    fn first(conn: ConnectionId, muxer: StageRef<MuxMessage>, role: Role, peer: Peer) -> Self {
        Self { conn, muxer, role, peer, first_sdu: true }
    }
}

async fn read_segment(mut state: ReaderState, Read: Read, eff: Effects<Read>) -> ReaderState {
    let assembly = if state.first_sdu { SDU_TIMEOUT_HANDSHAKE } else { SDU_TIMEOUT_ESTABLISHED };
    // Inbound silence before the handshake segment is 5s. That wait shares `first_sdu` with the
    // 10s assembly budget. The segment itself must be a non-empty handshake.
    let leading_timeout = (state.role == Role::Responder && state.first_sdu).then_some(INBOUND_FIRST_BYTE_TIMEOUT);
    let conn = state.conn;
    let role = state.role;
    let peer = state.peer;

    let header = loop {
        let first = Network::new(&eff)
            .recv(conn, HEADER_LEADING_EDGE, leading_timeout)
            .or_terminate_with(&eff, async |err| {
                warn!(
                    protocols::mux::FAILED,
                    role = role.to_string(),
                    peer,
                    operation = "recv_header_leading_edge",
                    error = err.to_string()
                );
            })
            .await;

        let started = eff.clock().await;
        let rest = Network::new(&eff)
            .recv(conn, HEADER_REST, Some(assembly))
            .or_terminate_with(&eff, async |err| {
                error!(
                    protocols::mux::FAILED,
                    role = role.to_string(),
                    peer,
                    operation = "recv_header_rest",
                    error = err.to_string()
                );
            })
            .await;

        let mut header_bytes = BytesMut::with_capacity(HEADER_LEN.get());
        header_bytes.extend_from_slice(first.as_ref());
        header_bytes.extend_from_slice(rest.as_ref());
        let mut header_bytes = header_bytes.freeze();

        let Some(header) = Header::decode(&mut header_bytes)
            .or_terminate(&eff, async |err| {
                error!(
                    protocols::mux::FAILED,
                    peer,
                    role = role.to_string(),
                    operation = "decode_header",
                    error = err.to_string()
                );
            })
            .await
        else {
            if state.first_sdu {
                reject_first_segment(&state, &eff, "first segment is empty").await;
            }
            info!(protocols::mux::EMPTY_SEGMENT, peer, role = role.to_string());
            continue;
        };

        if state.first_sdu && !is_handshake(header.proto_id) {
            reject_first_segment(&state, &eff, "first segment is not the handshake").await;
        }

        let now = eff.clock().await;
        let remaining = assembly.saturating_sub(now.saturating_since(started));
        if remaining.is_zero() {
            error!(
                protocols::mux::FAILED,
                peer,
                role = role.to_string(),
                operation = "recv_data",
                error = "sdu timeout (no time left for payload)"
            );
            eff.terminate().await;
        }

        let data = Network::new(&eff)
            .recv(conn, header.length.into(), Some(remaining))
            .or_terminate_with(&eff, async |err| {
                error!(
                    protocols::mux::FAILED,
                    peer,
                    role = role.to_string(),
                    operation = "recv_data",
                    error = err.to_string()
                );
            })
            .await;

        state.first_sdu = false;
        break (header, data);
    };

    let (header, data) = header;
    eff.send(&state.muxer, MuxMessage::FromNetwork(header.timestamp, header.proto_id, data)).await;
    state
}

/// Mini-protocol 0 in either direction: a handshake request or a handshake response.
fn is_handshake(proto_id: ProtocolId<Erased>) -> bool {
    matches!(KnownProtocol::try_from(proto_id), Ok(KnownProtocol::Handshake))
}

/// The first segment was empty or was not mini-protocol 0. Reset the bearer.
async fn reject_first_segment(state: &ReaderState, eff: &Effects<Read>, error: &str) -> ! {
    let peer = state.peer;
    let role = state.role.to_string();
    error!(protocols::mux::FAILED, peer, role = role.clone(), operation = "first_segment", error = error.to_string());
    if let Err(err) = Network::new(eff).reset(state.conn).await {
        error!(protocols::mux::FAILED, peer, role = role, operation = "reset", error = err.to_string());
    }
    eff.terminate().await
}

/// A header for a segment of data.
///
/// The first segment on a bearer has to be a non-empty handshake. Later empty segments are
/// ignored: the network spec does not forbid them, and this node never sends them.
struct Header {
    timestamp: Timestamp,
    proto_id: ProtocolId<Erased>,
    length: NonZeroU16,
}
const HEADER_LEN: NonZeroUsize = NonZeroUsize::new(8).expect("8 is a valid non-zero size");

impl Header {
    pub fn encode<R: RoleT>(proto_id: ProtocolId<R>, bytes: impl AsRef<[u8]>, timestamp: Timestamp) -> NonEmptyBytes {
        thread_local! {
            static BUFFER: RefCell<BytesMut> = RefCell::new(BytesMut::with_capacity(HEADER_LEN.get() + MAX_SEGMENT_SIZE));
        }
        let bytes = bytes.as_ref();
        BUFFER.with_borrow_mut(move |buffer| {
            buffer.clear();
            timestamp.encode(buffer);
            proto_id.encode(buffer);
            buffer.put_u16(bytes.len() as u16);
            buffer.extend_from_slice(bytes);
            #[expect(clippy::expect_used)]
            buffer.copy_to_bytes(buffer.remaining()).try_into().expect("guaranteed by writing to the buffer")
        })
    }

    pub fn decode(buffer: &mut Bytes) -> Result<Option<Self>, TryGetError> {
        let timestamp = Timestamp::decode(buffer)?;
        let proto_id = ProtocolId::decode(buffer)?;
        let length = buffer.try_get_u16()?;
        Ok(NonZeroU16::new(length).map(|length| Self { timestamp, proto_id, length }))
    }
}

#[expect(clippy::disallowed_types)]
type Protocols = HashMap<ProtocolId<Erased>, PerProto>;

#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Muxer {
    protocols: Protocols,
    outgoing: Vec<ProtocolId<Erased>>,
    next_out: usize,
    role: Role,
    /// The next outbound segment is the first one on this bearer.
    first_send: bool,
}

impl Muxer {
    pub fn new(role: Role) -> Self {
        Self { protocols: Protocols::new(), outgoing: Vec::new(), next_out: 0, role, first_send: true }
    }

    /// 10s for the first outbound segment, 30s after that. Consumed when the segment is handed to the writer.
    fn take_send_budget(&mut self) -> Duration {
        if self.first_send {
            self.first_send = false;
            SDU_TIMEOUT_HANDSHAKE
        } else {
            SDU_TIMEOUT_ESTABLISHED
        }
    }

    pub fn role(&self) -> Role {
        self.role
    }

    async fn encode_header<M>(
        &mut self,
        eff: &Effects<M>,
        proto_id: ProtocolId<Erased>,
        bytes: &Bytes,
    ) -> NonEmptyBytes {
        let instant = eff.clock().await;
        let timestamp = Timestamp::from_instant(instant);
        Header::encode(proto_id, bytes, timestamp)
    }

    pub async fn register<M>(
        &mut self,
        proto_id: ProtocolId<Erased>,
        frame: Frame,
        max_buffer: usize,
        handler: StageRef<HandlerMessage>,
        eff: &Effects<M>,
    ) -> anyhow::Result<()> {
        async {
            eff.send(&handler, HandlerMessage::Registered(proto_id)).await;
            self.do_register(proto_id, frame, max_buffer, handler);
            Ok(())
        }
        .instrument(debug_span!(protocols::mux::protocol::REGISTER,).into())
        .await
    }

    pub fn buffer(&mut self, proto_id: ProtocolId<Erased>, limit: usize) -> anyhow::Result<()> {
        let _span = debug_span!(protocols::mux::protocol::BUFFER,);
        let _guard = _span.enter();

        let pp = self.do_register(proto_id, Frame::Buffer, limit, StageRef::blackhole());
        if limit == 0 {
            trace!(protocols::mux::protocol::BUFFER_IGNORING, buffer = pp.incoming.len());
            pp.incoming.clear();
        } else if pp.incoming.len() > limit {
            warn!(protocols::mux::protocol::BUFFER_OVERFLOW, buffer = pp.incoming.len(), limit);
            anyhow::bail!("reducing buffer ({}) leads to excess data ({})", limit, pp.incoming.len());
        }
        Ok(())
    }

    fn do_register(
        &mut self,
        proto_id: ProtocolId<Erased>,
        frame: Frame,
        max_buffer: usize,
        handler: StageRef<HandlerMessage>,
    ) -> &mut PerProto {
        if !self.outgoing.contains(&proto_id) {
            self.outgoing.push(proto_id);
        }
        match self.protocols.entry(proto_id) {
            Entry::Occupied(pp) => {
                let pp = pp.into_mut();
                trace!(protocols::mux::protocol::WANT_UPDATED, want = pp.wanted);
                pp.frame = frame;
                pp.max_buffer = max_buffer;
                pp.handler = handler;
                pp
            }
            Entry::Vacant(pp) => pp.insert(PerProto::new(handler, frame, max_buffer)),
        }
    }

    pub fn outgoing(&mut self, proto_id: ProtocolId<Erased>, bytes: Bytes, sent: StageRef<Sent>) {
        let _span = debug_span!(
            protocols::mux::protocol::OUTGOING,
            proto_id = format!("{}", proto_id),
            bytes = bytes.len() as u64
        );
        let _guard = _span.enter();

        trace!(protocols::mux::protocol::ENQUEUE, proto_id = proto_id.to_string(), bytes = bytes.len() as u64);
        #[allow(clippy::expect_used)]
        self.protocols
            .get_mut(&proto_id)
            .ok_or_else(|| anyhow::anyhow!("protocol {} not registered", proto_id))
            .expect("internal error")
            .enqueue_send(bytes, sent);
    }

    pub async fn next_segment<M>(&mut self, eff: &Effects<M>) -> Option<(ProtocolId<Erased>, Bytes)> {
        async {
            for idx in (self.next_out..self.outgoing.len()).chain(0..self.next_out) {
                let proto_id = self.outgoing[idx];
                #[allow(clippy::expect_used)]
                let proto = self.protocols.get_mut(&proto_id).expect("invariant violation");
                let Some(bytes) = proto.next_segment(eff).await else {
                    continue;
                };
                self.next_out = (idx + 1) % self.outgoing.len();
                trace!(
                    protocols::mux::protocol::SEGMENT_SENT,
                    proto_id = proto_id.to_string(),
                    bytes = bytes.len() as u64,
                    next = self.next_out as u64
                );
                return Some((proto_id, bytes));
            }
            None
        }
        .instrument(debug_span!(protocols::mux::protocol::NEXT_SEGMENT,).into())
        .await
    }

    pub async fn received<M>(
        &mut self,
        timestamp: Timestamp,
        proto_id: ProtocolId<Erased>,
        bytes: Bytes,
        eff: &Effects<M>,
    ) -> anyhow::Result<()> {
        let byte_len = bytes.len() as u64;
        async {
            let Some(proto) = self.protocols.get_mut(&proto_id) else {
                anyhow::bail!("received data for unknown protocol {}", proto_id);
            };
            proto.received(timestamp, bytes, eff).await
        }
        .instrument(debug_span!(protocols::mux::protocol::HANDLE, bytes = byte_len).into())
        .await
    }

    pub async fn want_next<M>(&mut self, proto_id: ProtocolId<Erased>, eff: &Effects<M>) -> anyhow::Result<()> {
        async {
            #[allow(clippy::expect_used)]
            self.protocols
                .get_mut(&proto_id)
                .ok_or_else(|| anyhow::anyhow!("protocol {} not registered", proto_id))
                .expect("internal error")
                .want_next(eff)
                .await?;
            Ok(())
        }
        .instrument(debug_span!(protocols::mux::protocol::WANT_NEXT,).into())
        .await
    }
}

#[derive(PartialEq, serde::Serialize, serde::Deserialize)]
struct PerProto {
    incoming: BytesMut,
    outgoing: BytesMut,
    sent_bytes: usize,
    notifiers: VecDeque<(StageRef<Sent>, usize)>,
    handler: StageRef<HandlerMessage>,
    wanted: usize,
    frame: Frame,
    max_buffer: usize,
}

impl std::fmt::Debug for PerProto {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PerProto")
            .field("incoming", &self.incoming.len())
            .field("outgoing", &self.outgoing.len())
            .field("sent_bytes", &self.sent_bytes)
            .field("notifiers", &self.notifiers)
            .field("handler", &self.handler)
            .field("wanted", &self.wanted)
            .field("frame", &self.frame)
            .field("max_buffer", &self.max_buffer)
            .finish()
    }
}

impl PerProto {
    pub fn new(handler: StageRef<HandlerMessage>, frame: Frame, max_buffer: usize) -> Self {
        Self {
            incoming: BytesMut::new(),
            outgoing: BytesMut::new(),
            sent_bytes: 0,
            notifiers: VecDeque::new(),
            handler,
            wanted: 0,
            frame,
            max_buffer,
        }
    }

    pub async fn received<M>(&mut self, _timestamp: Timestamp, bytes: Bytes, eff: &Effects<M>) -> anyhow::Result<()> {
        if self.max_buffer == 0 {
            debug!(protocols::mux::protocol::IGNORING_BYTES, bytes = bytes.len());
            return Ok(());
        }
        trace!(protocols::mux::protocol::BYTES_RECEIVED, wanted = self.wanted);
        if self.incoming.len() + bytes.len() > self.max_buffer {
            info!(
                protocols::mux::protocol::BUFFER_EXCEEDED,
                buffered = self.incoming.len(),
                max_buffer = self.max_buffer
            );
            anyhow::bail!(
                "message (size {}) plus buffer (size {}) exceeds limit ({})",
                bytes.len(),
                self.incoming.len(),
                self.max_buffer
            );
        }
        self.incoming.extend(&bytes);
        while self.wanted > 0
            && let Some(bytes) = self.frame.try_consume(&mut self.incoming)?
        {
            trace!(protocols::mux::protocol::MESSAGE_EXTRACTED, bytes = bytes.len().get());
            eff.send(&self.handler, HandlerMessage::FromNetwork(bytes)).await;
            self.wanted -= 1;
        }
        Ok(())
    }

    pub async fn want_next<M>(&mut self, eff: &Effects<M>) -> anyhow::Result<()> {
        trace!(protocols::mux::protocol::BYTES_RECEIVED, wanted = self.wanted);
        if !self.incoming.is_empty()
            && let Some(bytes) = self.frame.try_consume(&mut self.incoming)?
        {
            trace!(protocols::mux::protocol::MESSAGE_EXTRACTED, bytes = bytes.len().get());
            eff.send(&self.handler, HandlerMessage::FromNetwork(bytes)).await;
        } else {
            trace!(protocols::mux::protocol::DELIVERY_DEFERRED);
            self.wanted += 1;
        }
        Ok(())
    }

    pub fn enqueue_send(&mut self, bytes: Bytes, sent: StageRef<Sent>) {
        self.outgoing.extend(&bytes);
        self.notifiers.push_back((sent, self.sent_bytes + self.outgoing.len()));
    }

    pub async fn next_segment<M>(&mut self, eff: &Effects<M>) -> Option<Bytes> {
        if self.outgoing.is_empty() {
            return None;
        }
        let size = self.outgoing.len().min(MAX_SEGMENT_SIZE);
        self.sent_bytes += size;
        while let Some((_sent, size)) = self.notifiers.front() {
            if self.sent_bytes >= *size {
                #[expect(clippy::expect_used)]
                let (sent, _) = self.notifiers.pop_front().expect("checked above");
                eff.send(&sent, Sent).await;
            } else {
                break;
            }
        }
        Some(self.outgoing.copy_to_bytes(size))
    }
}

#[cfg(test)]
mod tests {
    use std::{fmt, sync::Arc, time::Duration};

    use amaru_network::connection::TokioConnections;
    use amaru_ouroboros::ConnectionsResource;
    use amaru_ouroboros_traits::ConnectionProvider;
    use amaru_pure_stage::{
        Effect, ExternalEffect, Name, StageGraph,
        simulation::{Blocked, Run, SimulationBuilder, SimulationRunning},
        tokio::TokioBuilder,
        trace_buffer::TraceBuffer,
    };
    use futures_util::StreamExt;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
        runtime::Handle,
        time::timeout,
    };
    use tracing_subscriber::EnvFilter;

    use super::*;
    use crate::{
        network_effects::{CloseError, ReceiveError, RecvEffect, ResetEffect, SendEffect, SendError},
        protocol::{Initiator, PROTO_HANDSHAKE, PROTO_N2N_BLOCK_FETCH, PROTO_TEST, Responder},
    };

    /// Tests with real async behaviour unfortunately need real wall clock sleep time to allow
    /// things to propagate or assert that something doesn’t get propagated. If tests below are
    /// flaky then this value may be too small for the machine running the test.
    const SAFE_SLEEP: Duration = Duration::from_millis(400);
    const TIMEOUT: Duration = Duration::from_secs(1);

    fn test_peer() -> Peer {
        Peer::for_test(3007)
    }

    #[expect(clippy::wildcard_enum_match_arm)]
    fn external<T: ExternalEffect>(effect: &Effect) -> &T {
        match effect {
            Effect::External { effect, .. } => {
                effect.cast_ref::<T>().unwrap_or_else(|| panic!("expected {}", std::any::type_name::<T>()))
            }
            other => panic!("expected External, got {other:?}"),
        }
    }

    fn wire_child_name<T>(running: &SimulationRunning, parent: &Name, initial: &T) -> Name
    where
        T: PartialEq + std::fmt::Debug + amaru_pure_stage::SendData,
    {
        let hit = running.breakpoint_effect();
        #[expect(clippy::wildcard_enum_match_arm)]
        match hit.effect() {
            Effect::WireStage { at_stage, name, initial_state, .. } => {
                assert_eq!(at_stage, parent);
                let got = initial_state.cast_ref::<T>().expect("wire-up initial state");
                assert_eq!(got, initial);
                name.clone()
            }
            other => panic!("expected WireStage, got {other:?}"),
        }
    }

    async fn s<F: Future>(f: F)
    where
        F::Output: fmt::Debug,
    {
        timeout(SAFE_SLEEP, f).await.unwrap_err();
    }

    async fn t<F: Future>(f: F) -> F::Output {
        timeout(TIMEOUT, f).await.unwrap()
    }

    #[tokio::test]
    async fn test_tcp() {
        let _guard = amaru_pure_stage::register_data_deserializer::<MuxMessage>();
        let _guard = amaru_pure_stage::register_data_deserializer::<NonEmptyBytes>();
        let _guard = amaru_pure_stage::register_effect_deserializer::<SendEffect>();
        let _guard = amaru_pure_stage::register_effect_deserializer::<RecvEffect>();
        let _guard = amaru_pure_stage::register_data_deserializer::<State>();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server_addr = listener.local_addr().unwrap();
        let server_task = tokio::spawn(async move { listener.accept().await.unwrap().0 });

        let network = TokioConnections::new(65536);
        let conn_id = t(network.connect(Peer::try_from(server_addr).unwrap(), Duration::from_secs(5))).await.unwrap();
        let mut tcp = t(server_task).await.unwrap();

        let trace_buffer = TraceBuffer::new_shared(1000, 1000000);
        let trace_guard = TraceBuffer::drop_guard(&trace_buffer);
        let mut graph = SimulationBuilder::default().with_trace_buffer(trace_buffer);

        let mux = graph.stage("mux", super::stage);
        let mux = graph.wire_up(
            mux,
            State::new(conn_id, &[(PROTO_HANDSHAKE.erase(), 0), (PROTO_TEST.erase(), 0)], Role::Initiator, test_peer()),
        );

        let (output, mut rx) = graph.output::<HandlerMessage>("output", 10);
        let (sent, mut sent_rx) = graph.output::<Sent>("sent", 10);
        let input = graph.input(&mux);

        graph.resources().put::<ConnectionsResource>(Arc::new(network));

        let mut running = graph.run(&tokio::runtime::Handle::current());
        let join_handle = tokio::spawn(async move {
            loop {
                let blocked = running.run(Run::skip_wakeups());
                eprintln!("{blocked:?}");
                match blocked {
                    Blocked::Idle => running.await_external_input().await,
                    Blocked::Sleeping { .. } => unreachable!(),
                    Blocked::Deadlock(send_blocks) => panic!("deadlock: {:?}", send_blocks),
                    Blocked::Breakpoint(..) => unreachable!(),
                    Blocked::Busy { external_effects, .. } => {
                        assert!(external_effects > 0);
                        running.await_external_effect().await;
                    }
                    Blocked::Terminated(name) => return name,
                };
            }
        });

        input
            .send(MuxMessage::Send(PROTO_TEST.erase(), Bytes::copy_from_slice(&[1, 24, 33]).try_into().unwrap(), sent))
            .await
            .unwrap();
        let mut buf = [0u8; 11];
        assert_eq!(t(tcp.read_exact(&mut buf)).await.unwrap(), 11);
        t(sent_rx.next()).await.unwrap();
        // first four bytes are timestamp; proto ID is 257 (0x0101), length is 3
        assert_eq!(&buf[4..], [1, 1, 0, 3, 1, 24, 33]);

        input
            .send(MuxMessage::Register {
                protocol: PROTO_TEST.erase(),
                frame: Frame::OneCborItem,
                handler: output,
                max_buffer: 100,
            })
            .await
            .unwrap();
        assert_eq!(t(rx.next()).await.unwrap(), HandlerMessage::Registered(PROTO_TEST.erase()));

        input.send(MuxMessage::WantNext(PROTO_TEST.erase())).await.unwrap();

        // The first segment has to be a handshake. Limit 0 drops it.
        let handshake = Header::encode(PROTO_HANDSHAKE.responder(), [1u8], Timestamp(1));
        t(tcp.write_all(handshake.as_ref())).await.unwrap();

        // need to flip role bit before sending as responses
        buf[4] |= 0x80;

        t(tcp.write_all(&buf)).await.unwrap();
        t(tcp.flush()).await.unwrap();
        assert_eq!(t(rx.next()).await.unwrap(), HandlerMessage::FromNetwork(NonEmptyBytes::from_slice(&[1]).unwrap()));
        s(rx.next()).await;
        input.send(MuxMessage::WantNext(PROTO_TEST.erase())).await.unwrap();
        assert_eq!(
            t(rx.next()).await.unwrap(),
            HandlerMessage::FromNetwork(NonEmptyBytes::from_slice(&[24, 33]).unwrap())
        );

        // wrong protocol ID
        buf[5] += 1;
        t(tcp.write_all(&buf)).await.unwrap();
        t(tcp.flush()).await.unwrap();
        assert_eq!(&t(join_handle).await.unwrap(), mux.name());

        trace_guard.defuse();
    }

    #[test]
    fn test_muxing() {
        let _ = tracing_subscriber::fmt().with_env_filter(EnvFilter::from_default_env()).with_test_writer().try_init();

        let _guard = amaru_pure_stage::register_data_deserializer::<MuxMessage>();
        let _guard = amaru_pure_stage::register_data_deserializer::<NonEmptyBytes>();
        let _guard = amaru_pure_stage::register_effect_deserializer::<SendEffect>();
        let _guard = amaru_pure_stage::register_effect_deserializer::<RecvEffect>();
        let _guard = amaru_pure_stage::register_data_deserializer::<State>();
        let _guard = amaru_pure_stage::register_data_deserializer::<Peer>();
        let _guard = amaru_pure_stage::register_data_deserializer::<(ConnectionId, StageRef<MuxMessage>, Role, Peer)>();
        let _guard = amaru_pure_stage::register_data_deserializer::<ReaderState>();

        let trace_buffer = TraceBuffer::new_shared(100, 1_000_000);
        let drop_guard = TraceBuffer::drop_guard(&trace_buffer);
        let mut network = SimulationBuilder::default().with_trace_buffer(trace_buffer);
        let mux = network.stage("mux", super::stage);
        let conn_id = ConnectionId::initial();
        let mux = network.wire_up(
            mux,
            State::new(
                conn_id,
                // sequence of registration is the sequence of round-robin
                &[(PROTO_TEST.erase(), 1024), (PROTO_N2N_BLOCK_FETCH.erase(), 0), (PROTO_HANDSHAKE.erase(), 1)],
                Role::Initiator,
                test_peer(),
            ),
        );

        let rt = tokio::runtime::Runtime::new().unwrap();
        let mut running = network.run(rt.handle());
        let running = &mut running;

        // set breakpoints to capture interactions with outside world
        running.breakpoint("send", |eff| matches!(eff, Effect::External { effect, .. } if effect.is::<SendEffect>()));
        running.breakpoint("recv", |eff| matches!(eff, Effect::External { effect, .. } if effect.is::<RecvEffect>()));
        running.breakpoint("spawn", |eff| matches!(eff, Effect::WireStage { .. }));

        // send a message to trigger creation of the writer and reader stages
        let chain_sync = StageRef::named_for_tests("chain_sync");
        running.enqueue_msg(
            &mux,
            [MuxMessage::Register {
                protocol: PROTO_TEST.erase(),
                frame: Frame::OneCborItem,
                handler: chain_sync.clone(),
                max_buffer: 1024,
            }],
        );
        running.run(Run::skip_wakeups()).assert_breakpoint("spawn");
        let writer = wire_child_name(running, mux.name(), &(conn_id, (*mux).clone(), Role::Initiator, test_peer()));
        running.run(Run::skip_wakeups()).assert_breakpoint("spawn");
        let reader = wire_child_name(
            running,
            mux.name(),
            &ReaderState::first(conn_id, (*mux).clone(), Role::Initiator, test_peer()),
        );

        {
            let mux_name = mux.name().clone();
            let writer = writer.clone();
            let reader = reader.clone();
            running.breakpoint(
                "mux",
                move |eff| matches!(eff, Effect::Send { from, to, .. } if from == &mux_name && to != &writer && to != &reader),
            );
        }

        running.run(Run::skip_wakeups()).assert_breakpoint("recv");
        {
            let hit = running.breakpoint_effect();
            let got = external::<RecvEffect>(hit.effect());
            assert_eq!(got, &RecvEffect::leading_edge(conn_id));
        }
        running.discard_breakpoint();
        running.run(Run::skip_wakeups()).assert_breakpoint("mux");
        {
            let hit = running.breakpoint_effect();
            let Effect::Send { to, msg, .. } = hit.effect() else {
                panic!("expected send, got {:?}", hit.effect());
            };
            assert_eq!(to, chain_sync.name());
            assert_eq!(
                msg.cast_ref::<HandlerMessage>().expect("HandlerMessage"),
                &HandlerMessage::Registered(PROTO_TEST.erase())
            );
        }
        running.interpret_breakpoint();
        running.enqueue_msg(&mux, [MuxMessage::WantNext(PROTO_TEST.erase())]);
        running.run(Run::skip_wakeups()).assert_busy([&reader]);

        // send a message towards the network
        let send_msg = |running: &mut SimulationRunning,
                        id: u64,
                        msg: u8,
                        len: usize,
                        proto_id: ProtocolId<Initiator>| {
            let bytes = vec![msg; len];
            let sent = StageRef::named_for_tests(&format!("sent_{id}"));
            running.enqueue_msg(
                &mux,
                [MuxMessage::Send(proto_id.erase(), Bytes::copy_from_slice(&bytes).try_into().unwrap(), sent.clone())],
            );
            sent
        };

        let assert_send = |running: &mut SimulationRunning, data: &[(usize, u8)], proto_id: ProtocolId<Initiator>| {
            running.run(Run::skip_wakeups()).assert_breakpoint("send");
            {
                let hit = running.breakpoint_effect();
                external::<SendEffect>(hit.effect()).assert_frame(conn_id, proto_id.erase(), data);
            }
        };
        let resume_send = |running: &mut SimulationRunning| {
            running.discard_breakpoint();
            running.complete_external(&writer, Ok::<(), SendError>(()));
        };
        let assert_and_resume_send =
            |running: &mut SimulationRunning, data: &[(usize, u8)], proto_id: ProtocolId<Initiator>| {
                assert_send(running, data, proto_id);
                resume_send(running);
            };
        let assert_respond = |running: &mut SimulationRunning, sent: &StageRef<Sent>| {
            running.run(Run::skip_wakeups()).assert_breakpoint("mux");
            {
                let hit = running.breakpoint_effect();
                let Effect::Send { to, msg, .. } = hit.effect() else {
                    panic!("expected send, got {:?}", hit.effect());
                };
                assert_eq!(to, sent.name());
                assert_eq!(msg.cast_ref::<Sent>().expect("Sent"), &Sent);
            }
            running.interpret_breakpoint();
        };

        // start write but don't let the writer finish yet
        let cr1 = send_msg(running, 101, 1, 1024, PROTO_TEST);
        assert_respond(running, &cr1);
        assert_send(running, &[(1024, 1)], PROTO_TEST);

        // put 1024 bytes into the proto buffer
        let cr2 = send_msg(running, 102, 2, 1024, PROTO_TEST);
        // put 10 bytes into the proto buffer
        let cr3 = send_msg(running, 103, 3, 10, PROTO_TEST);
        // the above are for checking correct responses via the CallRefs

        // fill segments for other two protocols
        let cr4 = send_msg(running, 104, 4, 66000, PROTO_HANDSHAKE);
        let cr5 = send_msg(running, 105, 5, 66000, PROTO_N2N_BLOCK_FETCH);

        resume_send(running);
        assert_and_resume_send(running, &[(65535, 5)], PROTO_N2N_BLOCK_FETCH);
        assert_and_resume_send(running, &[(65535, 4)], PROTO_HANDSHAKE);
        assert_respond(running, &cr2);
        assert_respond(running, &cr3);
        assert_and_resume_send(running, &[(1024, 2), (10, 3)], PROTO_TEST);
        assert_respond(running, &cr5);
        assert_and_resume_send(running, &[(465, 5)], PROTO_N2N_BLOCK_FETCH);
        assert_respond(running, &cr4);
        assert_and_resume_send(running, &[(465, 4)], PROTO_HANDSHAKE);

        let recv_header = RecvEffect::leading_edge(conn_id);
        let mut segments = 0u32;
        let mut recv_msg =
            |running: &mut SimulationRunning, proto_id: ProtocolId<Responder>, bytes: &[u8], recv: &[&[u8]]| {
                let budget = if segments == 0 { SDU_TIMEOUT_HANDSHAKE } else { SDU_TIMEOUT_ESTABLISHED };
                segments += 1;
                let recv_header_rest = RecvEffect::assembly(conn_id, HEADER_REST, budget);
                let mut msg = Header::encode(proto_id, bytes, Timestamp::now()).into_inner();
                running.discard_breakpoint();
                running.complete_external(
                    &reader,
                    Ok::<NonEmptyBytes, ReceiveError>(msg.split_to(HEADER_LEADING_EDGE.get()).try_into().unwrap()),
                );
                running.run(Run::skip_wakeups()).assert_breakpoint("recv");
                {
                    let hit = running.breakpoint_effect();
                    assert_eq!(external::<RecvEffect>(hit.effect()), &recv_header_rest);
                }
                running.discard_breakpoint();
                running.complete_external(
                    &reader,
                    Ok::<NonEmptyBytes, ReceiveError>(msg.split_to(HEADER_REST.get()).try_into().unwrap()),
                );
                let msg = NonEmptyBytes::new(msg).unwrap();
                running.run(Run::skip_wakeups()).assert_breakpoint("recv");
                {
                    let hit = running.breakpoint_effect();
                    assert_eq!(external::<RecvEffect>(hit.effect()), &RecvEffect::assembly(conn_id, msg.len(), budget));
                }
                running.discard_breakpoint();
                running.complete_external(&reader, Ok::<NonEmptyBytes, ReceiveError>(msg));
                for recv in recv {
                    if recv.is_empty() {
                        running.run(Run::skip_wakeups()).assert_breakpoint("recv");
                        {
                            let hit = running.breakpoint_effect();
                            assert_eq!(external::<RecvEffect>(hit.effect()), &recv_header);
                        }
                        continue;
                    }
                    running.run(Run::skip_wakeups()).assert_breakpoint("mux");
                    {
                        let hit = running.breakpoint_effect();
                        let Effect::Send { to, msg, .. } = hit.effect() else {
                            panic!("expected send, got {:?}", hit.effect());
                        };
                        assert_eq!(to, chain_sync.name());
                        assert_eq!(
                            msg.cast_ref::<HandlerMessage>().expect("HandlerMessage"),
                            &HandlerMessage::FromNetwork(NonEmptyBytes::from_slice(recv).unwrap())
                        );
                    }
                    running.interpret_breakpoint();
                    running.enqueue_msg(&mux, [MuxMessage::WantNext(proto_id.initiator().erase())]);
                }
            };

        // The first segment has to be mini-protocol 0. One byte fits the handshake buffer.
        recv_msg(running, PROTO_HANDSHAKE.responder(), &[1], &[&[]]);

        // send CBOR 1 followed by incomplete CBOR; "recv" effect always happens second
        recv_msg(running, PROTO_TEST.responder(), &[1, 24], &[&[1], &[]]);
        // send CBOR 25 continuation followed by CBOR 3
        recv_msg(running, PROTO_TEST.responder(), &[25, 3], &[&[24, 25], &[], &[3]]);

        // test buffer size violation
        recv_msg(running, PROTO_HANDSHAKE.responder(), &[1, 2, 3], &[]);
        running.run(Run::skip_wakeups()).assert_terminated(mux.name());

        drop_guard.defuse();
    }

    fn with_buffered_mux(test: impl FnOnce(&mut SimulationRunning, &StageRef<MuxMessage>)) {
        let _ = tracing_subscriber::fmt().with_env_filter(EnvFilter::from_default_env()).with_test_writer().try_init();
        let _mux_msg = amaru_pure_stage::register_data_deserializer::<MuxMessage>();
        let _bytes = amaru_pure_stage::register_data_deserializer::<NonEmptyBytes>();
        let _handler_msg = amaru_pure_stage::register_data_deserializer::<HandlerMessage>();
        let _state = amaru_pure_stage::register_data_deserializer::<State>();
        let _peer = amaru_pure_stage::register_data_deserializer::<Peer>();
        let _reader_state =
            amaru_pure_stage::register_data_deserializer::<(ConnectionId, StageRef<MuxMessage>, Role, Peer)>();
        let _reader = amaru_pure_stage::register_data_deserializer::<ReaderState>();

        let mut network = SimulationBuilder::default();
        let mux = network.stage("mux", super::stage);
        let conn_id = ConnectionId::initial();
        let mux =
            network.wire_up(mux, State::new(conn_id, &[(PROTO_TEST.erase(), 1024)], Role::Initiator, test_peer()));
        let rt = tokio::runtime::Runtime::new().unwrap();
        let mut running = network.run(rt.handle());
        running.breakpoint("recv", |eff| matches!(eff, Effect::External { effect, .. } if effect.is::<RecvEffect>()));
        let handler_name = StageRef::<HandlerMessage>::named_for_tests("handler").name().clone();
        running.breakpoint("to-handler", move |eff| matches!(eff, Effect::Send { to, .. } if to == &handler_name));
        test(&mut running, &mux);
    }

    fn assert_to_handler(running: &SimulationRunning, expected: &HandlerMessage) {
        let hit = running.breakpoint_effect();
        let Effect::Send { msg, .. } = hit.effect() else {
            panic!("expected send, got {:?}", hit.effect());
        };
        assert_eq!(msg.cast_ref::<HandlerMessage>().expect("HandlerMessage"), expected);
    }

    /// Skip reader recv suspensions until the mux sends to the handler or stops.
    fn run_until_handler(running: &mut SimulationRunning) -> Blocked {
        for _ in 0..8 {
            let blocked = running.run(Run::skip_wakeups());
            if matches!(&blocked, Blocked::Breakpoint(name) if name.as_str() == "recv") {
                running.discard_breakpoint();
                continue;
            }
            return blocked;
        }
        panic!("mux made no progress");
    }

    #[test]
    fn buffered_protocol_holds_segment_until_register() {
        with_buffered_mux(|running, mux| {
            let payload = NonEmptyBytes::from_slice(&[0x18, 0x2a]).unwrap();
            // Wire id is the peer's view. `received` looks up the opposite, which is the buffered id.
            running.enqueue_msg(
                mux,
                [
                    MuxMessage::FromNetwork(Timestamp(1), PROTO_TEST.opposite().erase(), payload.clone()),
                    MuxMessage::Register {
                        protocol: PROTO_TEST.erase(),
                        frame: Frame::OneCborItem,
                        handler: StageRef::named_for_tests("handler"),
                        max_buffer: 1024,
                    },
                ],
            );

            assert!(matches!(run_until_handler(running), Blocked::Breakpoint(name) if name.as_str() == "to-handler"));
            assert_to_handler(running, &HandlerMessage::Registered(PROTO_TEST.erase()));
            running.interpret_breakpoint();

            running.enqueue_msg(mux, [MuxMessage::WantNext(PROTO_TEST.erase())]);
            assert!(matches!(run_until_handler(running), Blocked::Breakpoint(name) if name.as_str() == "to-handler"));
            assert_to_handler(running, &HandlerMessage::FromNetwork(payload));
        });
    }

    #[test]
    fn unbuffered_protocol_fails_the_connection() {
        with_buffered_mux(|running, mux| {
            let payload = NonEmptyBytes::from_slice(&[0x01]).unwrap();
            // Opposite of this wire id is block-fetch responder, which was not buffered.
            running.enqueue_msg(mux, [MuxMessage::FromNetwork(Timestamp(1), PROTO_N2N_BLOCK_FETCH.erase(), payload)]);
            run_until_handler(running).assert_terminated("mux");
        });
    }

    #[test]
    fn test_sdu_timeout_after_leading_edge() {
        let _guard = amaru_pure_stage::register_data_deserializer::<MuxMessage>();
        let _guard = amaru_pure_stage::register_effect_deserializer::<RecvEffect>();
        let _guard = amaru_pure_stage::register_data_deserializer::<State>();
        let _guard = amaru_pure_stage::register_data_deserializer::<Peer>();
        let _guard = amaru_pure_stage::register_data_deserializer::<(ConnectionId, StageRef<MuxMessage>, Role, Peer)>();
        let _guard = amaru_pure_stage::register_data_deserializer::<ReaderState>();

        let trace_buffer = TraceBuffer::new_shared(100, 1_000_000);
        let drop_guard = TraceBuffer::drop_guard(&trace_buffer);
        let mut network = SimulationBuilder::default().with_trace_buffer(trace_buffer);
        let mux = network.stage("mux", super::stage);
        let conn_id = ConnectionId::initial();
        let mux =
            network.wire_up(mux, State::new(conn_id, &[(PROTO_TEST.erase(), 1024)], Role::Initiator, test_peer()));

        let rt = tokio::runtime::Runtime::new().unwrap();
        let mut running = network.run(rt.handle());
        running.breakpoint("recv", |eff| matches!(eff, Effect::External { effect, .. } if effect.is::<RecvEffect>()));
        running.breakpoint("spawn", |eff| matches!(eff, Effect::WireStage { .. }));

        running.enqueue_msg(
            &mux,
            [MuxMessage::Register {
                protocol: PROTO_TEST.erase(),
                frame: Frame::OneCborItem,
                handler: StageRef::named_for_tests("handler"),
                max_buffer: 1024,
            }],
        );
        running.run(Run::skip_wakeups()).assert_breakpoint("spawn");
        let _writer = wire_child_name(&running, mux.name(), &(conn_id, (*mux).clone(), Role::Initiator, test_peer()));
        running.run(Run::skip_wakeups()).assert_breakpoint("spawn");
        let reader = wire_child_name(
            &running,
            mux.name(),
            &ReaderState::first(conn_id, (*mux).clone(), Role::Initiator, test_peer()),
        );

        running.run(Run::skip_wakeups()).assert_breakpoint("recv");
        assert_eq!(external::<RecvEffect>(running.breakpoint_effect().effect()), &RecvEffect::leading_edge(conn_id));
        running.discard_breakpoint();
        running.complete_external(
            &reader,
            Ok::<NonEmptyBytes, ReceiveError>(Bytes::copy_from_slice(&[0]).try_into().unwrap()),
        );

        running.run(Run::skip_wakeups()).assert_breakpoint("recv");
        assert_eq!(
            external::<RecvEffect>(running.breakpoint_effect().effect()),
            &RecvEffect::assembly(conn_id, HEADER_REST, SDU_TIMEOUT_HANDSHAKE)
        );
        running.discard_breakpoint();
        running.complete_external(
            &reader,
            Err::<NonEmptyBytes, ReceiveError>(ReceiveError::sdu_timeout(conn_id, SDU_TIMEOUT_HANDSHAKE)),
        );
        running.run(Run::skip_wakeups()).assert_terminated(mux.name());
        drop_guard.defuse();
    }

    /// Drive a mux until its reader is waiting on the first `recv`.
    fn with_reader(role: Role, test: impl FnOnce(&mut SimulationRunning, Name, ConnectionId)) {
        let _guard = amaru_pure_stage::register_data_deserializer::<MuxMessage>();
        let _guard = amaru_pure_stage::register_effect_deserializer::<RecvEffect>();
        let _guard = amaru_pure_stage::register_data_deserializer::<State>();
        let _guard = amaru_pure_stage::register_data_deserializer::<Peer>();
        let _guard = amaru_pure_stage::register_data_deserializer::<(ConnectionId, StageRef<MuxMessage>, Role, Peer)>();
        let _guard = amaru_pure_stage::register_data_deserializer::<ReaderState>();

        let mut network = SimulationBuilder::default();
        let mux = network.stage("mux", super::stage);
        let conn_id = ConnectionId::initial();
        let mux = network.wire_up(
            mux,
            State::new(
                conn_id,
                &[(PROTO_TEST.erase(), 1024), (PROTO_HANDSHAKE.erase(), 64), (PROTO_HANDSHAKE.responder().erase(), 64)],
                role,
                test_peer(),
            ),
        );
        let rt = tokio::runtime::Runtime::new().unwrap();
        let mut running = network.run(rt.handle());
        running.breakpoint("recv", |eff| matches!(eff, Effect::External { effect, .. } if effect.is::<RecvEffect>()));
        running.breakpoint("spawn", |eff| matches!(eff, Effect::WireStage { .. }));
        running.enqueue_msg(
            &mux,
            [MuxMessage::Register {
                protocol: PROTO_TEST.erase(),
                frame: Frame::OneCborItem,
                handler: StageRef::named_for_tests("handler"),
                max_buffer: 1024,
            }],
        );
        running.run(Run::skip_wakeups()).assert_breakpoint("spawn");
        let _writer = wire_child_name(&running, mux.name(), &(conn_id, (*mux).clone(), role, test_peer()));
        running.run(Run::skip_wakeups()).assert_breakpoint("spawn");
        let reader =
            wire_child_name(&running, mux.name(), &ReaderState::first(conn_id, (*mux).clone(), role, test_peer()));
        test(&mut running, reader, conn_id);
    }

    /// Feed the 8-byte header and return any payload still to be read.
    fn complete_header(running: &mut SimulationRunning, reader: &Name, frame: NonEmptyBytes) -> Bytes {
        let mut msg = frame.into_inner();
        running.run(Run::skip_wakeups()).assert_breakpoint("recv");
        running.discard_breakpoint();
        running.complete_external(
            reader,
            Ok::<NonEmptyBytes, ReceiveError>(msg.split_to(HEADER_LEADING_EDGE.get()).try_into().unwrap()),
        );
        running.run(Run::skip_wakeups()).assert_breakpoint("recv");
        running.discard_breakpoint();
        running.complete_external(
            reader,
            Ok::<NonEmptyBytes, ReceiveError>(msg.split_to(HEADER_REST.get()).try_into().unwrap()),
        );
        msg
    }

    fn complete_segment(running: &mut SimulationRunning, reader: &Name, frame: NonEmptyBytes) {
        let msg = complete_header(running, reader, frame);
        if let Ok(payload) = NonEmptyBytes::new(msg) {
            running.run(Run::skip_wakeups()).assert_breakpoint("recv");
            running.discard_breakpoint();
            running.complete_external(reader, Ok::<NonEmptyBytes, ReceiveError>(payload));
        }
    }

    fn expect_reset(running: &mut SimulationRunning, reader: &Name, conn_id: ConnectionId) {
        running.breakpoint("reset", |eff| matches!(eff, Effect::External { effect, .. } if effect.is::<ResetEffect>()));
        running.run(Run::skip_wakeups()).assert_breakpoint("reset");
        assert_eq!(external::<ResetEffect>(running.breakpoint_effect().effect()).conn, conn_id);
        running.discard_breakpoint();
        running.complete_external(reader, Ok::<(), CloseError>(()));
        running.run(Run::skip_wakeups()).assert_terminated("mux");
    }

    #[test]
    fn second_segment_assembles_under_established_budget() {
        // A request (id 0) and a response (id 0x8000) are both mini-protocol 0.
        for opening in [
            Header::encode(PROTO_HANDSHAKE, [1u8], Timestamp(1)),
            Header::encode(PROTO_HANDSHAKE.responder(), [1u8], Timestamp(1)),
        ] {
            with_reader(Role::Initiator, |running, reader, conn_id| {
                complete_segment(running, &reader, opening);
                running.run(Run::skip_wakeups()).assert_breakpoint("recv");
                assert_eq!(
                    external::<RecvEffect>(running.breakpoint_effect().effect()),
                    &RecvEffect::leading_edge(conn_id)
                );
                running.discard_breakpoint();
                running.complete_external(
                    &reader,
                    Ok::<NonEmptyBytes, ReceiveError>(Bytes::copy_from_slice(&[0]).try_into().unwrap()),
                );
                running.run(Run::skip_wakeups()).assert_breakpoint("recv");
                assert_eq!(
                    external::<RecvEffect>(running.breakpoint_effect().effect()),
                    &RecvEffect::assembly(conn_id, HEADER_REST, SDU_TIMEOUT_ESTABLISHED)
                );
            });
        }
    }

    #[test]
    fn empty_segment_after_the_handshake_is_ignored() {
        with_reader(Role::Initiator, |running, reader, conn_id| {
            let opening = Header::encode(PROTO_HANDSHAKE.responder(), [1u8], Timestamp(1));
            complete_segment(running, &reader, opening);
            let empty = Header::encode(PROTO_TEST.responder(), Vec::<u8>::new(), Timestamp(1));
            complete_segment(running, &reader, empty);
            running.run(Run::skip_wakeups()).assert_breakpoint("recv");
            assert_eq!(
                external::<RecvEffect>(running.breakpoint_effect().effect()),
                &RecvEffect::leading_edge(conn_id)
            );
            running.discard_breakpoint();
            running.complete_external(
                &reader,
                Ok::<NonEmptyBytes, ReceiveError>(Bytes::copy_from_slice(&[0]).try_into().unwrap()),
            );
            running.run(Run::skip_wakeups()).assert_breakpoint("recv");
            assert_eq!(
                external::<RecvEffect>(running.breakpoint_effect().effect()),
                &RecvEffect::assembly(conn_id, HEADER_REST, SDU_TIMEOUT_ESTABLISHED)
            );
        });
    }

    #[test]
    fn empty_first_segment_resets_the_bearer() {
        with_reader(Role::Responder, |running, reader, conn_id| {
            let empty = Header::encode(PROTO_HANDSHAKE, Vec::<u8>::new(), Timestamp(1));
            complete_segment(running, &reader, empty);
            expect_reset(running, &reader, conn_id);
        });
    }

    #[test]
    fn first_segment_for_another_protocol_resets_the_bearer() {
        with_reader(Role::Initiator, |running, reader, conn_id| {
            let frame = Header::encode(PROTO_TEST.responder(), [1u8], Timestamp(1));
            let payload = complete_header(running, &reader, frame);
            assert!(!payload.is_empty(), "the bad segment's payload is left unread");
            expect_reset(running, &reader, conn_id);
        });
    }

    #[test]
    fn inbound_first_byte_times_out_at_five_seconds() {
        with_reader(Role::Responder, |running, reader, conn_id| {
            running.run(Run::skip_wakeups()).assert_breakpoint("recv");
            assert_eq!(
                external::<RecvEffect>(running.breakpoint_effect().effect()),
                &RecvEffect::leading_edge_within(conn_id, INBOUND_FIRST_BYTE_TIMEOUT)
            );
            running.discard_breakpoint();
            running.complete_external(
                &reader,
                Err::<NonEmptyBytes, ReceiveError>(ReceiveError::sdu_timeout(conn_id, INBOUND_FIRST_BYTE_TIMEOUT)),
            );
            running.run(Run::skip_wakeups()).assert_terminated("mux");
        });
    }

    trait AssertBytes {
        fn assert_frame(&self, conn: ConnectionId, proto_id: ProtocolId<Erased>, data: &[(usize, u8)]);
    }
    impl AssertBytes for SendEffect {
        fn assert_frame(&self, conn: ConnectionId, proto_id: ProtocolId<Erased>, data: &[(usize, u8)]) {
            assert_eq!(self.conn, conn);
            let mut header = self.data.slice(..HEADER_LEN.get());
            let header = Header::decode(&mut header).unwrap().unwrap();
            assert_eq!(header.proto_id, proto_id);
            assert_eq!(header.length.get() as usize, data.iter().map(|(len, _)| len).sum::<usize>());
            let mut bytes = self.data.slice(HEADER_LEN.get()..);
            for &(len, msg) in data {
                assert_eq!(&bytes.split_to(len), &vec![msg; len]);
            }
        }
    }

    #[tokio::test]
    async fn test_tokio() {
        let _guard = amaru_pure_stage::register_data_deserializer::<MuxMessage>();
        let _guard = amaru_pure_stage::register_data_deserializer::<NonEmptyBytes>();
        let _guard = amaru_pure_stage::register_effect_deserializer::<SendEffect>();
        let _guard = amaru_pure_stage::register_effect_deserializer::<RecvEffect>();
        let _guard = amaru_pure_stage::register_data_deserializer::<State>();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server_addr = listener.local_addr().unwrap();
        let server_task = tokio::spawn(async move { listener.accept().await.unwrap().0 });

        let network = TokioConnections::new(65536);
        let conn_id = t(network.connect(Peer::try_from(server_addr).unwrap(), Duration::from_secs(5))).await.unwrap();
        let mut tcp = t(server_task).await.unwrap();

        let trace_buffer = TraceBuffer::new_shared(1000, 1000000);
        let trace_guard = TraceBuffer::drop_guard(&trace_buffer);
        let mut graph = TokioBuilder::default().with_trace_buffer(trace_buffer);

        let mux = graph.stage("mux", super::stage);
        let mux = graph.wire_up(
            mux,
            State::new(conn_id, &[(PROTO_HANDSHAKE.erase(), 0), (PROTO_TEST.erase(), 0)], Role::Initiator, test_peer()),
        );

        let (output, mut rx) = graph.output::<HandlerMessage>("output", 10);
        let (sent, mut sent_rx) = graph.output::<Sent>("sent", 10);
        let input = graph.input(&mux);

        graph.resources().put::<ConnectionsResource>(Arc::new(network));

        let running = graph.run(Handle::current());

        input
            .send(MuxMessage::Send(PROTO_TEST.erase(), Bytes::copy_from_slice(&[1, 24, 33]).try_into().unwrap(), sent))
            .await
            .unwrap();
        let mut buf = [0u8; 11];
        assert_eq!(t(tcp.read_exact(&mut buf)).await.unwrap(), 11);
        t(sent_rx.next()).await.unwrap();
        // first four bytes are timestamp; proto ID is 257 (0x0101), length is 3
        assert_eq!(&buf[4..], [1, 1, 0, 3, 1, 24, 33]);

        input
            .send(MuxMessage::Register {
                protocol: PROTO_TEST.erase(),
                frame: Frame::OneCborItem,
                handler: output,
                max_buffer: 100,
            })
            .await
            .unwrap();
        assert_eq!(t(rx.next()).await.unwrap(), HandlerMessage::Registered(PROTO_TEST.erase()));

        input.send(MuxMessage::WantNext(PROTO_TEST.erase())).await.unwrap();

        // The first segment has to be a handshake. Limit 0 drops it.
        let handshake = Header::encode(PROTO_HANDSHAKE.responder(), [1u8], Timestamp(1));
        t(tcp.write_all(handshake.as_ref())).await.unwrap();

        // need to flip role bit before sending as responses
        buf[4] |= 0x80;

        t(tcp.write_all(&buf)).await.unwrap();
        t(tcp.flush()).await.unwrap();
        assert_eq!(t(rx.next()).await.unwrap(), HandlerMessage::FromNetwork(NonEmptyBytes::from_slice(&[1]).unwrap()));
        s(rx.next()).await;
        input.send(MuxMessage::WantNext(PROTO_TEST.erase())).await.unwrap();
        assert_eq!(
            t(rx.next()).await.unwrap(),
            HandlerMessage::FromNetwork(NonEmptyBytes::from_slice(&[24, 33]).unwrap())
        );

        // wrong protocol ID
        buf[5] += 1;
        t(tcp.write_all(&buf)).await.unwrap();
        t(tcp.flush()).await.unwrap();
        let report = t(running.join()).await.unwrap();
        assert_eq!(report.unexpected_exits, vec![mux.name().clone()]);

        trace_guard.defuse();
    }
}
