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

//! A projector of typestate graphs into the communication behaviour of the stage.
//!
//! Only send/receive/timeout actions are retained, collapsing states that only
//! differ in internal state. Two states cannot be collapsed if they have different
//! receive actions, and the send actions are merged by taking their union.
//! Timeouts are tracked per state: all paths into a state must set the timeout and
//! all paths out of a state must clear the timeout.
//!
//! A timeout occurring is considered a fatal event that kills the stage.

// These facilities are only to be used in tests, hence the panics
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};

use smallvec::{SmallVec, smallvec};

use super::graph::WithTau;
pub use super::graph::{Graph, Name};
use crate::{
    Label, Vertex,
    typestate::{EffectAst, StateName, TypeGraph, communication::CommunicationProjection},
};

type Labels = SmallVec<[Label; 4]>;
type Steps = SmallVec<[Step; 4]>;
type Names = SmallVec<[&'static str; 4]>;
type Vertexes = SmallVec<[Vertex; 4]>;

/// One wire action. A repeat loops on the vertex where the action is reached.
#[derive(Clone, Copy)]
struct Step {
    label: Label,
    repeat: bool,
}

/// Build a graph by extracting all communication effects from the
/// typestate and making vertexes so that each labelled transition
/// is one action. State transitions without external communication
/// are noted as tau transitions, to be collapsed afterwards.
/// Since the typestate allows deterministically choosing different
/// paths from a state even when their first wire messages are the
/// same, the projection inserts a tau transition before the second
/// and later uses of that same label.
///
/// Restrictions:
/// - SendAny to a tracked target is rejected because it allows unsoundness
/// - parallel effect sequences can have only one sequence with communication
/// - Repeat can only contribute up to one communication effect in the loop
pub fn project(types: &TypeGraph, cfg: &CommunicationProjection) -> Graph<WithTau> {
    let mut graph = Graph::<WithTau>::new(types.initial);
    let mut todo = vec![types.initial];
    while let Some(name) = todo.pop() {
        let v = graph.named_vertex(name);
        let receives = types.receives.get(name).expect("state must exist");
        for (recv, ast) in receives {
            let from = if cfg.wire_messages.contains(recv) { graph.edge(v, Label::recv(recv), None) } else { v };

            // alternatives reach different next states
            for alt in &ast.alternatives {
                let mut vertex = from;

                // each alternative may permit independently ordered effects
                let mut has_wire = false;
                for par in &alt.parallel {
                    for (idx, step) in par.iter().flat_map(filter_effect(name, cfg)).enumerate() {
                        if idx == 0 && has_wire {
                            panic!("wire effects present in parallel branches at state {name}");
                        }
                        has_wire = true;
                        vertex = emit(&mut graph, vertex, step);
                    }
                }

                // A wire receive is already the communication step. Tau is only
                // for a silent input whose continuation has no wire effect.
                if !has_wire && !cfg.wire_messages.contains(recv) {
                    vertex = graph.tau(vertex, None);
                }
                finish(&mut graph, vertex, alt.next, &mut todo);
            }
        }
    }
    graph
}

/// Emit one wire action. A repeated label starts a tau-copy of `vertex` so the
/// new destination does not overwrite the earlier one.
fn emit(graph: &mut Graph<WithTau>, mut vertex: Vertex, step: Step) -> Vertex {
    if graph.has_label(vertex, step.label) {
        vertex = graph.tau(vertex, None);
    }
    if step.repeat {
        graph.edge(vertex, step.label, Some(vertex));
        vertex
    } else {
        graph.edge(vertex, step.label, None)
    }
}

/// Attach `next` to the vertex where the alternative ended.
///
/// A fresh vertex is named `next`. A vertex that is already a state continues
/// by tau, including a trailing wire star whose successor is a different state.
fn finish(graph: &mut Graph<WithTau>, vertex: Vertex, next: &'static str, todo: &mut Vec<&'static str>) {
    if graph.is_fresh(vertex) {
        if graph.add_name(vertex, next).is_none() {
            todo.push(next);
        }
        return;
    }
    if graph.vertex_named(next).is_none() {
        todo.push(next);
    }
    let dest = graph.named_vertex(next);
    if dest != vertex {
        graph.tau(vertex, Some(dest));
    }
}

fn filter_effect<'a>(name: &'static str, cfg: &'a CommunicationProjection) -> impl Fn(&EffectAst) -> Steps + 'a {
    fn f(name: &'static str, cfg: &CommunicationProjection, effect: &EffectAst) -> Steps {
        #[expect(clippy::wildcard_enum_match_arm)]
        match effect {
            EffectAst::Send { role, payload } if cfg.targets.contains(role) && cfg.wire_messages.contains(payload) => {
                smallvec![Step { label: Label::send(payload), repeat: false }]
            }
            EffectAst::Call { role, payload, response } => {
                let mut ret = smallvec![];
                if cfg.targets.contains(role) && cfg.wire_messages.contains(payload) {
                    ret.push(Step { label: Label::send(payload), repeat: false })
                }
                if cfg.wire_messages.contains(response) {
                    ret.push(Step { label: Label::recv(response), repeat: false })
                }
                ret
            }
            EffectAst::SendAny { role } if cfg.targets.contains(role) => {
                panic!("SendAny to tracked role {role} in state {name}")
            }
            EffectAst::Repeat(inner) => {
                let inner: Steps = inner.iter().flat_map(|e| f(name, cfg, e)).collect();
                if inner.len() > 1 {
                    panic!("Repeat contains more than one wire action in state {name}");
                }
                inner.into_iter().map(|step| Step { repeat: true, ..step }).collect()
            }
            _ => smallvec![],
        }
    }
    move |effect| f(name, cfg, effect)
}

/// Remove tau transitions by collapsing states.
/// The name of the resulting state is formed by joining state names with "|".
/// Transitions out of joined states are unified, recursively following links.
pub fn collapse_tau(graph: &mut Graph<WithTau>, internal: &BTreeSet<StateName>) -> usize {
    enum Member {
        Leader(Names),
        Other(Vertex),
    }
    impl Member {
        fn take_names(&mut self) -> Names {
            match self {
                Member::Leader(names) => std::mem::take(names),
                Member::Other(_) => smallvec![],
            }
        }
    }

    fn leader(groups: &BTreeMap<Vertex, Member>, v: Vertex) -> Vertex {
        if let Some(Member::Other(l)) = groups.get(&v) { *l } else { v }
    }
    fn retarget_members(groups: &mut BTreeMap<Vertex, Member>, old_leader: Vertex, new_leader: Vertex) {
        for member in groups.values_mut() {
            if let Member::Other(current) = member
                && *current == old_leader
            {
                *current = new_leader;
            }
        }
    }
    fn update_other_member(
        graph: &Graph<WithTau>,
        groups: &mut BTreeMap<Vertex, Member>,
        leader: Vertex,
        other: Vertex,
    ) -> Names {
        if leader == other {
            return smallvec![];
        }
        match groups.insert(other, Member::Other(leader)) {
            Some(Member::Leader(names)) => {
                retarget_members(groups, other, leader);
                names
            }
            Some(Member::Other(_)) => panic!("update_other_member must be called with leader vertex"),
            None if let Name::String(s) = graph.name(other) => s.clone(),
            None => smallvec![],
        }
    }

    let mut group_membership = BTreeMap::<Vertex, Member>::new();
    for (from, to) in graph.iter_tau() {
        let from_root = leader(&group_membership, from);
        let to_root = leader(&group_membership, to);
        let leader = from_root.min(to_root);
        let mut add_names: Names = smallvec![];
        add_names.extend(update_other_member(graph, &mut group_membership, leader, from_root));
        add_names.extend(update_other_member(graph, &mut group_membership, leader, to_root));
        match group_membership.entry(leader) {
            Entry::Vacant(vacant) => {
                vacant.insert(Member::Leader(add_names));
            }
            Entry::Occupied(occupied) => {
                let m = occupied.into_mut();
                let mut names = m.take_names();
                names.extend(add_names);
                *m = Member::Leader(names);
            }
        };
    }

    struct Group {
        name: Name,
        members: Vertexes,
    }
    impl Group {
        fn new(v: Vertex) -> Self {
            Self { name: Name::Vertex(v), members: smallvec![] }
        }
    }
    let mut groups = BTreeMap::<Vertex, Group>::new();
    for (&v, m) in &group_membership {
        match m {
            Member::Leader(names) => {
                let g = groups.entry(v).or_insert_with(|| Group::new(v));
                g.name.append(names);
                g.members.push(v);
            }
            Member::Other(vertex) => groups.entry(*vertex).or_insert_with(|| Group::new(*vertex)).members.push(v),
        }
    }

    fn resolve(redirect: &BTreeMap<Vertex, Vertex>, mut vertex: Vertex) -> Vertex {
        while let Some(&next) = redirect.get(&vertex) {
            vertex = next;
        }
        vertex
    }

    let mut new_tau = 0;
    let mut redirect = BTreeMap::<Vertex, Vertex>::new();
    for (vertex, mut group) in groups {
        group.members.sort();
        assert_eq!(vertex, group.members[0]);
        assert!(group.members.len() > 1, "non-group: {:?}", group.members);

        let mut receives = None;
        for v in group.members {
            // A marked internal state may join without matching receive actions:
            // the stage supplies its next input. Wire receives on that state are
            // still projected, so an injected wire message fails the spec check.
            if !internal_state(graph, v, internal) {
                let r = graph.receives(v).collect();
                match &receives {
                    None => receives = Some(r),
                    Some(expected) => assert_receives(graph, expected, v, r, vertex),
                }
            }
            if v == vertex {
                continue;
            }

            // form the union of the send actions within the group
            let transitions = graph.collapse(v, vertex);
            redirect.insert(v, vertex);
            for (label, old_dst) in transitions {
                let old_dst = resolve(&redirect, old_dst);
                let dst = graph.edge(vertex, label, Some(old_dst));
                if dst != old_dst {
                    graph.tau(dst, Some(old_dst));
                    new_tau += 1;
                }
            }
        }
    }
    new_tau
}

/// A marked state whose names are all internal. A joined name is internal only
/// when every part is internal, so a collapsed returnable state stays checked.
fn internal_state(graph: &Graph<WithTau>, v: Vertex, internal: &BTreeSet<StateName>) -> bool {
    match graph.name(v) {
        Name::String(names) => names.iter().all(|name| internal.contains(name)),
        Name::Vertex(_) => true,
    }
}

fn assert_receives(graph: &Graph<WithTau>, receives: &Labels, v: Vertex, r: Labels, vertex: Vertex) {
    assert_eq!(
        r,
        *receives,
        "receive actions in state {} do not match group leader {}:\n{:?}\n{:?}",
        graph.name(v),
        graph.name(vertex),
        r,
        *receives
    );
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::{
        session::Agency,
        typestate::{communication::CommunicationProjection, prelude::*},
    };

    define_role_tag!(Peer);
    define_role_tag!(Local);
    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Message { Ping, Pong, LocalMsg }
    }
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;

    make_states!(Live { Idle; Mid, Done, Await });
    on_receive!(Idle as IdleIn {
        Pong => { Idle }
        Go => {
            Send<Local, LocalMsg>,
            Call<Peer, Ping, Pong>,
            SendAny<Local>,
            Repeat<SetTimeout>,
            SetTimeout,
            ClearTimeout,
            Wait,
            Terminate,
            Clock,
            Schedule<Ping>
            => Mid
        }
    });
    on_receive!(Mid as MidIn {
        Go => { CancelSchedule, External<()>, Detach<()>, AddStage, Send<Peer, Ping> => Done }
    });
    on_receive!(Done as DoneIn {});
    on_receive!(Await as AwaitIn {});

    fn with_receives(mut spec: crate::Cfsm, messages: &[&'static str]) -> crate::Cfsm {
        for edges in spec.transitions.values_mut() {
            let flips: Vec<_> = edges
                .iter()
                .filter(|(label, _)| label.direction == crate::Direction::Send && messages.contains(&label.message))
                .map(|(label, dest)| (*label, *dest))
                .collect();
            for (label, dest) in flips {
                edges.remove(&label);
                edges.insert(crate::Label { direction: crate::Direction::Recv, message: label.message }, dest);
            }
        }
        spec
    }

    #[test]
    fn project_keeps_only_wire_communication() {
        let cfg = CommunicationProjection {
            wire_messages: BTreeSet::from(["Ping", "Pong"]),
            targets: BTreeSet::from(["Peer"]),
        };
        let graph = project(&Live::type_graph(), &cfg).without_tau();
        let spec = session_spec! {
            Message unused [LocalMsg];
            [*] --> Idle
            Idle --> Idle: Pong
            Idle --> Await: Ping
            Await --> Mid: Pong
            Mid --> Done: Ping
            note left of Idle: Initiator
            note left of Await: Initiator
            note left of Mid: Initiator
        };
        graph.assert_contiguous();
        graph.assert_structurally_eq(&with_receives(spec.project(Agency::Initiator), &["Pong"]));
    }
}
