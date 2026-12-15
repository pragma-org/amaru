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

//! Name resolution for a [`PeerCandidate`].

#[cfg(any(test, feature = "test-utils"))]
use std::collections::BTreeMap;
use std::sync::Arc;

use amaru_kernel::{Peer, PeerCandidate};

use crate::BoxFuture;

/// Priority of an address that did not come from an SRV record.
///
/// Socket and host results use this. SRV results use the record's priority.
/// Lower values are preferred, matching RFC 2782.
pub const NON_SRV_PRIORITY: u16 = 0;

/// Resolves a [`PeerCandidate`] to ordered dial alternatives.
///
/// Each item is `(priority, address)`. The vector is ordered with lower
/// priority first, so a caller that dials one address uses the first item.
pub trait Resolver: Send + Sync + 'static {
    fn resolve(&self, candidate: PeerCandidate) -> BoxFuture<'static, Vec<(u16, Peer)>>;
}

/// [`Resolver`] installed in a stage graph's resource map.
pub type ResolverResource = Arc<dyn Resolver>;

/// Deterministic [`Resolver`] whose answers are fixed at construction.
///
/// A [`PeerCandidate::Socket`] yields itself and ignores the map. Any other
/// candidate returns the stored alternatives in the stored order, or an empty
/// list when the name is absent.
#[cfg(any(test, feature = "test-utils"))]
#[derive(Clone, Debug, Default)]
pub struct FakeResolver {
    alternatives: BTreeMap<PeerCandidate, Vec<(u16, Peer)>>,
}

#[cfg(any(test, feature = "test-utils"))]
impl FakeResolver {
    /// `alternatives` is returned as stored for non-socket candidates.
    pub fn new(alternatives: BTreeMap<PeerCandidate, Vec<(u16, Peer)>>) -> Self {
        Self { alternatives }
    }
}

#[cfg(any(test, feature = "test-utils"))]
impl Resolver for FakeResolver {
    fn resolve(&self, candidate: PeerCandidate) -> BoxFuture<'static, Vec<(u16, Peer)>> {
        let result = match candidate {
            PeerCandidate::Socket(peer) => vec![(NON_SRV_PRIORITY, peer)],
            PeerCandidate::Host { .. } | PeerCandidate::Srv { .. } => {
                self.alternatives.get(&candidate).cloned().unwrap_or_default()
            }
        };
        Box::pin(std::future::ready(result))
    }
}

#[cfg(test)]
mod tests {
    use std::{
        collections::BTreeMap,
        task::{Context, Poll, Waker},
    };

    use amaru_kernel::DnsName;

    use super::*;

    fn peer(addr: &str) -> Peer {
        addr.parse().unwrap_or_else(|e| panic!("test peer {addr:?} must be a literal IP:port: {e}"))
    }

    fn host(name: &str) -> PeerCandidate {
        PeerCandidate::host(DnsName::new(name).unwrap(), 3001)
    }

    fn ready<T>(future: impl Future<Output = T>) -> T {
        let mut future = std::pin::pin!(future);
        match future.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(value) => value,
            Poll::Pending => panic!("fake resolver must answer immediately"),
        }
    }

    #[test]
    fn returns_stored_alternatives_in_the_stored_order() {
        let first = peer("10.0.0.2:3001");
        let second = peer("10.0.0.1:3001");
        let candidate = host("relay.example");
        let resolver = FakeResolver::new(BTreeMap::from([(candidate.clone(), vec![(10, first), (1, second)])]));

        assert_eq!(ready(resolver.resolve(candidate)), vec![(10, first), (1, second)]);
    }

    #[test]
    fn unknown_name_returns_no_addresses() {
        let resolver = FakeResolver::default();

        assert!(ready(resolver.resolve(host("missing.example"))).is_empty());
    }

    #[test]
    fn socket_yields_itself_even_when_the_map_says_otherwise() {
        let socket = peer("10.0.0.1:3001");
        let other = peer("10.0.0.2:3001");
        let candidate = PeerCandidate::socket(socket);
        let resolver = FakeResolver::new(BTreeMap::from([(candidate.clone(), vec![(4, other)])]));

        assert_eq!(ready(resolver.resolve(candidate)), vec![(NON_SRV_PRIORITY, socket)]);
    }
}
