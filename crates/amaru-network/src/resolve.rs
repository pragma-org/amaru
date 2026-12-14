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

//! System [`Resolver`] for [`PeerCandidate`].
//!
//! What each candidate resolves to, and in what order, is defined on
//! [`Resolver`](amaru_ouroboros::Resolver). This client loads the system DNS
//! configuration. A host name yields the first viable A/AAAA from
//! `tokio::net::lookup_host`. SRV lookup uses the hickory client and returns
//! every usable target. Duplicate addresses are dropped. The peer-selection
//! effect keeps the first alternative; probe uses the whole list.
//!
//! A missing or unreadable config fails construction. Lookup failures stay
//! per-candidate: the list is empty and the reason is logged.

use std::{
    collections::BTreeSet,
    fmt,
    net::{IpAddr, SocketAddr},
};

use amaru_kernel::{DnsName, Peer, PeerCandidate};
use amaru_observability::warn;
use amaru_ouroboros::{NON_SRV_PRIORITY, Resolver};
use amaru_pure_stage::BoxFuture;
use hickory_resolver::{
    TokioResolver,
    proto::rr::{RData, Record},
};

/// System DNS configuration could not be loaded (`/etc/resolv.conf` or the Windows registry).
#[derive(Debug)]
pub struct ResolverInitError {
    message: String,
}

impl fmt::Display for ResolverInitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "failed to load system DNS configuration: {}", self.message)
    }
}

impl std::error::Error for ResolverInitError {}

/// DNS client used by the node and by `amaru peer probe`.
///
/// Host lookup still goes through the operating system's resolver. SRV lookup
/// uses the hickory client built from the same system configuration.
pub struct SystemResolver {
    dns: TokioResolver,
}

impl SystemResolver {
    /// Load the system DNS configuration.
    ///
    /// The Tokio node does this at start, before opening stores, so a missing
    /// or unreadable resolver config aborts instead of starving later dials.
    pub fn from_system() -> Result<Self, ResolverInitError> {
        let builder =
            TokioResolver::builder_tokio().map_err(|error| ResolverInitError { message: error.to_string() })?;
        let dns = builder.build().map_err(|error| ResolverInitError { message: error.to_string() })?;
        Ok(Self { dns })
    }
}

impl Resolver for SystemResolver {
    fn resolve(&self, candidate: PeerCandidate) -> BoxFuture<'static, Vec<(u16, Peer)>> {
        let dns = self.dns.clone();
        Box::pin(async move { lookup(&dns, &candidate).await })
    }
}

async fn lookup(dns: &TokioResolver, candidate: &PeerCandidate) -> Vec<(u16, Peer)> {
    match candidate {
        PeerCandidate::Socket(peer) => vec![(NON_SRV_PRIORITY, *peer)],
        PeerCandidate::Host { host, port } => {
            resolve_host(host.as_str(), *port).await.into_iter().map(|peer| (NON_SRV_PRIORITY, peer)).collect()
        }
        PeerCandidate::Srv { name } => resolve_srv(dns, name).await,
    }
}

/// RFC 2782 SRV fields used for ordered resolution (no weighted sampling).
#[derive(Clone, Debug, PartialEq, Eq)]
struct SrvChoice {
    priority: u16,
    port: u16,
    target: String,
}

impl SrvChoice {
    fn is_usable(&self) -> bool {
        self.port != 0 && self.target != "." && !self.target.is_empty()
    }
}

fn srv_choice(record: &Record) -> Option<SrvChoice> {
    let RData::SRV(srv) = &record.data else {
        return None;
    };
    if srv.port == 0 || srv.target.is_root() {
        return None;
    }
    let target = srv.target.to_string();
    let target = target.trim_end_matches('.').to_string();
    let choice = SrvChoice { priority: srv.priority, port: srv.port, target };
    choice.is_usable().then_some(choice)
}

fn ordered_usable_srv(records: impl IntoIterator<Item = SrvChoice>) -> Vec<SrvChoice> {
    let mut records: Vec<_> = records.into_iter().filter(SrvChoice::is_usable).collect();
    records.sort_by_key(|r| r.priority);
    records
}

/// Look up CIP-0155 SRV records for `name`.
///
/// The query name is the one specified on [`Resolver`](amaru_ouroboros::Resolver).
/// Every usable target that resolves to a peer is returned, in that priority
/// order, with duplicate addresses dropped.
async fn resolve_srv(dns: &TokioResolver, name: &DnsName) -> Vec<(u16, Peer)> {
    let query = cardano_srv_name(name);
    let lookup = match dns.srv_lookup(query.as_str()).await {
        Ok(lookup) => lookup,
        Err(error) => {
            warn!(
                protocols::peer_selection::peer::RESOLVE_FAILED,
                candidate = query.as_str(),
                reason = error.to_string()
            );
            return Vec::new();
        }
    };
    let records = ordered_usable_srv(lookup.answers().iter().filter_map(srv_choice));
    let mut peers = Vec::new();
    let mut seen = BTreeSet::new();
    for record in records {
        if let Some(peer) = resolve_host(&record.target, record.port).await
            && seen.insert(peer)
        {
            peers.push((record.priority, peer));
        }
    }
    if peers.is_empty() {
        warn!(
            protocols::peer_selection::peer::RESOLVE_FAILED,
            candidate = query.as_str(),
            reason = "no viable SRV address"
        );
    }
    peers
}

async fn resolve_host(host: &str, port: u16) -> Option<Peer> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return first_viable_peer(std::iter::once(SocketAddr::new(ip, port)));
    }
    let lookup = format!("{host}:{port}");
    let addrs = match tokio::net::lookup_host(&lookup).await {
        Ok(addrs) => addrs,
        Err(error) => {
            warn!(
                protocols::peer_selection::peer::RESOLVE_FAILED,
                candidate = lookup.as_str(),
                reason = error.to_string()
            );
            return None;
        }
    };
    let peer = first_viable_peer(addrs);
    if peer.is_none() {
        warn!(
            protocols::peer_selection::peer::RESOLVE_FAILED,
            candidate = lookup.as_str(),
            reason = "no viable address"
        );
    }
    peer
}

/// CIP-0155 query name from [`Resolver`](amaru_ouroboros::Resolver).
fn cardano_srv_name(name: &DnsName) -> String {
    const PREFIX: &str = "_cardano._tcp.";
    let name = name.as_str();
    if name.len() >= PREFIX.len() && name[..PREFIX.len()].eq_ignore_ascii_case(PREFIX) {
        name.to_string()
    } else {
        format!("{PREFIX}{name}")
    }
}

fn first_viable_peer(addrs: impl IntoIterator<Item = SocketAddr>) -> Option<Peer> {
    for addr in addrs {
        match Peer::try_from(addr) {
            Ok(peer) => return Some(peer),
            Err(reason) => {
                warn!(
                    protocols::peer_selection::peer::ADDRESS_REJECTED,
                    address = addr.to_string(),
                    reason = reason.to_string()
                );
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use std::{
        future::Future,
        net::{Ipv4Addr, Ipv6Addr, SocketAddr},
        str::FromStr,
        task::{Context, Poll, Waker},
    };

    use super::*;

    fn v4(octet: u8, port: u16) -> SocketAddr {
        SocketAddr::from((Ipv4Addr::new(10, 0, 0, octet), port))
    }

    fn ready<T>(future: impl Future<Output = T>) -> T {
        let mut future = std::pin::pin!(future);
        match future.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(value) => value,
            Poll::Pending => panic!("socket resolution must not wait"),
        }
    }

    #[test]
    fn first_viable_peer_skips_rejected_then_takes_first_ok() {
        let mapped = SocketAddr::from((Ipv6Addr::from_str("::ffff:127.0.0.1").unwrap(), 3001));
        let ok = v4(1, 3001);
        let later = v4(2, 3001);
        assert_eq!(first_viable_peer([mapped, ok, later]), Some(Peer::try_from(ok).unwrap()));
    }

    #[test]
    fn first_viable_peer_none_when_all_rejected() {
        let mapped = SocketAddr::from((Ipv6Addr::from_str("::ffff:10.0.0.1").unwrap(), 3001));
        assert_eq!(first_viable_peer([mapped]), None);
    }

    #[test]
    fn from_system_returns_socket_candidates_unchanged() {
        let resolver = SystemResolver::from_system().expect("test hosts have a system DNS resolver");
        let _again = SystemResolver::from_system().expect("a second resolver loads the system config on its own");
        let peer = Peer::try_from(v4(1, 3001)).unwrap();
        assert_eq!(ready(resolver.resolve(PeerCandidate::socket(peer))), vec![(NON_SRV_PRIORITY, peer)]);
    }

    #[test]
    fn srv_query_adds_the_cardano_prefix() {
        let name = DnsName::new("example.com").unwrap();
        assert_eq!(cardano_srv_name(&name), "_cardano._tcp.example.com");
    }

    #[test]
    fn srv_query_keeps_a_name_that_already_has_the_prefix() {
        let prefixed = DnsName::new("_cardano._tcp.example.com").unwrap();
        assert_eq!(cardano_srv_name(&prefixed), "_cardano._tcp.example.com");
        let upper = DnsName::new("_CARDANO._TCP.example.com").unwrap();
        assert_eq!(cardano_srv_name(&upper), "_CARDANO._TCP.example.com");
    }

    #[test]
    fn srv_records_are_tried_in_priority_order_skipping_unavailable() {
        let records = ordered_usable_srv([
            SrvChoice { priority: 10, port: 3001, target: "b.example".into() },
            SrvChoice { priority: 0, port: 3001, target: "a.example".into() },
            SrvChoice { priority: 0, port: 0, target: "skip-port.example".into() },
            SrvChoice { priority: 5, port: 3001, target: ".".into() },
            SrvChoice { priority: 1, port: 3001, target: String::new() },
        ]);
        assert_eq!(records.iter().map(|r| r.target.as_str()).collect::<Vec<_>>(), vec!["a.example", "b.example"]);
    }
}
