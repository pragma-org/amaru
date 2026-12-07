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

//! Configured peers, outside the dynamic mix and the upstream cap.
//!
//! Each `--peer` address is dialled until an outbound bearer exists, or an inbound bearer has
//! negotiated full duplex. A one-way inbound keeps its socket and still gets an outbound dial.

use amaru_kernel::{Peer, PeerCandidate};
use amaru_ouroboros::ConnectionId;
use amaru_protocols::{connection::MiniProtocolUse, manager::ManagerMessage};
use amaru_pure_stage::{Effects, Instant};

use super::{OutboundIntent, PeerSelection, PeerSelectionMsg};
use crate::{effects::ResolvePeerCandidate, performance::PeerSource};

/// What one configured peer still needs this round.
pub(super) enum StaticStep {
    Wait,
    Resolve,
    Promote { peer: Peer, conn_id: ConnectionId },
    Dial { peer: Peer },
}

/// Facts [`static_step`] needs. Demotion deadlines are applied by the caller when promoting.
pub(super) struct StaticLook {
    pub needs_resolution: bool,
    pub pending_or_backoff: bool,
    /// The unresolved name is already in `dial_holdoff`.
    pub held: bool,
    pub suppressed: bool,
    pub outbound_dialing: bool,
    pub outbound_connected: Option<(ConnectionId, MiniProtocolUse)>,
    pub inbound: Option<(ConnectionId, bool, MiniProtocolUse)>,
    pub peer: Option<Peer>,
}

pub(super) fn static_step(look: &StaticLook) -> StaticStep {
    let Some(peer) = look.peer else {
        if look.needs_resolution && !look.pending_or_backoff && !look.held {
            return StaticStep::Resolve;
        }
        return StaticStep::Wait;
    };
    if look.outbound_dialing {
        return StaticStep::Wait;
    }
    if let Some((conn_id, wanted)) = look.outbound_connected {
        if wanted != MiniProtocolUse::Diffusion {
            return StaticStep::Promote { peer, conn_id };
        }
        // The outbound already covers the peer. A second duplex inbound is still raised, and
        // this arm does not dial.
        if let Some((conn_id, true, wanted)) = look.inbound
            && wanted != MiniProtocolUse::Diffusion
        {
            return StaticStep::Promote { peer, conn_id };
        }
        return StaticStep::Wait;
    }
    if let Some((conn_id, true, wanted)) = look.inbound {
        if wanted != MiniProtocolUse::Diffusion {
            return StaticStep::Promote { peer, conn_id };
        }
        return StaticStep::Wait;
    }
    if look.suppressed {
        return StaticStep::Wait;
    }
    StaticStep::Dial { peer }
}

impl PeerSelection {
    pub(super) fn is_static_peer(&self, peer: &Peer) -> bool {
        self.static_candidates.contains(&PeerCandidate::from(*peer))
            || self.resolved_static.values().any(|resolved| resolved == peer)
            || self.bound.iter().any(|(candidate, bound)| bound == peer && self.static_candidates.contains(candidate))
    }

    /// Record the socket a configured hostname resolved to.
    ///
    /// Returns the previous socket when it must be dropped: it changed, and the operator did not
    /// also list that socket in `--peer`.
    pub(super) fn replace_static_resolution(&mut self, candidate: &PeerCandidate, peer: Peer) -> Option<Peer> {
        if !candidate.needs_resolution() {
            return None;
        }
        if self.bound.get(candidate).is_some_and(|bound| *bound != peer) {
            self.bound.remove(candidate);
        }
        match self.resolved_static.insert(candidate.clone(), peer) {
            Some(previous) if previous != peer && !self.static_candidates.contains(&PeerCandidate::from(previous)) => {
                Some(previous)
            }
            _ => None,
        }
    }

    /// Drop a socket that a configured hostname no longer resolves to.
    pub(super) async fn retire_replaced_static(&mut self, peer: Peer, eff: &Effects<PeerSelectionMsg>) {
        self.dial_holdoff.remove(&PeerCandidate::from(peer));
        self.demoted_until.remove(&peer);
        self.unbind_peer(&peer);
        let inbound = self.inbound_peers.remove(&peer);
        let outbound = self.outbound_peers.remove(&peer);
        eff.send(&self.manager, ManagerMessage::ForgetStatic(peer)).await;
        if matches!(outbound, Some(OutboundIntent::Dialing { .. })) {
            eff.send(&self.manager, ManagerMessage::RemovePeer(peer)).await;
            return;
        }
        if let Some(bearer) = inbound {
            eff.send(&self.manager, ManagerMessage::Disconnect(peer, bearer.id)).await;
        }
        if let Some(OutboundIntent::Connected(bearer)) = outbound {
            eff.send(&self.manager, ManagerMessage::Disconnect(peer, bearer.id)).await;
        }
    }

    /// Dial or promote every configured peer that is not already covered.
    ///
    /// Promotions run before dials so a live duplex inbound is raised even when the send budget
    /// is then spent on new dials.
    pub(super) async fn ensure_static_peers(
        &mut self,
        now: Instant,
        eff: &Effects<PeerSelectionMsg>,
        budget: &mut super::SendBudget,
    ) {
        let candidates: Vec<PeerCandidate> = self.static_candidates.iter().cloned().collect();
        let mut dials = Vec::new();
        for candidate in candidates {
            let peer = candidate
                .as_peer()
                .or_else(|| self.resolved_static.get(&candidate).copied())
                .or_else(|| self.bound.get(&candidate).copied());
            let outbound = peer.and_then(|peer| self.outbound_peers.get(&peer));
            let (outbound_dialing, outbound_connected) = match outbound {
                Some(OutboundIntent::Dialing { .. }) => (true, None),
                Some(OutboundIntent::Connected(bearer)) => (false, Some((bearer.id, bearer.wanted))),
                None => (false, None),
            };
            let inbound = peer.and_then(|peer| {
                self.inbound_peers.get(&peer).map(|bearer| (bearer.id, bearer.full_duplex, bearer.wanted))
            });
            let step = static_step(&StaticLook {
                needs_resolution: candidate.needs_resolution(),
                pending_or_backoff: self.pending_resolve.contains(&candidate)
                    || self.resolve_backoff.get(&candidate).is_some_and(|until| *until > now),
                held: self.dial_holdoff.get(&candidate).is_some_and(|until| *until > now),
                suppressed: peer.is_some_and(|peer| self.suppress_until(peer, now).is_some()),
                outbound_dialing,
                outbound_connected,
                inbound,
                peer,
            });
            match step {
                StaticStep::Wait => {}
                StaticStep::Resolve => {
                    if self.pending_resolve.insert(candidate.clone()) {
                        eff.detach(
                            ResolvePeerCandidate::new(candidate, PeerSource::Static),
                            PeerSelectionMsg::Resolved,
                        )
                        .await;
                    }
                }
                StaticStep::Promote { peer, conn_id } => {
                    self.promote_to_diffusion(peer, conn_id, now, eff, budget).await;
                }
                StaticStep::Dial { peer } => dials.push((candidate, peer)),
            }
        }
        for (candidate, peer) in dials {
            if self.outbound_peers.contains_key(&peer) {
                continue;
            }
            if !self.start_dial(candidate, PeerSource::Static, peer, now, eff, budget).await {
                break;
            }
        }
    }

    /// Tell the manager this socket is a configured peer, so a later inbound stays durable.
    pub(super) async fn remember_static(&self, peer: Peer, eff: &Effects<PeerSelectionMsg>) {
        eff.send(&self.manager, ManagerMessage::RememberStatic(peer)).await;
    }
}
