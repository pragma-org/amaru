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

//! Name resolution and the socket↔name mapping.
//!
//! [`ResolvePeerCandidate`] reads [`ResolverResource`], records the
//! alternatives in [`ResolutionsWriterResource`], and returns the first
//! address. A missing resolver, writer, or reader fails the effect.
//!
//! Reads are [`QueryAlternativesEffect`] and [`QueryCandidateNamesEffect`].
//! Both are synchronous: the snapshot is the effect response. A socket
//! candidate is its own alternative and does not consult the table.

use std::collections::BTreeSet;

use amaru_kernel::{Peer, PeerCandidate};
use amaru_ouroboros::{NON_SRV_PRIORITY, PeerResolutions, ResolutionsWriter, ResolverResource};
use amaru_pure_stage::{BoxFuture, DurationDist, ExternalEffectAPI, Resources, SendData};

use super::PeerSource;

/// Writer half of the peer-resolutions mapping.
pub struct ResolutionsWriterResource {
    writer: ResolutionsWriter,
}

/// Install the resolutions table in `resources`.
///
/// The reader is [`PeerResolutions`]. The writer is [`ResolutionsWriterResource`].
/// When a [`crate::performance::Performance`] worker owns a table, that table is installed once.
/// Otherwise a fresh table is installed, and a later call replaces both halves.
pub fn install_peer_resolutions(resources: &Resources) {
    let claim = {
        let Ok(performance) = resources.get::<crate::performance::ResourcePerformance>() else {
            install_private_resolutions(resources);
            return;
        };
        performance.claim_resolutions()
    };
    match claim {
        crate::performance::ResolutionsClaim::Shared { writer, reader } => {
            resources.put::<PeerResolutions>(reader);
            resources.put(ResolutionsWriterResource { writer });
        }
        #[cfg(test)]
        crate::performance::ResolutionsClaim::Private => install_private_resolutions(resources),
        crate::performance::ResolutionsClaim::Installed => {}
    }
}

fn install_private_resolutions(resources: &Resources) {
    let (writer, reader) = PeerResolutions::new();
    resources.put::<PeerResolutions>(reader);
    resources.put(ResolutionsWriterResource { writer });
}

/// Ordered alternatives copied out for one candidate.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AlternativesSnapshot {
    pub candidate: PeerCandidate,
    pub alternatives: Vec<(u16, Peer)>,
}

/// Candidates that currently resolve to one peer.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CandidateNamesSnapshot {
    pub peer: Peer,
    pub candidates: BTreeSet<PeerCandidate>,
}

/// Result of resolving a [`PeerCandidate`] to at most one [`Peer`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ResolvePeerCandidateResult {
    pub candidate: PeerCandidate,
    pub origin: PeerSource,
    pub peer: Option<Peer>,
}

/// Resolve a [`PeerCandidate`].
///
/// The ordered alternatives are recorded in [`ResolutionsWriterResource`].
/// `peer` is the first alternative, or `None` when the resolver returns none.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ResolvePeerCandidate {
    pub candidate: PeerCandidate,
    pub origin: PeerSource,
}

impl ResolvePeerCandidate {
    pub fn new(candidate: PeerCandidate, origin: PeerSource) -> Self {
        Self { candidate, origin }
    }
}

impl ExternalEffectAPI for ResolvePeerCandidate {
    type Response = ResolvePeerCandidateResult;
    const SIMULATED_DURATION: DurationDist =
        DurationDist::UntilResolved.ignore(crate::effect_timings::effects__resolve__ResolvePeerCandidate);

    fn run(self: Box<Self>, resources: Resources) -> BoxFuture<'static, Box<dyn SendData>> {
        self.wrap(|this| async move {
            let alternatives = lookup(&resources, &this.candidate).await;
            let peer = alternatives.first().map(|(_, peer)| *peer);
            record(&resources, this.candidate.clone(), alternatives);
            ResolvePeerCandidateResult { candidate: this.candidate, origin: this.origin, peer }
        })
    }
}

/// Synchronous read of one candidate's alternatives.
///
/// A socket is `(NON_SRV_PRIORITY, that socket)` and does not consult the
/// table.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct QueryAlternativesEffect {
    pub candidate: PeerCandidate,
}

impl QueryAlternativesEffect {
    pub fn new(candidate: PeerCandidate) -> Self {
        Self { candidate }
    }
}

impl ExternalEffectAPI for QueryAlternativesEffect {
    type Response = AlternativesSnapshot;

    fn run(self: Box<Self>, resources: Resources) -> BoxFuture<'static, Box<dyn SendData>> {
        let candidate = self.candidate.clone();
        let alternatives = if let Some(peer) = candidate.as_peer() {
            vec![(NON_SRV_PRIORITY, peer)]
        } else {
            #[expect(clippy::expect_used)]
            let table = resources.get::<PeerResolutions>().expect("QueryAlternativesEffect requires PeerResolutions");
            table.alternatives(&candidate)
        };
        self.wrap_sync(AlternativesSnapshot { candidate, alternatives })
    }
}

/// Synchronous read of the candidates that resolve to one peer.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct QueryCandidateNamesEffect {
    pub peer: Peer,
}

impl QueryCandidateNamesEffect {
    pub fn new(peer: Peer) -> Self {
        Self { peer }
    }
}

impl ExternalEffectAPI for QueryCandidateNamesEffect {
    type Response = CandidateNamesSnapshot;

    fn run(self: Box<Self>, resources: Resources) -> BoxFuture<'static, Box<dyn SendData>> {
        #[expect(clippy::expect_used)]
        let table = resources.get::<PeerResolutions>().expect("QueryCandidateNamesEffect requires PeerResolutions");
        let candidates = table.names_of(&self.peer);
        self.wrap_sync(CandidateNamesSnapshot { peer: self.peer, candidates })
    }
}

async fn lookup(resources: &Resources, candidate: &PeerCandidate) -> Vec<(u16, Peer)> {
    // Drop the resource-map guard before the lookup. Holding it across the
    // await would serialize every other resource.
    #[expect(clippy::expect_used)]
    let resolver =
        resources.get::<ResolverResource>().expect("ResolvePeerCandidate requires a ResolverResource").clone();
    resolver.resolve(candidate.clone()).await
}

fn record(resources: &Resources, candidate: PeerCandidate, alternatives: Vec<(u16, Peer)>) {
    #[expect(clippy::expect_used)]
    let installed = resources
        .get::<ResolutionsWriterResource>()
        .expect("ResolvePeerCandidate requires a ResolutionsWriterResource");
    installed.writer.record(candidate, alternatives);
}

#[cfg(test)]
mod tests {
    use std::{
        collections::{BTreeMap, BTreeSet, VecDeque},
        sync::Arc,
    };

    use amaru_kernel::{DnsName, Peer, PeerCandidate};
    use amaru_ouroboros::{PeerResolutions, Resolver, ResolverResource};
    use amaru_pure_stage::{
        BoxFuture, Effects, ExternalEffectAPI, Resources, StageGraph, StageResponse, register_data_deserializer,
        register_effect_deserializer,
        simulation::{Run, SimulationBuilder},
        trace_buffer::TraceEntry,
    };
    use parking_lot::Mutex;

    use super::{
        AlternativesSnapshot, CandidateNamesSnapshot, QueryAlternativesEffect, QueryCandidateNamesEffect,
        ResolvePeerCandidate, ResolvePeerCandidateResult, install_peer_resolutions,
    };
    use crate::performance::PeerSource;

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap()
    }

    fn host() -> PeerCandidate {
        PeerCandidate::host(DnsName::new("relay.example").unwrap(), 3001)
    }

    #[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    struct ProbeState {
        candidate: PeerCandidate,
        first: Peer,
        second: Peer,
    }

    fn drive<E>(rt: &tokio::runtime::Runtime, resources: &Resources, effect: E) -> E::Response
    where
        E: ExternalEffectAPI,
    {
        let sent = rt.block_on(ExternalEffectAPI::run(Box::new(effect), resources.clone()));
        *sent.cast::<E::Response>().unwrap()
    }

    struct Scripted {
        answers: Mutex<VecDeque<Vec<(u16, Peer)>>>,
        seen: Mutex<Vec<Vec<(u16, Peer)>>>,
        table: PeerResolutions,
    }

    impl Resolver for Scripted {
        fn resolve(&self, candidate: PeerCandidate) -> BoxFuture<'static, Vec<(u16, Peer)>> {
            self.seen.lock().push(self.table.alternatives(&candidate));
            let answer = self.answers.lock().pop_front().unwrap_or_default();
            Box::pin(async move { answer })
        }
    }

    #[test]
    fn write_finishes_before_the_effect_returns() {
        let rt = runtime();
        let resources = Resources::default();
        install_peer_resolutions(&resources);
        let table = resources.get::<PeerResolutions>().unwrap().clone();
        let candidate = host();
        let first = Peer::for_test(4001);
        let second = Peer::for_test(4002);
        let scripted = Arc::new(Scripted {
            answers: Mutex::new(VecDeque::from([vec![(10, second), (0, first)]])),
            seen: Mutex::new(Vec::new()),
            table: table.clone(),
        });
        let resolver: ResolverResource = scripted.clone();
        resources.put::<ResolverResource>(resolver);

        let result = drive::<ResolvePeerCandidate>(
            &rt,
            &resources,
            ResolvePeerCandidate::new(candidate.clone(), PeerSource::Static),
        );

        assert_eq!(result.peer, Some(second));
        assert_eq!(scripted.seen.lock().as_slice(), &[Vec::new()]);
        assert_eq!(table.alternatives(&candidate), vec![(10, second), (0, first)]);
        let snapshot =
            drive::<QueryAlternativesEffect>(&rt, &resources, QueryAlternativesEffect::new(candidate.clone()));
        assert_eq!(snapshot, AlternativesSnapshot { candidate, alternatives: vec![(10, second), (0, first)] });
        let names = drive::<QueryCandidateNamesEffect>(&rt, &resources, QueryCandidateNamesEffect::new(first));
        assert_eq!(names, CandidateNamesSnapshot { peer: first, candidates: BTreeSet::from([host()]) });
    }

    #[test]
    fn empty_resolution_keeps_the_previous_alternatives() {
        let rt = runtime();
        let resources = Resources::default();
        install_peer_resolutions(&resources);
        let table = resources.get::<PeerResolutions>().unwrap().clone();
        let candidate = host();
        let peer = Peer::for_test(4001);
        let scripted = Arc::new(Scripted {
            answers: Mutex::new(VecDeque::from([vec![(0, peer)], Vec::new()])),
            seen: Mutex::new(Vec::new()),
            table: table.clone(),
        });
        let resolver: ResolverResource = scripted.clone();
        resources.put::<ResolverResource>(resolver);

        let first = drive::<ResolvePeerCandidate>(
            &rt,
            &resources,
            ResolvePeerCandidate::new(candidate.clone(), PeerSource::Ledger),
        );
        let second = drive::<ResolvePeerCandidate>(
            &rt,
            &resources,
            ResolvePeerCandidate::new(candidate.clone(), PeerSource::Ledger),
        );

        assert_eq!(first.peer, Some(peer));
        assert_eq!(second.peer, None);
        assert_eq!(scripted.seen.lock().as_slice(), &[Vec::new(), vec![(0, peer)]]);
        assert_eq!(table.alternatives(&candidate), vec![(0, peer)]);
        assert_eq!(
            drive::<QueryAlternativesEffect>(&rt, &resources, QueryAlternativesEffect::new(candidate.clone())),
            AlternativesSnapshot { candidate, alternatives: vec![(0, peer)] }
        );
    }

    #[test]
    fn socket_candidate_is_its_own_alternative() {
        let rt = runtime();
        let resources = Resources::default();
        install_peer_resolutions(&resources);
        let peer = Peer::for_test(4001);
        let candidate = PeerCandidate::from(peer);

        let snapshot =
            drive::<QueryAlternativesEffect>(&rt, &resources, QueryAlternativesEffect::new(candidate.clone()));

        assert_eq!(snapshot.alternatives, vec![(amaru_ouroboros::NON_SRV_PRIORITY, peer)]);
        assert!(
            drive::<QueryCandidateNamesEffect>(&rt, &resources, QueryCandidateNamesEffect::new(peer))
                .candidates
                .is_empty()
        );
        assert!(resources.get::<PeerResolutions>().unwrap().alternatives(&candidate).is_empty());
    }

    #[test]
    #[should_panic(expected = "ResolvePeerCandidate requires a ResolutionsWriterResource")]
    fn missing_writer_fails_the_resolve_effect() {
        let rt = runtime();
        let resources = Resources::default();
        let candidate = host();
        let peer = Peer::for_test(4001);
        let mut alternatives = BTreeMap::new();
        alternatives.insert(candidate.clone(), vec![(0, peer)]);
        resources.put::<ResolverResource>(Arc::new(amaru_ouroboros::FakeResolver::new(alternatives)));

        drive::<ResolvePeerCandidate>(&rt, &resources, ResolvePeerCandidate::new(candidate, PeerSource::Shared));
    }

    #[test]
    #[should_panic(expected = "QueryAlternativesEffect requires PeerResolutions")]
    fn missing_reader_fails_a_name_query() {
        let rt = runtime();
        let resources = Resources::default();

        drive::<QueryAlternativesEffect>(&rt, &resources, QueryAlternativesEffect::new(host()));
    }

    #[test]
    fn the_worker_reads_the_table_the_resolve_effect_writes() {
        let rt = runtime();
        let resources = Resources::default();
        let performance = crate::performance::Performance::with_peer_sources(
            BTreeSet::new(),
            BTreeSet::new(),
            BTreeSet::new(),
            crate::performance::PeerMix::default(),
            Default::default(),
        );
        let reader = performance.peer_resolutions();
        let _join = performance.install(&resources);
        let candidate = host();
        let peer = Peer::for_test(4001);
        let mut alternatives = BTreeMap::new();
        alternatives.insert(candidate.clone(), vec![(0, peer)]);
        resources.put::<ResolverResource>(Arc::new(amaru_ouroboros::FakeResolver::new(alternatives)));

        let result = drive::<ResolvePeerCandidate>(
            &rt,
            &resources,
            ResolvePeerCandidate::new(candidate.clone(), PeerSource::Ledger),
        );

        assert_eq!(result.peer, Some(peer));
        assert_eq!(reader.alternatives(&candidate), vec![(0, peer)]);
        assert_eq!(resources.get::<PeerResolutions>().unwrap().alternatives(&candidate), vec![(0, peer)]);
        install_peer_resolutions(&resources);
        assert_eq!(reader.alternatives(&candidate), vec![(0, peer)]);
        assert_eq!(resources.get::<PeerResolutions>().unwrap().alternatives(&candidate), vec![(0, peer)]);
    }

    #[test]
    fn the_stage_reads_the_recorded_snapshot_from_the_trace() {
        let _guards = [
            register_effect_deserializer::<ResolvePeerCandidate>().boxed(),
            register_data_deserializer::<ResolvePeerCandidateResult>().boxed(),
            register_effect_deserializer::<QueryAlternativesEffect>().boxed(),
            register_data_deserializer::<AlternativesSnapshot>().boxed(),
            register_effect_deserializer::<QueryCandidateNamesEffect>().boxed(),
            register_data_deserializer::<CandidateNamesSnapshot>().boxed(),
        ];
        let rt = runtime();
        let candidate = host();
        let first = Peer::for_test(4001);
        let second = Peer::for_test(4002);
        let mut network = SimulationBuilder::default()
            .with_trace_buffer(amaru_pure_stage::trace_buffer::TraceBuffer::new_shared(100, 1_000_000))
            .with_epoch_clock();
        install_peer_resolutions(network.resources());
        let mut alternatives = BTreeMap::new();
        alternatives.insert(candidate.clone(), vec![(10, second), (0, first)]);
        network.resources().put::<ResolverResource>(Arc::new(amaru_ouroboros::FakeResolver::new(alternatives)));

        let probe = network.stage("probe", async |state: ProbeState, _: (), eff: Effects<()>| {
            let resolved = eff.external(ResolvePeerCandidate::new(state.candidate.clone(), PeerSource::Static)).await;
            let snapshot = eff.external(QueryAlternativesEffect::new(state.candidate.clone())).await;
            assert_eq!(resolved.peer, Some(state.second));
            assert_eq!(snapshot.alternatives, vec![(10, state.second), (0, state.first)]);
            eff.terminate().await
        });
        let probe = network.wire_up(probe, ProbeState { candidate: candidate.clone(), first, second });
        network.preload(&probe, [()]).unwrap();

        let mut running = network.run(rt.handle());
        running.run(Run::skip_and_resolve()).assert_terminated("probe");

        let entries = running.trace_buffer().lock().hydrate_without_timestamps();
        let mut resolved = None;
        let mut snapshot = None;
        for entry in entries {
            let TraceEntry::Resume { response: StageResponse::ExternalResponse(response), .. } = entry else {
                continue;
            };
            match response.try_cast::<ResolvePeerCandidateResult>() {
                Ok(value) => resolved = Some(*value),
                Err(response) => {
                    if let Ok(value) = response.try_cast::<AlternativesSnapshot>() {
                        snapshot = Some(*value);
                    }
                }
            }
        }
        assert_eq!(resolved.map(|result| result.peer), Some(Some(second)));
        assert_eq!(snapshot, Some(AlternativesSnapshot { candidate, alternatives: vec![(10, second), (0, first)] }));
    }
}
