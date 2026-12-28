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

//! External communication discipline: undirected session specs and the oriented
//! [`Cfsm`] seen by one participant.
//!
//! [`SessionSpec`] stores the network-spec table (who sends). [`SessionSpec::project`]
//! orients that table for one [`Agency`], including the timeouts of the role that waits.
//!
//! [`crate::typestate::communication::project_communication`] projects a typestate remainder
//! graph onto the same [`Cfsm`] shape.
//!
//! Typestate remainder *use* lives in [`crate::typestate`].

#![expect(clippy::panic)]

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::{Display, Formatter, Write as _},
    time::Duration,
};

use crate::typestate::StateName;

/// Who may send in a binary session (network-spec Client / Server).
#[derive(Debug, PartialEq, Eq, Clone, Copy, PartialOrd, Ord)]
pub enum Agency {
    Initiator,
    Responder,
}

/// Anonymous vertex in a projected CFSM. Names are not part of the automaton.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Vertex(u32);

impl Vertex {
    pub(crate) const fn from_index(index: u32) -> Self {
        Self(index)
    }
}

impl Display for Vertex {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(f, "v{}", self.0)
    }
}

/// Orientation of a projected label relative to the local role.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Direction {
    Send,
    Recv,
}

impl Direction {
    fn as_bang_query(self) -> char {
        match self {
            Direction::Send => '!',
            Direction::Recv => '?',
        }
    }
}

/// Oriented message on a [`Cfsm`] edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Label {
    pub direction: Direction,
    pub message: &'static str,
}

impl Label {
    pub(crate) fn send(message: &'static str) -> Self {
        Self { direction: Direction::Send, message }
    }

    pub(crate) fn recv(message: &'static str) -> Self {
        Self { direction: Direction::Recv, message }
    }
}

impl Display for Label {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}{}", self.direction.as_bang_query(), self.message)
    }
}

/// One vertex of a [`Cfsm`]: outgoing communication, an optional receiver timeout, and a diagnostic name.
///
/// The name is a [`String`] because tau collapse joins several state names at runtime.
#[derive(Debug, Clone)]
pub struct CfsmState {
    pub transitions: BTreeMap<Label, Vertex>,
    pub timeout: Option<Duration>,
    pub name: Option<String>,
}

impl PartialEq for CfsmState {
    fn eq(&self, other: &Self) -> bool {
        self.transitions == other.transitions && self.timeout == other.timeout
    }
}

impl Eq for CfsmState {}

impl CfsmState {
    fn named(name: Option<&str>) -> Self {
        Self { transitions: BTreeMap::new(), timeout: None, name: name.map(str::to_owned) }
    }
}

/// Oriented communication machine for one participant.
///
/// Vertex identities are arbitrary; comparison is structural (labels, destinations, timeouts).
/// State names are diagnostic only. Agency and terminals are implied by the edges.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cfsm {
    pub initial: Vertex,
    pub states: BTreeMap<Vertex, CfsmState>,
}

impl Cfsm {
    fn state(&self, vertex: Vertex) -> &CfsmState {
        self.states.get(&vertex).unwrap_or_else(|| panic!("missing vertex {vertex}"))
    }

    /// Panic unless the two machines are the same deterministic automaton.
    ///
    /// Edge labels, destinations, and state timeouts must match. State names are
    /// not compared. This is not language inclusion: an extra edge on either side
    /// fails, and two machines that differ only by a redundant state fail too.
    /// Unreachable states are ignored.
    #[track_caller]
    pub fn assert_structurally_eq(&self, other: &Cfsm) {
        if let Err(reason) = self.structural_eq(other) {
            panic!(
                "assert_structurally_eq mismatch: {reason}\nleft:\n{}\n\nright:\n{}",
                self.fmt_table(),
                other.fmt_table()
            );
        }
    }

    fn structural_eq(&self, other: &Cfsm) -> Result<(), String> {
        let mut fwd = BTreeMap::new();
        let mut rev = BTreeMap::new();
        let mut stack = vec![(self.initial, other.initial)];
        fwd.insert(self.initial, other.initial);
        rev.insert(other.initial, self.initial);
        let left = self.reachable();
        let right = other.reachable();
        while let Some((x, y)) = stack.pop() {
            let xn = self.fmt_vertex(x);
            let yn = other.fmt_vertex(y);
            let xt = self.state(x).timeout;
            let yt = other.state(y).timeout;
            if xt != yt {
                return Err(format!("{xn} timeout {xt:?} vs {yn} timeout {yt:?}"));
            }
            let xe = &self.state(x).transitions;
            let ye = &other.state(y).transitions;
            let xk: BTreeSet<_> = xe.keys().collect();
            let yk: BTreeSet<_> = ye.keys().collect();
            if xk != yk {
                return Err(format!("{xn} labels {xk:?} vs {yn} labels {yk:?}"));
            }
            for (lab, &xto) in xe {
                let yto = ye[lab];
                match (fwd.get(&xto), rev.get(&yto)) {
                    (None, None) => {
                        fwd.insert(xto, yto);
                        rev.insert(yto, xto);
                        stack.push((xto, yto));
                    }
                    (Some(&y2), Some(&x2)) if y2 == yto && x2 == xto => {}
                    _ => {
                        return Err(format!(
                            "{xn} --{lab}--> {} disagrees with {yn} --{lab}--> {}",
                            self.fmt_vertex(xto),
                            other.fmt_vertex(yto)
                        ));
                    }
                }
            }
        }
        if fwd.len() != left.len() || rev.len() != right.len() {
            return Err(format!("visited {}/{} vs {}/{}", fwd.len(), left.len(), rev.len(), right.len()));
        }
        Ok(())
    }

    fn reachable(&self) -> BTreeSet<Vertex> {
        let mut seen = BTreeSet::new();
        let mut stack = vec![self.initial];
        while let Some(s) = stack.pop() {
            if !seen.insert(s) {
                continue;
            }
            if let Some(state) = self.states.get(&s) {
                stack.extend(state.transitions.values().copied());
            }
        }
        seen
    }

    /// `None` when every vertex that has an edge is reachable from [`Self::initial`].
    ///
    /// Edgeless vertices are ignored here. Callers that compare machines must
    /// not treat an unreachable edge as absent: that would make a wrong
    /// component compare equal.
    fn unreachable_edges(&self) -> Option<String> {
        let reach = self.reachable();
        let bad: Vec<String> = self
            .states
            .iter()
            .filter(|(v, state)| !state.transitions.is_empty() && !reach.contains(v))
            .map(|(v, _)| self.fmt_vertex(*v))
            .collect();
        if bad.is_empty() { None } else { Some(format!("unreachable edges at {bad:?}")) }
    }

    fn fmt_vertex(&self, v: Vertex) -> String {
        self.states.get(&v).and_then(|state| state.name.clone()).unwrap_or_else(|| v.to_string())
    }

    fn fmt_table(&self) -> String {
        let mut s = String::new();
        let _ = writeln!(s, "initial: {}", self.fmt_vertex(self.initial));
        for (vertex, state) in &self.states {
            let _ = writeln!(s, "{} timeout={:?}", self.fmt_vertex(*vertex), state.timeout);
            for (label, to) in &state.transitions {
                let _ = writeln!(s, "  {label} -> {}", self.fmt_vertex(*to));
            }
        }
        s
    }
}

/// Undirected binary session: exclusive agency, labeled edges, optional timeouts.
///
/// The start state is [`start`](Self::start) if called, otherwise the `from` of
/// the first [`init`](Self::init) / [`resp`](Self::resp) / [`sim_open`](Self::sim_open).
/// Later builder calls do not change it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SessionSpec {
    pub(crate) transitions: BTreeMap<StateName, PerState>,
    /// Receiver's bound. Absence = no timer.
    timeout: BTreeMap<StateName, Duration>,
    /// Start state: `from` of the first `init` / `resp` / `sim_open` (not an explicit constructor).
    initial: Option<StateName>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PerState {
    pub(crate) agency: Agency,
    pub(crate) transitions: BTreeMap<&'static str, Edge>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Edge {
    pub(crate) to: StateName,
    pub(crate) sim_open: bool,
}

impl SessionSpec {
    /// Labels on undirected edges, in table order.
    pub fn edge_labels(&self) -> impl Iterator<Item = &'static str> {
        self.transitions.values().flat_map(|per| per.transitions.keys().copied())
    }

    /// Add a transition that the initiator sends.
    pub fn init(&mut self, from: StateName, msg: &'static str, to: StateName) {
        self.insert_edge(from, msg, to, Agency::Initiator, false);
    }

    /// Add a transition that the responder sends.
    pub fn resp(&mut self, from: StateName, msg: &'static str, to: StateName) {
        self.insert_edge(from, msg, to, Agency::Responder, false);
    }

    /// Simultaneous-open alias: Recv of `msg` for the waiting role, not mixed agency.
    pub fn sim_open(&mut self, from: StateName, msg: &'static str, to: StateName) {
        self.insert_edge(from, msg, to, Agency::Responder, true);
    }

    /// Set the start state. Used by [`session_spec!`](crate::session_spec) for `[*] --> S`.
    /// Later [`init`](Self::init) / [`resp`](Self::resp) / [`sim_open`](Self::sim_open)
    /// calls do not override it.
    pub fn start(&mut self, s: StateName) {
        self.initial = Some(s);
    }

    pub fn set_timeout(&mut self, state: StateName, d: Duration) {
        self.timeout.insert(state, d);
    }

    fn timeout(&self, state: &str) -> Option<Duration> {
        self.timeout.get(state).copied()
    }

    fn insert_edge(&mut self, from: StateName, msg: &'static str, to: StateName, agency: Agency, sim_open: bool) {
        if self.initial.is_none() {
            self.initial = Some(from);
        }
        let per = self.transitions.entry(from).or_insert_with(|| PerState::role(agency));
        if let Some(present) = per.insert(msg, agency, to, sim_open) {
            panic!("transition {from:?} -> {msg:?} -> {present:?} already defined when inserting {to:?}");
        }
    }

    /// Orient: from a state where `role == agency`, outgoing labels are Send; otherwise Recv.
    /// `sim_open` edges are Recv of the aliased message for the waiting role.
    ///
    /// Panics if a state mentioned in the table is not reachable from the start,
    /// or if this orientation would leave a state that still has outgoing edges
    /// unreachable (a `sim_open` edge is the only way in, and this role omits it).
    /// Those edges would otherwise disappear from the comparison.
    pub fn project(&self, role: Agency) -> Cfsm {
        let Some(initial) = self.initial else {
            panic!("SessionSpec::project on empty spec");
        };
        self.panic_if_undirected_unreachable(initial);
        let mut alloc = Alloc::default();
        let initial_v = alloc.named(initial);

        let mut states = BTreeMap::from([(initial_v, CfsmState::named(Some(initial)))]);

        for (from, per) in &self.transitions {
            let from_id = alloc.named(from);
            let mut edges = BTreeMap::new();
            for (msg, edge) in &per.transitions {
                let direction = if edge.sim_open {
                    if role == per.agency {
                        continue;
                    }
                    Direction::Recv
                } else if role == per.agency {
                    Direction::Send
                } else {
                    Direction::Recv
                };
                let to_id = alloc.named(edge.to);
                states.entry(to_id).or_insert_with(|| CfsmState::named(alloc.names.get(&to_id).copied()));
                edges.insert(Label { direction, message: msg }, to_id);
            }
            let mut state = CfsmState::named(alloc.names.get(&from_id).copied());
            if !edges.is_empty() {
                state.transitions = edges;
                // A timeout belongs to the role that waits in that state.
                if role != per.agency {
                    state.timeout = self.timeout(from);
                }
            }
            states.insert(from_id, state);
        }

        let cfsm = Cfsm { initial: initial_v, states };
        if let Some(reason) = cfsm.unreachable_edges() {
            panic!("SessionSpec::project: {reason} (outgoing edges not reachable from the start)");
        }
        cfsm
    }

    /// Every state that appears as a source or a target can be reached from `initial`
    /// by following edges in either direction. `sim_open` counts: the undirected
    /// table is the diagram, before a role omits that edge.
    fn panic_if_undirected_unreachable(&self, initial: StateName) {
        let mut seen = BTreeSet::new();
        let mut stack = vec![initial];
        while let Some(state) = stack.pop() {
            if !seen.insert(state) {
                continue;
            }
            if let Some(per) = self.transitions.get(state) {
                stack.extend(per.transitions.values().map(|edge| edge.to));
            }
        }
        let mut mentioned = BTreeSet::new();
        for (from, per) in &self.transitions {
            mentioned.insert(*from);
            mentioned.extend(per.transitions.values().map(|edge| edge.to));
        }
        let unreachable: Vec<StateName> = mentioned.difference(&seen).copied().collect();
        if !unreachable.is_empty() {
            panic!("SessionSpec states not reachable from {initial}: {unreachable:?}");
        }
    }

    /// The mermaid notes are the agency of each state that has edges.
    ///
    /// A second note for the same state is rejected. A note that disagrees with
    /// the edges is rejected, including a `sim_open` state whose note does not
    /// say `Responder`. A state with edges and no note is rejected.
    pub fn assert_agency_notes(&self, notes: &[(&'static str, Agency)]) {
        let mut seen = BTreeSet::new();
        for &(state, noted) in notes {
            if !seen.insert(state) {
                panic!("session_spec!: duplicate note on {state}");
            }
            if let Some(per) = self.transitions.get(state)
                && per.agency != noted
            {
                panic!("session_spec!: note on {state} says {noted:?} but the edges are {:?}", per.agency);
            }
        }
        for state in self.transitions.keys() {
            if !seen.contains(state) {
                panic!("session_spec!: missing `note left of {state}: Initiator` or `Responder`");
            }
        }
    }
}

impl PerState {
    fn role(agency: Agency) -> Self {
        Self { agency, transitions: BTreeMap::new() }
    }

    fn insert(&mut self, msg: &'static str, agency: Agency, to: StateName, sim_open: bool) -> Option<Edge> {
        assert_eq!(self.agency, agency, "inserting {msg:?}@{agency:?} to {to:?}");
        self.transitions.insert(msg, Edge { to, sim_open })
    }
}

#[derive(Default)]
struct Alloc {
    next: u32,
    named: BTreeMap<StateName, Vertex>,
    names: BTreeMap<Vertex, StateName>,
}

impl Alloc {
    fn named(&mut self, name: StateName) -> Vertex {
        if let Some(&v) = self.named.get(name) {
            return v;
        }
        let v = Vertex(self.next);
        self.next += 1;
        self.named.insert(name, v);
        self.names.insert(v, name);
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edge_to(cfsm: &Cfsm, from: Vertex, msg: &str) -> Vertex {
        cfsm.states[&from]
            .transitions
            .iter()
            .find_map(|(label, to)| (label.message == msg).then_some(*to))
            .unwrap_or_else(|| panic!("no edge {msg} from {from}"))
    }

    fn table_37() -> SessionSpec {
        let mut spec = SessionSpec::default();
        spec.init("Idle", "RequestRange", "Busy");
        spec.init("Idle", "ClientDone", "Done");
        spec.resp("Busy", "NoBlocks", "Idle");
        spec.resp("Busy", "StartBatch", "Streaming");
        spec.resp("Streaming", "Block", "Streaming");
        spec.resp("Streaming", "BatchDone", "Idle");
        spec.set_timeout("Busy", Duration::from_secs(60));
        spec.set_timeout("Streaming", Duration::from_secs(60));
        spec
    }

    #[test]
    fn sim_open_is_recv_for_waiting_role_only() {
        let mut spec = SessionSpec::default();
        spec.init("Propose", "Propose", "Confirm");
        spec.sim_open("Confirm", "Propose", "Done");
        spec.resp("Confirm", "Accept", "Done");
        spec.resp("Confirm", "Refuse", "Done");
        spec.resp("Confirm", "QueryReply", "Done");

        let spec_i = spec.project(Agency::Initiator);
        let propose_i = spec_i.initial;
        let confirm_i = edge_to(&spec_i, propose_i, "Propose");
        let done_i = edge_to(&spec_i, confirm_i, "Propose");
        assert_eq!(edge_to(&spec_i, confirm_i, "Accept"), done_i);
        assert!(spec_i.states[&confirm_i].transitions.keys().all(|l| l.direction == Direction::Recv));

        let spec_r = spec.project(Agency::Responder);
        let propose_r = spec_r.initial;
        let confirm_r = edge_to(&spec_r, propose_r, "Propose");
        let done_r = edge_to(&spec_r, confirm_r, "Accept");
        assert_eq!(edge_to(&spec_r, confirm_r, "Refuse"), done_r);
        assert_eq!(edge_to(&spec_r, confirm_r, "QueryReply"), done_r);
        assert!(spec_r.states[&confirm_r].transitions.keys().all(|l| l.direction == Direction::Send));
        assert!(spec_r.states[&confirm_r].transitions.keys().all(|l| l.message != "Propose"));
        // Handshake is not dual(project(I)) == project(R): sim_open is Recv for
        // the waiting role and omitted for the agency holder.
    }

    #[test]
    fn spec_projection_table_uses_session_spec_names() {
        let dump = table_37().project(Agency::Initiator).fmt_table();
        assert!(dump.contains("Idle"), "{dump}");
        assert!(dump.contains("Busy"), "{dump}");
        assert!(dump.contains("Streaming"), "{dump}");
        assert!(!dump.contains("v0"), "{dump}");
        assert_eq!(
            dump,
            "initial: Idle
Idle timeout=None
  !ClientDone -> Done
  !RequestRange -> Busy
Busy timeout=Some(60s)
  ?NoBlocks -> Idle
  ?StartBatch -> Streaming
Streaming timeout=Some(60s)
  ?BatchDone -> Idle
  ?Block -> Streaming
Done timeout=None
"
        );
    }

    #[test]
    #[should_panic(expected = "not reachable from")]
    fn spec_orphan_state_is_rejected() {
        let mut spec = SessionSpec::default();
        spec.start("Idle");
        spec.init("Idle", "Hello", "Mid");
        spec.init("Orphan", "Hello", "Done");
        let _ = spec.project(Agency::Initiator);
    }

    #[test]
    #[should_panic(expected = "not reachable from")]
    fn spec_start_that_misses_the_diagram_is_rejected() {
        let mut spec = SessionSpec::default();
        spec.start("Done");
        spec.init("Idle", "Hello", "Mid");
        let _ = spec.project(Agency::Initiator);
    }

    #[test]
    fn sim_open_entry_is_visible_to_the_waiting_role() {
        let spec = sim_open_secret();
        let waiting = spec.project(Agency::Initiator);
        let mid = edge_to(&waiting, waiting.initial, "Hello");
        let secret = edge_to(&waiting, mid, "Hello");
        assert_ne!(secret, mid);
        let done = edge_to(&waiting, secret, "Accept");
        assert!(waiting.states[&done].transitions.is_empty());
    }

    #[test]
    #[should_panic(expected = "outgoing edges not reachable")]
    fn sim_open_cannot_be_the_only_way_into_a_state_that_sends() {
        let _ = sim_open_secret().project(Agency::Responder);
    }

    fn sim_open_secret() -> SessionSpec {
        let mut spec = SessionSpec::default();
        spec.init("Idle", "Hello", "Mid");
        spec.sim_open("Mid", "Hello", "Secret");
        spec.resp("Secret", "Accept", "Done");
        spec
    }

    #[test]
    fn structural_eq_ignores_state_names() {
        let mut named = SessionSpec::default();
        named.init("Idle", "Ping", "Done");
        let mut renamed = SessionSpec::default();
        renamed.init("Start", "Ping", "End");
        named.project(Agency::Initiator).assert_structurally_eq(&renamed.project(Agency::Initiator));
    }

    #[test]
    #[should_panic(expected = "labels")]
    fn structural_eq_rejects_an_extra_edge() {
        let mut slim = SessionSpec::default();
        slim.init("Idle", "Ping", "Done");
        let mut extra = SessionSpec::default();
        extra.init("Idle", "Ping", "Done");
        extra.init("Idle", "Pong", "Done");
        slim.project(Agency::Initiator).assert_structurally_eq(&extra.project(Agency::Initiator));
    }

    #[test]
    #[should_panic(expected = "labels")]
    fn structural_eq_rejects_a_direction_mismatch() {
        let mut send = SessionSpec::default();
        send.init("Idle", "Ping", "Done");
        let mut recv = SessionSpec::default();
        recv.resp("Idle", "Ping", "Done");
        send.project(Agency::Initiator).assert_structurally_eq(&recv.project(Agency::Initiator));
    }

    #[test]
    #[should_panic(expected = "labels")]
    fn structural_eq_rejects_a_redundant_intermediate_state() {
        let mut direct = SessionSpec::default();
        direct.init("Idle", "Ping", "Done");
        let mut via = SessionSpec::default();
        via.init("Idle", "Ping", "Mid");
        via.init("Mid", "Pong", "Done");
        direct.project(Agency::Initiator).assert_structurally_eq(&via.project(Agency::Initiator));
    }

    #[test]
    #[should_panic(expected = "disagrees")]
    fn structural_eq_rejects_a_crossed_destination() {
        let mut left = SessionSpec::default();
        left.init("Idle", "A", "X");
        left.init("Idle", "B", "Y");
        left.init("X", "C", "Y");
        left.init("Y", "C", "X");
        let mut right = SessionSpec::default();
        right.init("Idle", "A", "X");
        right.init("Idle", "B", "X");
        right.init("X", "C", "X");
        left.project(Agency::Initiator).assert_structurally_eq(&right.project(Agency::Initiator));
    }

    #[test]
    #[should_panic(expected = "timeout")]
    fn structural_eq_rejects_a_timeout_mismatch() {
        let mut timed = SessionSpec::default();
        timed.resp("Idle", "Ping", "Done");
        timed.set_timeout("Idle", Duration::from_secs(1));
        let mut untimed = SessionSpec::default();
        untimed.resp("Idle", "Ping", "Done");
        timed.project(Agency::Initiator).assert_structurally_eq(&untimed.project(Agency::Initiator));
    }

    #[test]
    fn sim_open_dest_is_omitted_on_agency_holder() {
        let mut spec = SessionSpec::default();
        spec.init("Idle", "RequestRange", "Busy");
        spec.sim_open("Busy", "ClientDone", "OnlyOpen");
        spec.resp("Busy", "StartBatch", "Streaming");

        assert_eq!(spec.initial, Some("Idle"));

        let holder = spec.project(Agency::Responder);
        let busy_h = edge_to(&holder, holder.initial, "RequestRange");
        assert!(holder.states[&busy_h].transitions.keys().all(|l| l.message != "ClientDone"));
        let streaming = edge_to(&holder, busy_h, "StartBatch");
        assert_ne!(streaming, busy_h);

        let waiting = spec.project(Agency::Initiator);
        let busy_w = edge_to(&waiting, waiting.initial, "RequestRange");
        let only_open = edge_to(&waiting, busy_w, "ClientDone");
        assert_ne!(only_open, busy_w);
        assert!(waiting.states.contains_key(&only_open));
    }
}

#[cfg(test)]
mod unused_messages {
    use std::collections::BTreeSet;

    use crate::typestate::prelude::*;

    make_states!(Live { Start; Wait, End });
    on_receive!(Start as StartIn {});
    on_receive!(Wait as WaitIn {});
    on_receive!(End as EndIn {});

    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Hs {
            Propose,
            Accept,
            QueryReply,
        }
    }

    #[test]
    fn unused_variant_is_not_an_edge() {
        let spec = crate::session_spec! {
            Hs unused [QueryReply];
            [*] --> Start
            Start --> Wait: Propose
            Wait --> End: Accept
            note left of Start: Initiator
            note left of Wait: Responder
        };
        let edges = spec.edge_labels().collect::<BTreeSet<_>>();
        assert_eq!(edges, BTreeSet::from(["Accept", "Propose"]));
    }

    #[test]
    #[should_panic(expected = "QueryReply is neither in the spec table nor listed unused")]
    fn omitted_unused_variant_is_rejected() {
        let _ = crate::session_spec! {
            Hs;
            [*] --> Start
            Start --> Wait: Propose
            Wait --> End: Accept
            note left of Start: Initiator
            note left of Wait: Responder
        };
    }

    #[test]
    #[should_panic(expected = "duplicate note on Wait")]
    fn duplicate_note_is_rejected() {
        let _ = crate::session_spec! {
            Hs unused [QueryReply];
            [*] --> Start
            Start --> Wait: Propose
            Wait --> End: Accept
            note left of Start: Initiator
            note left of Wait: Responder
            note right of Wait: Responder
        };
    }

    #[test]
    #[should_panic(expected = "note on Wait says Initiator but the edges are Responder")]
    fn sim_open_note_must_match_stored_agency() {
        let _ = crate::session_spec! {
            Hs unused [Accept, QueryReply];
            [*] --> Start
            Start --> Wait: Propose
            Wait --> End: Propose [sim_open]
            note left of Start: Initiator
            note left of Wait: Initiator
        };
    }

    #[test]
    #[should_panic(expected = "missing `note left of Wait: Initiator` or `Responder`")]
    fn sim_open_state_without_a_note_is_rejected() {
        let _ = crate::session_spec! {
            Hs unused [Accept, QueryReply];
            [*] --> Start
            Start --> Wait: Propose
            Wait --> End: Propose [sim_open]
            note left of Start: Initiator
        };
    }

    #[test]
    #[should_panic(expected = "Accept is both in the spec table and listed unused")]
    fn unused_variant_cannot_also_be_an_edge() {
        let _ = crate::session_spec! {
            Hs unused [Accept];
            [*] --> Start
            Start --> Wait: Propose
            Wait --> End: Accept
            note left of Start: Initiator
            note left of Wait: Responder
        };
    }
}
