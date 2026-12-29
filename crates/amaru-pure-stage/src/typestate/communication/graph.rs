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

#![expect(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use std::{
    any::TypeId,
    collections::{BTreeMap, BTreeSet},
    fmt,
    time::Duration,
};

use smallvec::{SmallVec, smallvec};

use crate::{Cfsm, Direction, Label, Vertex};

/// Timeout actions recorded on one edge.
///
/// A transition that leaves one timed state and enters another both cancels and
/// arms the same name, so the two sets are independent.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TimeoutMarks {
    armed: BTreeMap<TypeId, (&'static str, Duration)>,
    cancelled: BTreeMap<TypeId, &'static str>,
}

impl TimeoutMarks {
    pub fn is_empty(&self) -> bool {
        self.armed.is_empty() && self.cancelled.is_empty()
    }

    pub fn has_cancel(&self) -> bool {
        !self.cancelled.is_empty()
    }

    pub fn arm(&mut self, id: TypeId, name: &'static str, duration: Duration) {
        self.armed.insert(id, (name, duration));
    }

    pub fn cancel(&mut self, id: TypeId, name: &'static str) {
        self.cancelled.insert(id, name);
    }

    /// Drop an earlier arm of `id`. A later clear supersedes that set.
    pub fn disarm(&mut self, id: TypeId) {
        self.armed.remove(&id);
    }

    pub fn armed(&self) -> impl Iterator<Item = (TypeId, &'static str, Duration)> + '_ {
        self.armed.iter().map(|(id, (name, duration))| (*id, *name, *duration))
    }

    pub fn cancelled(&self) -> impl Iterator<Item = (TypeId, &'static str)> + '_ {
        self.cancelled.iter().map(|(id, name)| (*id, *name))
    }

    pub fn arms(&self, id: TypeId) -> bool {
        self.armed.contains_key(&id)
    }

    pub fn cancels(&self, id: TypeId) -> bool {
        self.cancelled.contains_key(&id)
    }

    pub fn duration(&self, id: TypeId) -> Option<Duration> {
        self.armed.get(&id).map(|(_, duration)| *duration)
    }

    /// Union timeout actions. A conflicting arm duration for the same name panics.
    pub fn merge(&mut self, other: &Self) {
        for (id, (name, duration)) in &other.armed {
            match self.armed.get(id) {
                Some((_, prev)) if prev != duration => {
                    panic!("timeout {name} is armed with conflicting durations {prev:?} and {duration:?}")
                }
                _ => {
                    self.armed.insert(*id, (*name, *duration));
                }
            }
        }
        self.cancelled.extend(other.cancelled.iter().map(|(id, name)| (*id, *name)));
    }

    pub fn cancels_only(&self) -> Self {
        Self { armed: BTreeMap::new(), cancelled: self.cancelled.clone() }
    }

    pub fn arms_only(&self) -> Self {
        Self { armed: self.armed.clone(), cancelled: BTreeMap::new() }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edge {
    pub to: Vertex,
    pub timeouts: TimeoutMarks,
}

/// Whether a [`Graph`] stores internal (“tau”) transitions.
///
/// [`WithTau`] keeps a set of tau targets on each state. [`WithoutTau`] stores
/// `()` and implements the tau steps as no-ops.
#[expect(unused_variables)]
pub trait Tau {
    type Edges: Default;

    fn assert_empty(edges: &Self::Edges) {}

    /// If `edges` contains `old`, replace it with `to` unless that is `me`.
    fn retarget(edges: &mut Self::Edges, old: Vertex, to: Vertex, me: Vertex) {}

    fn drop_self(edges: &mut Self::Edges, vertex: Vertex) {}

    fn absorb(into: &mut Self::Edges, removed: Self::Edges, skip: Vertex) {}

    fn tau_targets(edges: &Self::Edges) -> impl Iterator<Item = Vertex> + '_ {
        std::iter::empty()
    }
}

pub struct WithTau;
pub struct WithoutTau;

impl Tau for WithTau {
    type Edges = BTreeSet<Vertex>;

    fn assert_empty(edges: &Self::Edges) {
        assert!(edges.is_empty(), "vertex already has {} tau transitions", edges.len());
    }

    fn retarget(edges: &mut Self::Edges, old: Vertex, to: Vertex, me: Vertex) {
        if edges.remove(&old) && to != me {
            edges.insert(to);
        }
    }

    fn drop_self(edges: &mut Self::Edges, vertex: Vertex) {
        edges.remove(&vertex);
    }

    fn absorb(into: &mut Self::Edges, removed: Self::Edges, skip: Vertex) {
        into.extend(removed.into_iter().filter(|vertex| *vertex != skip));
    }

    fn tau_targets(edges: &Self::Edges) -> impl Iterator<Item = Vertex> + '_ {
        edges.iter().copied()
    }
}

impl Tau for WithoutTau {
    type Edges = ();
}

/// Invariants:
/// - `initial` is among the states and has a name
/// - every created Vertex has a unique id
/// - every name links to a vertex that has a state whose names include that name
/// - for every vertex that has `Name::String(names)` in its state, all contained `names` point back at that vertex
/// - every (tau) transition target vertex is part of the graph
///
/// (multiple names may link to the same state)
///
/// `T` records whether internal transition (“tau”) edges are stored.
pub struct Graph<T: Tau = WithoutTau> {
    initial: Vertex,
    states: BTreeMap<Vertex, State<T::Edges>>,
    names: BTreeMap<&'static str, Vertex>,
    next_idx: u32,
}

impl<T: Tau> Graph<T> {
    pub fn new(initial: &'static str) -> Self {
        let initial_str = initial;
        let name = Name::string(initial);
        let state = State { name, transitions: BTreeMap::new(), tau: T::Edges::default() };
        let initial = Vertex::from_index(0);
        let states = BTreeMap::from([(initial, state)]);
        let names = BTreeMap::from([(initial_str, initial)]);
        Self { initial, states, names, next_idx: 1 }
    }

    pub fn named_vertex(&mut self, name: &'static str) -> Vertex {
        if let Some(&v) = self.names.get(name) {
            v
        } else {
            let v = Vertex::from_index(self.next_idx);
            self.next_idx = self.next_idx.checked_add(1).expect("graph cannot have four billion vertexes");
            self.names.insert(name, v);
            let name = Name::string(name);
            self.states.insert(v, State { name, transitions: BTreeMap::new(), tau: T::Edges::default() });
            v
        }
    }

    pub fn anon_vertex(&mut self) -> Vertex {
        let v = Vertex::from_index(self.next_idx);
        self.next_idx = self.next_idx.checked_add(1).expect("graph cannot have four billion vertexes");
        let name = Name::Vertex(v);
        self.states.insert(v, State { name, transitions: BTreeMap::new(), tau: T::Edges::default() });
        v
    }

    /// Add the vertex to the name, absorbing the vertex if the name already existed and returning the vertex that had the name
    ///
    /// Panics if the vertex already has a name or transitions / tau.
    pub fn add_name(&mut self, vertex: Vertex, name: &'static str) -> Option<Vertex> {
        let v1 = self.states.get(&vertex).expect("vertex must exist");
        assert!(matches!(v1.name, Name::Vertex(_)), "vertex {vertex} already has name {}", v1.name);
        assert!(v1.transitions.is_empty(), "vertex {vertex} already has {} transitions", v1.transitions.len());
        T::assert_empty(&v1.tau);
        if let Some(v2) = self.names.get(name).copied() {
            assert!(vertex != v2, "vertex {vertex} already has name {name}");
            for (me, incoming) in self.states.iter_mut() {
                for edge in incoming.transitions.values_mut() {
                    if edge.to == vertex {
                        edge.to = v2;
                    }
                }
                T::retarget(&mut incoming.tau, vertex, v2, *me);
            }
            for target in self.names.values_mut() {
                if *target == vertex {
                    *target = v2;
                }
            }
            if self.initial == vertex {
                self.initial = v2;
            }
            self.states.remove(&vertex);
            // A tau from `v2` to the absorbed vertex is a self-loop now.
            T::drop_self(&mut self.states.get_mut(&v2).expect("named vertex must exist").tau, v2);
            Some(v2)
        } else {
            self.names.insert(name, vertex);
            self.states.get_mut(&vertex).unwrap().name = Name::string(name);
            None
        }
    }

    /// Ensure that the given edge is present and return its destination vertex.
    ///
    /// An existing edge keeps its destination. Its timeout actions must match `timeouts`.
    pub fn edge(&mut self, from: Vertex, label: Label, to: Option<Vertex>, timeouts: TimeoutMarks) -> Vertex {
        if let Some(edge) = self.states.get(&from).expect("src vertex must exist").transitions.get(&label) {
            let to = edge.to;
            assert_eq!(
                edge.timeouts, timeouts,
                "edge {label} from {} has conflicting timeout actions",
                self.states[&from].name
            );
            return to;
        }
        let to = to.unwrap_or_else(|| self.anon_vertex());
        assert!(self.states.contains_key(&to));
        self.states.get_mut(&from).unwrap().transitions.insert(label, Edge { to, timeouts });
        to
    }

    /// Write timeout actions onto an edge that projection has already created.
    pub fn set_timeouts(&mut self, from: Vertex, label: Label, timeouts: TimeoutMarks) {
        let Some(edge) = self.states.get_mut(&from).expect("src vertex must exist").transitions.get_mut(&label) else {
            panic!("edge {label} from {} must exist", self.fmt_vertex(from))
        };
        edge.timeouts = timeouts;
    }

    /// Removes `old` and attaches its incoming edges, tau edges, and names to `to`.
    ///
    /// A tau that now points at its own state is dropped. Returned transitions that
    /// pointed at `old` now point at `to`.
    pub fn collapse(&mut self, old: Vertex, to: Vertex) -> BTreeMap<Label, Edge> {
        assert!(self.states.contains_key(&to));
        assert!(old != to, "cannot collapse {old} into itself");
        let Some(mut ret) = self.states.remove(&old) else { return BTreeMap::new() };
        for v in self.names.values_mut().filter(|v| **v == old) {
            *v = to;
        }
        for (vertex, s) in self.states.iter_mut() {
            for edge in s.transitions.values_mut().filter(|edge| edge.to == old) {
                edge.to = to;
            }
            T::retarget(&mut s.tau, old, to, *vertex);
        }
        if self.initial == old {
            self.initial = to;
        }
        let to_state = self.states.get_mut(&to).expect("collapse target must exist");
        if let Name::String(names) = &ret.name {
            to_state.name.append(names.iter());
        }
        T::absorb(&mut to_state.tau, ret.tau, to);
        for edge in ret.transitions.values_mut() {
            if edge.to == old {
                edge.to = to;
            }
        }
        ret.transitions
    }

    pub fn receives(&self, v: Vertex) -> impl Iterator<Item = Label> + '_ {
        self.states[&v].transitions.keys().filter(|l| l.direction == Direction::Recv).copied()
    }

    pub fn name(&self, v: Vertex) -> &Name {
        &self.states[&v].name
    }

    pub(crate) fn initial_vertex(&self) -> Vertex {
        self.initial
    }

    pub fn vertex_named(&self, name: &str) -> Option<Vertex> {
        self.names.get(name).copied()
    }

    pub fn has_label(&self, v: Vertex, label: Label) -> bool {
        self.states[&v].transitions.contains_key(&label)
    }

    /// Panic unless every state is reachable from the initial vertex.
    #[track_caller]
    pub fn assert_contiguous(&self) {
        let reach = self.reachable();
        let bad: Vec<String> = self.states.keys().filter(|v| !reach.contains(v)).map(|v| self.fmt_vertex(*v)).collect();
        assert!(bad.is_empty(), "unreachable states: {bad:?}");
    }

    pub fn reachable(&self) -> BTreeSet<Vertex> {
        let mut seen = BTreeSet::new();
        let mut stack = vec![self.initial];
        while let Some(s) = stack.pop() {
            if !seen.insert(s) {
                continue;
            }
            if let Some(state) = self.states.get(&s) {
                stack.extend(state.transitions.values().map(|edge| edge.to));
                stack.extend(T::tau_targets(&state.tau));
            }
        }
        seen
    }

    fn fmt_vertex(&self, v: Vertex) -> String {
        self.states.get(&v).map(|state| state.name.to_string()).unwrap_or_else(|| v.to_string())
    }
}

impl Graph<WithTau> {
    /// An unnamed vertex with no labelled or tau edges, so [`add_name`](Graph::add_name) can take it.
    pub fn is_fresh(&self, v: Vertex) -> bool {
        let state = &self.states[&v];
        matches!(state.name, Name::Vertex(_)) && state.transitions.is_empty() && state.tau.is_empty()
    }

    pub fn tau(&mut self, from: Vertex, to: Option<Vertex>) -> Vertex {
        let to = to.unwrap_or_else(|| self.anon_vertex());
        assert!(self.states.contains_key(&to));
        assert_ne!(from, to);
        self.states.get_mut(&from).expect("vertex must exist").tau.insert(to);
        to
    }

    pub fn iter_tau(&self) -> impl Iterator<Item = (Vertex, Vertex)> + '_ {
        self.states.iter().flat_map(|(v, s)| s.tau.iter().map(|to| (*v, *to)))
    }

    /// Drop the tau sets after checking that every one of them is empty.
    pub fn without_tau(self) -> Graph<WithoutTau> {
        for state in self.states.values() {
            assert!(state.tau.is_empty(), "graph still has tau transitions");
        }
        Graph {
            initial: self.initial,
            states: self
                .states
                .into_iter()
                .map(|(vertex, state)| (vertex, State { name: state.name, transitions: state.transitions, tau: () }))
                .collect(),
            names: self.names,
            next_idx: self.next_idx,
        }
    }
}

impl Graph<WithoutTau> {
    pub(crate) fn outgoing(&self, v: Vertex) -> impl Iterator<Item = (Label, &Edge)> + '_ {
        self.states[&v].transitions.iter().map(|(label, edge)| (*label, edge))
    }

    pub(crate) fn vertices(&self) -> impl Iterator<Item = Vertex> + '_ {
        self.states.keys().copied()
    }

    /// Convert a tau-free graph into a [`Cfsm`], resolving timeout actions to a duration per state.
    pub fn into_cfsm(self) -> Cfsm {
        super::timeout::into_cfsm(self)
    }
}

struct State<E> {
    name: Name,
    transitions: BTreeMap<Label, Edge>,
    tau: E,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Name {
    String(SmallVec<[&'static str; 4]>),
    Vertex(Vertex),
}
impl fmt::Display for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Name::String(names) => {
                write!(f, "\"")?;
                for (idx, n) in names.iter().enumerate() {
                    if idx > 0 {
                        write!(f, "|")?
                    }
                    write!(f, "{n}")?;
                }
                write!(f, "\"")?;
            }
            Name::Vertex(vertex) => write!(f, "{}", vertex)?,
        }
        Ok(())
    }
}

impl Name {
    /// Diagnostic label for a [`Cfsm`](crate::Cfsm) state.
    pub(crate) fn diagnostic(&self) -> Option<String> {
        match self {
            Name::String(names) if !names.is_empty() => Some(names.join("|")),
            Name::String(_) | Name::Vertex(_) => None,
        }
    }

    fn string(s: &'static str) -> Self {
        Self::String(smallvec![s])
    }

    pub fn append<'a>(&mut self, other: impl IntoIterator<Item = &'a &'static str> + 'a) {
        let mut other = other.into_iter().copied();
        let Some(first) = other.next() else {
            return;
        };
        match self {
            Name::String(names) => names.push(first),
            Name::Vertex(_) => *self = Self::string(first),
        };
        let Self::String(names) = self else {
            return;
        };
        names.extend(other);
    }
}
