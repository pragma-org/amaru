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

use amaru_kernel::{NetworkPoint, Peer, Point};
use amaru_observability::{CarriedHeader, Instrument, TraceContext, debug_span, info};
use amaru_ouroboros::{ConnectionId, RemoteProtocol};
use amaru_ouroboros_traits::{FindAncestorOnBestChainResult, NextBestChainHeader};
use amaru_pure_stage::{DeserializerGuards, Effects, StageRef, Void};
use anyhow::{Context, anyhow, ensure};

use crate::{
    chainsync::messages::{HeaderContent, Message},
    mux::MuxMessage,
    peer_tracking_effects::PeerTrack,
    protocol::{
        Inputs, Miniprotocol, Outcome, PROTO_N2N_CHAIN_SYNC, ProtocolState, Responder, StageState, miniprotocol,
        outcome,
    },
    store_effects::Store,
};

pub fn register_deserializers() -> DeserializerGuards {
    vec![
        amaru_pure_stage::register_data_deserializer::<ResponderMessage>().boxed(),
        amaru_pure_stage::register_data_deserializer::<(ResponderState, ChainSyncResponder)>().boxed(),
        amaru_pure_stage::register_data_deserializer::<ChainSyncResponder>().boxed(),
    ]
}

pub fn responder() -> Miniprotocol<ResponderState, ChainSyncResponder, Responder> {
    miniprotocol(PROTO_N2N_CHAIN_SYNC.responder())
}

#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum ResponderMessage {
    NewTip(Point, TraceContext<CarriedHeader>),
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ChainSyncResponder {
    upstream: Point,
    peer: Peer,
    pointer: Point,
    conn_id: ConnectionId,
    muxer: StageRef<MuxMessage>,
    /// Remote chainsync bit to record once the reply is on the mux. `Some(false)` is MsgDone.
    note_remote_active: Option<bool>,
    /// Connection stage that tracks inbound idleness. Absent in tests that do not run one.
    pub(crate) notify: Option<StageRef<crate::connection::ConnectionMessage>>,
}

impl ChainSyncResponder {
    pub fn new(
        upstream: Point,
        peer: Peer,
        conn_id: ConnectionId,
        muxer: StageRef<MuxMessage>,
    ) -> (ResponderState, Self) {
        (
            ResponderState::Idle { send_rollback: false },
            Self { upstream, peer, pointer: Point::Origin, conn_id, muxer, note_remote_active: None, notify: None },
        )
    }
}

impl StageState<ResponderState, Responder> for ChainSyncResponder {
    type LocalIn = ResponderMessage;

    async fn local(
        mut self,
        proto: &ResponderState,
        input: Self::LocalIn,
        eff: &Effects<Inputs<Self::LocalIn>>,
    ) -> anyhow::Result<(Option<ResponderAction>, Self)> {
        match input {
            ResponderMessage::NewTip(tip, trace_context) => {
                let span = debug_span!(
                    parent_context: &trace_context,
                    consensus::header::FORWARD,
                    tip,
                    peer = &self.peer,
                );
                self.upstream = tip;
                let action = next_header(*proto, &mut self.pointer, &Store::new(eff.clone()), self.upstream)
                    .instrument(span.into())
                    .await
                    .context("failed to get next header")?;
                Ok((action, self))
            }
        }
    }

    async fn network(
        mut self,
        proto: &ResponderState,
        input: ResponderResult,
        eff: &Effects<Inputs<Self::LocalIn>>,
    ) -> anyhow::Result<(Option<ResponderAction>, Self)> {
        let message_type = input.message_type().to_string();

        async move {
            match input {
                ResponderResult::FindIntersect(points) => {
                    let action = intersect(points, &Store::new(eff.clone()), self.upstream)
                        .await
                        .map_err(|error| anyhow!("failed to find intersection: {error:#}"))?;
                    if let ResponderAction::IntersectFound(point, _tip) = &action {
                        self.pointer = *point;
                    }
                    self.note_remote_active = Some(true);
                    Ok((Some(action), self))
                }
                ResponderResult::RequestNext => {
                    let action = next_header(*proto, &mut self.pointer, &Store::new(eff.clone()), self.upstream)
                        .await
                        .context("failed to get next header")?;
                    self.note_remote_active = Some(true);
                    Ok((action, self))
                }
                ResponderResult::Done => {
                    info!(protocols::chainsync::responder::STOPPED);
                    self.note_remote_active = Some(false);
                    Ok((None, self))
                }
            }
        }
        .instrument(debug_span!(protocols::chainsync::responder::CHAINSYNC_RESPONDER_STAGE, message_type).into())
        .await
    }

    fn muxer(&self) -> &StageRef<MuxMessage> {
        &self.muxer
    }

    async fn after_send(mut self, eff: &Effects<Inputs<Self::LocalIn>>) -> Self {
        if let Some(active) = self.note_remote_active.take() {
            let remote_use = PeerTrack::new(eff)
                .note_remote_protocol(self.peer, self.conn_id, RemoteProtocol::ChainSync, active)
                .await;
            crate::connection::notify_remote_use(eff, &self.notify, remote_use).await;
        }
        self
    }
}

async fn next_header(
    state: ResponderState,
    pointer: &mut Point,
    store: &Store,
    tip: Point,
) -> anyhow::Result<Option<ResponderAction>> {
    match state {
        ResponderState::CanAwait { send_rollback: true } => {
            return Ok(Some(ResponderAction::RollBackward(*pointer, tip)));
        }
        ResponderState::MustReply | ResponderState::CanAwait { .. } => {}
        ResponderState::Idle { .. } | ResponderState::Intersect | ResponderState::Done => {
            return Ok(None);
        }
    };
    if *pointer == tip {
        return Ok((matches!(state, ResponderState::CanAwait { .. })).then_some(ResponderAction::AwaitReply));
    }

    match store.next_best_chain_header(pointer).await? {
        NextBestChainHeader::NeedRollback => next_header_rollback(pointer, store, tip).await,
        NextBestChainHeader::AtTip => Ok(None),
        NextBestChainHeader::MissingHeader { point } => Err(anyhow!("missing header for point {point}")),
        NextBestChainHeader::RollForward { point, header } => {
            *pointer = point;
            Ok(Some(ResponderAction::RollForward(header, tip)))
        }
    }
}

/// Rollback when the client pointer is on a different fork from our best chain.
async fn next_header_rollback(
    pointer: &mut Point,
    store: &Store,
    tip: Point,
) -> anyhow::Result<Option<ResponderAction>> {
    match store.find_ancestor_on_best_chain(pointer.hash()).await? {
        FindAncestorOnBestChainResult::StartHeaderNotFound => Err(anyhow!("header not found {}", pointer.hash())),
        FindAncestorOnBestChainResult::NotFound => {
            Err(anyhow!("no overlap found between client pointer chain and stored best chain"))
        }
        FindAncestorOnBestChainResult::Found { fork_point, .. } => {
            *pointer = fork_point;
            Ok(Some(ResponderAction::RollBackward(fork_point, tip)))
        }
    }
}

async fn intersect(points: Vec<NetworkPoint>, store: &Store, tip: Point) -> anyhow::Result<ResponderAction> {
    Ok(match store.find_intersect_point(points).await? {
        Some(point) => ResponderAction::IntersectFound(point, tip),
        None => ResponderAction::IntersectNotFound(tip),
    })
}

#[derive(Debug, PartialEq, Eq)]
pub enum ResponderAction {
    IntersectFound(Point, Point),
    IntersectNotFound(Point),
    AwaitReply,
    RollForward(HeaderContent, Point),
    RollBackward(Point, Point),
}

#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum ResponderResult {
    FindIntersect(Vec<NetworkPoint>),
    RequestNext,
    Done,
}

impl ResponderResult {
    fn message_type(&self) -> &'static str {
        match self {
            ResponderResult::FindIntersect(_) => "FindIntersect",
            ResponderResult::RequestNext => "RequestNext",
            ResponderResult::Done => "Done",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, Ord, PartialOrd)]
pub enum ResponderState {
    Idle { send_rollback: bool },
    CanAwait { send_rollback: bool },
    MustReply,
    Intersect,
    Done,
}

impl ProtocolState<Responder> for ResponderState {
    type WireMsg = Message;
    type Action = ResponderAction;
    type Out = ResponderResult;
    type Error = Void;

    fn init(&self) -> anyhow::Result<(Outcome<Self::WireMsg, Self::Out, Self::Error>, Self)> {
        Ok((outcome().want_next(), *self))
    }

    fn network(&self, input: Self::WireMsg) -> anyhow::Result<(Outcome<Self::WireMsg, Self::Out, Self::Error>, Self)> {
        let _span = debug_span!(
            protocols::chainsync::responder::CHAINSYNC_RESPONDER_PROTOCOL,
            message_type = input.message_type().to_string()
        );
        let _guard = _span.enter();
        use ResponderState::*;

        Ok(match (self, input) {
            (Idle { .. }, Message::FindIntersect(points)) => {
                (outcome().result(ResponderResult::FindIntersect(points)), Intersect)
            }
            (Idle { send_rollback }, Message::RequestNext(1)) => {
                (outcome().result(ResponderResult::RequestNext), CanAwait { send_rollback: *send_rollback })
            }
            (Idle { .. }, Message::Done) => {
                (outcome().result(ResponderResult::Done).want_next(), Idle { send_rollback: false })
            }
            (this, input) => anyhow::bail!("invalid state: {:?} <- {:?}", this, input),
        })
    }

    fn local(&self, input: Self::Action) -> anyhow::Result<(Outcome<Self::WireMsg, Void, Self::Error>, Self)> {
        use ResponderState::*;

        Ok(match (self, input) {
            (Intersect, ResponderAction::IntersectFound(point, tip)) => (
                outcome().send(Message::IntersectFound(point.to_network_point(), tip)).want_next(),
                Idle { send_rollback: true },
            ),
            (Intersect, ResponderAction::IntersectNotFound(tip)) => {
                (outcome().send(Message::IntersectNotFound(tip)).want_next(), Idle { send_rollback: false })
            }
            (CanAwait { send_rollback }, ResponderAction::AwaitReply) => {
                ensure!(!*send_rollback, "cannot AwaitReply after intersect");
                (outcome().send(Message::AwaitReply), MustReply)
            }
            (CanAwait { send_rollback }, ResponderAction::RollForward(content, tip)) => {
                ensure!(!*send_rollback, "cannot RollForward after intersect");
                (outcome().send(Message::RollForward(content, tip)).want_next(), Idle { send_rollback: false })
            }
            (MustReply, ResponderAction::RollForward(content, tip)) => {
                (outcome().send(Message::RollForward(content, tip)).want_next(), Idle { send_rollback: false })
            }
            (CanAwait { .. } | MustReply, ResponderAction::RollBackward(point, tip)) => (
                outcome().send(Message::RollBackward(point.to_network_point(), tip)).want_next(),
                Idle { send_rollback: false },
            ),
            (this, input) => anyhow::bail!("invalid state: {:?} <- {:?}", this, input),
        })
    }
}

#[cfg(test)]
mod tests {
    use amaru_kernel::EraName;

    use super::*;
    use crate::protocol::ProtoSpec;

    #[expect(clippy::wildcard_enum_match_arm)]
    #[test]
    fn test_responder_protocol() {
        use Message::{
            AwaitReply, FindIntersect, IntersectFound, IntersectNotFound, RequestNext, RollBackward, RollForward,
        };
        use ResponderState::{CanAwait, Idle, Intersect, MustReply};

        // canonical states and messages
        let idle = |send_rollback: bool| Idle { send_rollback };
        let can_await = |send_rollback: bool| CanAwait { send_rollback };
        let find_intersect = || FindIntersect(vec![NetworkPoint::Origin]);
        let intersect_found = || IntersectFound(NetworkPoint::Origin, Point::Origin);
        let intersect_not_found = || IntersectNotFound(Point::Origin);
        let roll_forward = || RollForward(HeaderContent::with_bytes(vec![], EraName::Conway), Point::Origin);
        let roll_backward = || RollBackward(NetworkPoint::Origin, Point::Origin);

        let mut spec = ProtoSpec::default();
        spec.init(idle(false), find_intersect(), Intersect);
        spec.init(idle(true), find_intersect(), Intersect);
        spec.init(idle(false), RequestNext(1), can_await(false));
        spec.init(idle(true), RequestNext(1), can_await(true));
        spec.init(idle(false), Message::Done, idle(false));
        spec.init(idle(true), Message::Done, idle(false));
        spec.resp(Intersect, intersect_found(), idle(true));
        spec.resp(Intersect, intersect_not_found(), idle(false));
        spec.resp(can_await(false), AwaitReply, MustReply);
        spec.resp(can_await(false), roll_forward(), idle(false));
        spec.resp(can_await(false), roll_backward(), idle(false));
        spec.resp(can_await(true), roll_backward(), idle(false));
        spec.resp(MustReply, roll_forward(), idle(false));
        spec.resp(MustReply, roll_backward(), idle(false));

        spec.check(idle(false), |msg| match msg {
            AwaitReply => Some(ResponderAction::AwaitReply),
            RollForward(header_content, tip) => Some(ResponderAction::RollForward(header_content.clone(), *tip)),
            RollBackward(point, tip) => {
                assert_eq!(*point, NetworkPoint::Origin);
                Some(ResponderAction::RollBackward(Point::Origin, *tip))
            }
            IntersectFound(point, tip) => {
                assert_eq!(*point, NetworkPoint::Origin);
                Some(ResponderAction::IntersectFound(Point::Origin, *tip))
            }
            IntersectNotFound(tip) => Some(ResponderAction::IntersectNotFound(*tip)),
            _ => None,
        });

        // MsgDone restarts this responder in Idle. That does not refine the initiator
        // graph, where Done is terminal.
    }
}
