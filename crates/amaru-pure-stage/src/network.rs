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

//! Peer-visible projection of a typestate graph.
//!
//! Keep a [`Send`](crate::typestate::EffectAst::Send), a [`Call`](crate::typestate::EffectAst::Call),
//! or a mailbox input when its name is in [`NetworkProjection::wire_messages`]. Drop every other
//! effect. A `Call` contributes a send when its payload is a wire message, a receive when its
//! response is, or both. A mailbox input whose name is a wire message is a receive.
//!
//! The wire alphabet, local commands, and payloads sent to other roles must be disjoint.
//! A wire message addressed to a role outside [`NetworkProjection::targets`], or a mailbox input
//! that also sends that same wire message, is [`NetworkProjectError::OverlappingAlphabet`].
//!
//! A dropped transition that changes state joins the two states. Joined states must accept the
//! same incoming messages ([`NetworkProjectError::IncomingChanged`]); their sends are the union.
//!
//! WantNext and timeout checks stay on the existing projector.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::{Display, Formatter},
};

use crate::{
    session::{Agency, Cfsm, Direction, Label, Vertex},
    typestate::{EffectAst, InputName, RemainderAst, RoleName, StateName, TypeGraph},
};

/// Alphabet, send targets, and orientation for [`project_network`].
///
/// `role` is which side of the session this graph is. Sends belong to `role`;
/// receives belong to the other side.
///
/// `targets` are the roles a network send may be addressed to. A wire message sent
/// to any other role is [`NetworkProjectError::OverlappingAlphabet`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkProjection {
    pub role: Agency,
    pub wire_messages: BTreeSet<&'static str>,
    pub targets: BTreeSet<RoleName>,
}

/// Why a network projection failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetworkProjectError {
    ParallelWire {
        state: StateName,
        input: InputName,
    },
    /// The arms of one input are not a single receive or a set of sends.
    MixedArm {
        state: StateName,
        input: InputName,
    },
    /// `name` is used in more than one alphabet: the wire, a local command, or a payload to a non-target.
    OverlappingAlphabet {
        name: &'static str,
    },
    /// The same incoming message continues differently in two joined states.
    ReceiveShape {
        message: &'static str,
        left: StateName,
        right: StateName,
    },
    /// An internal edge joins states that disagree on which messages may arrive.
    IncomingChanged {
        left: StateName,
        right: StateName,
        left_messages: BTreeSet<&'static str>,
        right_messages: BTreeSet<&'static str>,
    },
    Nondeterministic {
        state: String,
        label: String,
    },
    MixedAgency {
        state: String,
    },
    Unreachable {
        state: String,
    },
    RepeatStarTooWide {
        state: StateName,
        input: InputName,
    },
    AmbiguousRepeat {
        state: String,
    },
    SequencedRepeat {
        state: String,
    },
    TrailingRepeat {
        state: String,
    },
    RepeatExitStays {
        state: String,
    },
}

impl Display for NetworkProjectError {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            NetworkProjectError::ParallelWire { state, input } => {
                write!(f, "parallel wire effects in {state} + {input}")
            }
            NetworkProjectError::MixedArm { state, input } => {
                write!(f, "input {input} at {state} is not one network event")
            }
            NetworkProjectError::OverlappingAlphabet { name } => {
                write!(f, "{name} is in more than one alphabet")
            }
            NetworkProjectError::ReceiveShape { message, left, right } => {
                write!(f, "receive {message} from {left} and {right} does not continue the same way")
            }
            NetworkProjectError::IncomingChanged { left, right, left_messages, right_messages } => {
                write!(
                    f,
                    "internal transition between {left} and {right} changes incoming messages from {left_messages:?} to {right_messages:?}"
                )
            }
            NetworkProjectError::Nondeterministic { state, label } => {
                write!(f, "nondeterministic {label} from {state}")
            }
            NetworkProjectError::MixedAgency { state } => write!(f, "mixed Send and Recv at {state}"),
            NetworkProjectError::Unreachable { state } => {
                write!(f, "state {state} has wire edges but is not reachable from the initial state")
            }
            NetworkProjectError::RepeatStarTooWide { state, input } => {
                write!(f, "repeat of more than one wire effect at {state} + {input}")
            }
            NetworkProjectError::AmbiguousRepeat { state } => {
                write!(f, "repeat wire label equals the suffix's first wire label at {state}")
            }
            NetworkProjectError::SequencedRepeat { state } => write!(f, "second wire repeat on {state}"),
            NetworkProjectError::TrailingRepeat { state } => {
                write!(f, "trailing wire repeat at {state} moves to a different state")
            }
            NetworkProjectError::RepeatExitStays { state } => {
                write!(f, "repeat at {state} is followed by a send that stays in the same state")
            }
        }
    }
}

impl std::error::Error for NetworkProjectError {}

#[derive(Clone, Copy)]
enum Step {
    Once { message: &'static str, recv: bool },
    Star { message: &'static str, recv: bool },
}

impl Step {
    fn message(self) -> &'static str {
        match self {
            Step::Once { message, .. } | Step::Star { message, .. } => message,
        }
    }

    fn edge(self) -> Label {
        if self.is_recv() { Label::recv(self.message()) } else { Label::send(self.message()) }
    }

    fn is_recv(self) -> bool {
        match self {
            Step::Once { recv, .. } | Step::Star { recv, .. } => recv,
        }
    }
}

#[derive(Clone)]
struct SendPath {
    steps: Vec<Step>,
    next: StateName,
}

#[derive(Clone)]
enum RecvCont {
    To(StateName),
    Then(Vec<SendPath>),
}

#[derive(Default)]
struct StateProj {
    recvs: BTreeMap<&'static str, RecvCont>,
    sends: Vec<SendPath>,
    eps: BTreeSet<StateName>,
}

struct Arm {
    steps: Vec<Step>,
    next: StateName,
}

enum InputClass {
    Recv(RecvCont),
    Local { sends: Vec<SendPath>, eps: BTreeSet<StateName> },
}

struct Merged {
    sends: Vec<SendPath>,
    recvs: BTreeMap<&'static str, RecvCont>,
}

struct Out {
    next_index: u32,
    states: BTreeSet<Vertex>,
    transitions: BTreeMap<Vertex, BTreeMap<Label, Vertex>>,
    names: BTreeMap<Vertex, StateName>,
    vertex_of: BTreeMap<StateName, Vertex>,
}

impl Out {
    fn fresh(&mut self) -> Vertex {
        let vertex = Vertex::from_index(self.next_index);
        self.next_index += 1;
        self.states.insert(vertex);
        vertex
    }

    fn label(&self, vertex: Vertex) -> String {
        match self.names.get(&vertex) {
            Some(name) => (*name).to_string(),
            None => vertex.to_string(),
        }
    }

    fn emit(&mut self, from: Vertex, label: Label, to: Vertex) -> Result<(), NetworkProjectError> {
        self.states.insert(from);
        self.states.insert(to);
        let edges = self.transitions.entry(from).or_default();
        if let Some(existing) = edges.get(&label)
            && existing != &to
        {
            return Err(NetworkProjectError::Nondeterministic { state: self.label(from), label: label.to_string() });
        }
        edges.insert(label, to);
        Ok(())
    }

    fn expand(&mut self, origin: Vertex, steps: &[Step], next: Vertex) -> Result<(), NetworkProjectError> {
        let mut state = origin;
        let mut repeated_at = None;
        for (i, step) in steps.iter().copied().enumerate() {
            match step {
                Step::Star { message, .. } => {
                    if repeated_at == Some(state) {
                        return Err(NetworkProjectError::SequencedRepeat { state: self.label(state) });
                    }
                    let exit = steps[i + 1..].iter().copied().map(Step::message).next();
                    if exit == Some(message) {
                        return Err(NetworkProjectError::AmbiguousRepeat { state: self.label(state) });
                    }
                    if exit.is_none() && next != state {
                        return Err(NetworkProjectError::TrailingRepeat { state: self.label(state) });
                    }
                    self.emit(state, step.edge(), state)?;
                    repeated_at = Some(state);
                }
                Step::Once { .. } => {
                    let last = i + 1 == steps.len();
                    let to = if last { next } else { self.fresh() };
                    if repeated_at == Some(state) && to == state {
                        return Err(NetworkProjectError::RepeatExitStays { state: self.label(state) });
                    }
                    self.emit(state, step.edge(), to)?;
                    if last {
                        return Ok(());
                    }
                    state = to;
                }
            }
        }
        Ok(())
    }
}

/// Project `graph` onto the peer channel described by `cfg`.
///
/// Silent transitions that change state are collapsed. The collapsed states must
/// agree on the incoming messages; their sends are unioned.
pub fn project_network(graph: &TypeGraph, cfg: &NetworkProjection) -> Result<Cfsm, NetworkProjectError> {
    let mut projs = collect(graph, &cfg.wire_messages, &cfg.targets)?;
    let (rep_of, groups) = components(graph, &projs);
    for name in rep_of.keys() {
        projs.entry(*name).or_default();
    }
    let merged = merge(&projs, &rep_of, &groups)?;
    emit(graph.initial, cfg.role, &rep_of, &merged)
}

fn collect(
    graph: &TypeGraph,
    wire: &BTreeSet<&'static str>,
    roles: &BTreeSet<&'static str>,
) -> Result<BTreeMap<StateName, StateProj>, NetworkProjectError> {
    let mut projs: BTreeMap<StateName, StateProj> = BTreeMap::new();
    for (state, inputs) in &graph.receives {
        let entry = projs.entry(*state).or_default();
        for (input, rem) in inputs {
            match classify(state, input, rem, wire, roles)? {
                InputClass::Recv(cont) => {
                    entry.recvs.insert(input, cont);
                }
                InputClass::Local { sends, eps } => {
                    entry.sends.extend(sends);
                    entry.eps.extend(eps);
                }
            }
        }
    }
    Ok(projs)
}

fn classify(
    state: StateName,
    input: InputName,
    rem: &RemainderAst,
    wire: &BTreeSet<&'static str>,
    roles: &BTreeSet<&'static str>,
) -> Result<InputClass, NetworkProjectError> {
    let mut arms = Vec::with_capacity(rem.alternatives.len());
    for alt in &rem.alternatives {
        arms.push(parse_arm(state, input, alt.parallel.as_slice(), alt.next, wire, roles)?);
    }
    if arms.is_empty() {
        return Ok(InputClass::Local { sends: Vec::new(), eps: BTreeSet::new() });
    }
    if wire.contains(input) && arms.iter().any(|arm| sends_name(arm, input)) {
        return Err(NetworkProjectError::OverlappingAlphabet { name: input });
    }
    if wire.contains(input) {
        return receive_class(state, input, &arms);
    }
    let mut sends = Vec::new();
    let mut eps = BTreeSet::new();
    for arm in arms {
        if arm.steps.is_empty() {
            if arm.next != state {
                eps.insert(arm.next);
            }
        } else {
            sends.push(SendPath { steps: arm.steps, next: arm.next });
        }
    }
    Ok(InputClass::Local { sends, eps })
}

fn sends_name(arm: &Arm, name: &str) -> bool {
    arm.steps.iter().any(|step| !step.is_recv() && step.message() == name)
}

fn receive_class(state: StateName, input: InputName, arms: &[Arm]) -> Result<InputClass, NetworkProjectError> {
    let any_steps = arms.iter().any(|arm| !arm.steps.is_empty());
    let any_empty = arms.iter().any(|arm| arm.steps.is_empty());
    if any_steps && any_empty {
        return Err(NetworkProjectError::MixedArm { state, input });
    }
    if any_steps {
        let paths = arms.iter().map(|arm| SendPath { steps: arm.steps.clone(), next: arm.next }).collect();
        return Ok(InputClass::Recv(RecvCont::Then(paths)));
    }
    let next = arms[0].next;
    if arms.iter().any(|arm| arm.next != next) {
        return Err(NetworkProjectError::Nondeterministic { state: state.to_string(), label: format!("?{input}") });
    }
    Ok(InputClass::Recv(RecvCont::To(next)))
}

fn parse_arm(
    state: StateName,
    input: InputName,
    parallel: &[Vec<EffectAst>],
    next: StateName,
    wire: &BTreeSet<&'static str>,
    roles: &BTreeSet<&'static str>,
) -> Result<Arm, NetworkProjectError> {
    let mut chosen = None;
    for branch in parallel {
        let steps = steps_of(state, input, branch, wire, roles)?;
        if steps.is_empty() {
            continue;
        }
        if chosen.is_some() {
            return Err(NetworkProjectError::ParallelWire { state, input });
        }
        chosen = Some(steps);
    }
    Ok(Arm { steps: chosen.unwrap_or_default(), next })
}

fn steps_of(
    state: StateName,
    input: InputName,
    seq: &[EffectAst],
    wire: &BTreeSet<&'static str>,
    roles: &BTreeSet<&'static str>,
) -> Result<Vec<Step>, NetworkProjectError> {
    let mut out = Vec::new();
    for effect in seq {
        match effect {
            EffectAst::Call { role, payload, response } => {
                if wire.contains(payload) {
                    if !roles.contains(role) {
                        return Err(NetworkProjectError::OverlappingAlphabet { name: payload });
                    }
                    out.push(Step::Once { message: payload, recv: false });
                }
                if wire.contains(response) {
                    if !roles.contains(role) {
                        return Err(NetworkProjectError::OverlappingAlphabet { name: response });
                    }
                    out.push(Step::Once { message: response, recv: true });
                }
            }
            EffectAst::Send { role, payload } if wire.contains(payload) => {
                if !roles.contains(role) {
                    return Err(NetworkProjectError::OverlappingAlphabet { name: payload });
                }
                out.push(Step::Once { message: payload, recv: false });
            }
            EffectAst::Repeat(body) => match steps_of(state, input, body, wire, roles)?.as_slice() {
                [] => {}
                [Step::Once { message, recv } | Step::Star { message, recv }] => {
                    out.push(Step::Star { message, recv: *recv });
                }
                _ => return Err(NetworkProjectError::RepeatStarTooWide { state, input }),
            },
            EffectAst::Send { .. }
            | EffectAst::SendAny { .. }
            | EffectAst::SetTimeout
            | EffectAst::ClearTimeout
            | EffectAst::Wait
            | EffectAst::Terminate
            | EffectAst::Clock
            | EffectAst::Schedule { .. }
            | EffectAst::CancelSchedule
            | EffectAst::External { .. }
            | EffectAst::Detach { .. }
            | EffectAst::AddStage => {}
        }
    }
    Ok(out)
}

/// Representative of each state, and the members of each representative.
fn components(
    graph: &TypeGraph,
    projs: &BTreeMap<StateName, StateProj>,
) -> (BTreeMap<StateName, StateName>, BTreeMap<StateName, Vec<StateName>>) {
    let mut universe = graph.states.clone();
    universe.insert(graph.initial);
    for (state, proj) in projs {
        universe.insert(*state);
        universe.extend(proj.eps.iter().copied());
        for path in &proj.sends {
            universe.insert(path.next);
        }
        for cont in proj.recvs.values() {
            match cont {
                RecvCont::To(next) => {
                    universe.insert(*next);
                }
                RecvCont::Then(paths) => {
                    for path in paths {
                        universe.insert(path.next);
                    }
                }
            }
        }
    }

    let mut adj: BTreeMap<StateName, BTreeSet<StateName>> = BTreeMap::new();
    for (from, proj) in projs {
        for to in &proj.eps {
            adj.entry(*from).or_default().insert(*to);
            adj.entry(*to).or_default().insert(*from);
        }
    }

    let mut rep_of = BTreeMap::new();
    let mut groups: BTreeMap<StateName, Vec<StateName>> = BTreeMap::new();
    let mut seen = BTreeSet::new();
    for name in &universe {
        if seen.contains(name) {
            continue;
        }
        let mut members = Vec::new();
        let mut stack = vec![*name];
        while let Some(current) = stack.pop() {
            if !seen.insert(current) {
                continue;
            }
            members.push(current);
            if let Some(nexts) = adj.get(current) {
                stack.extend(nexts.iter().copied());
            }
        }
        members.sort_unstable();
        let rep = choose_rep(&members, graph.initial);
        groups.insert(rep, members.clone());
        for member in members {
            rep_of.insert(member, rep);
        }
    }
    (rep_of, groups)
}

fn choose_rep(members: &[StateName], initial: StateName) -> StateName {
    if members.contains(&initial) {
        return initial;
    }
    let mut rep = members[0];
    for name in &members[1..] {
        if (name.len(), *name) < (rep.len(), rep) {
            rep = *name;
        }
    }
    rep
}

fn merge(
    projs: &BTreeMap<StateName, StateProj>,
    rep_of: &BTreeMap<StateName, StateName>,
    groups: &BTreeMap<StateName, Vec<StateName>>,
) -> Result<BTreeMap<StateName, Merged>, NetworkProjectError> {
    let mut merged = BTreeMap::new();
    for (rep, members) in groups {
        let mut incoming: BTreeMap<StateName, BTreeSet<&'static str>> = BTreeMap::new();
        for member in members {
            let labels = projs.get(member).map(|proj| proj.recvs.keys().copied().collect()).unwrap_or_default();
            incoming.insert(*member, labels);
        }
        let base_state = members[0];
        let base = &incoming[&base_state];
        for member in &members[1..] {
            let got = &incoming[member];
            if got != base {
                return Err(NetworkProjectError::IncomingChanged {
                    left: base_state,
                    right: member,
                    left_messages: base.clone(),
                    right_messages: got.clone(),
                });
            }
        }

        let mut sends = Vec::new();
        let mut recvs = BTreeMap::new();
        for member in members {
            let Some(proj) = projs.get(member) else { continue };
            sends.extend(proj.sends.iter().cloned());
            for (message, cont) in &proj.recvs {
                match recvs.get_mut(message) {
                    None => {
                        recvs.insert(*message, cont.clone());
                    }
                    Some(existing) => union_recv(rep, member, message, existing, cont, rep_of)?,
                }
            }
        }
        merged.insert(*rep, Merged { sends, recvs });
    }
    Ok(merged)
}

fn union_recv(
    rep: StateName,
    member: StateName,
    message: &'static str,
    existing: &mut RecvCont,
    cont: &RecvCont,
    rep_of: &BTreeMap<StateName, StateName>,
) -> Result<(), NetworkProjectError> {
    match (&mut *existing, cont) {
        (RecvCont::To(left), RecvCont::To(right)) => {
            if rep_of.get(left) != rep_of.get(right) {
                return Err(NetworkProjectError::Nondeterministic {
                    state: rep.to_string(),
                    label: format!("?{message}"),
                });
            }
            Ok(())
        }
        (RecvCont::Then(paths), RecvCont::Then(more)) => {
            paths.extend(more.iter().cloned());
            Ok(())
        }
        _ => Err(NetworkProjectError::ReceiveShape { message, left: rep, right: member }),
    }
}

fn emit(
    initial: StateName,
    role: Agency,
    rep_of: &BTreeMap<StateName, StateName>,
    merged: &BTreeMap<StateName, Merged>,
) -> Result<Cfsm, NetworkProjectError> {
    let mut out = Out {
        next_index: 0,
        states: BTreeSet::new(),
        transitions: BTreeMap::new(),
        names: BTreeMap::new(),
        vertex_of: BTreeMap::new(),
    };
    for rep in merged.keys() {
        let vertex = out.fresh();
        out.vertex_of.insert(*rep, vertex);
        out.names.insert(vertex, *rep);
    }
    let initial_rep = rep_of[initial];
    let initial_vertex = out.vertex_of[&initial_rep];

    for (rep, group) in merged {
        let from = out.vertex_of[rep];
        for path in &group.sends {
            let to = out.vertex_of[&rep_of[path.next]];
            out.expand(from, &path.steps, to)?;
        }
        for (message, cont) in &group.recvs {
            match cont {
                RecvCont::To(next) => {
                    let to = out.vertex_of[&rep_of[next]];
                    out.emit(from, Label::recv(message), to)?;
                }
                RecvCont::Then(paths) => {
                    let syn = out.fresh();
                    out.emit(from, Label::recv(message), syn)?;
                    for path in paths {
                        let to = out.vertex_of[&rep_of[path.next]];
                        out.expand(syn, &path.steps, to)?;
                    }
                }
            }
        }
    }

    let mut agency = BTreeMap::new();
    for (vertex, edges) in &out.transitions {
        let has_send = edges.keys().any(|label| label.direction == Direction::Send);
        let has_recv = edges.keys().any(|label| label.direction == Direction::Recv);
        let who = match (has_send, has_recv) {
            (true, true) => return Err(NetworkProjectError::MixedAgency { state: out.label(*vertex) }),
            (true, false) => role,
            (false, true) => role.opposite(),
            (false, false) => continue,
        };
        agency.insert(*vertex, who);
    }

    let reachable = reachable_from(initial_vertex, &out.transitions);
    for (vertex, edges) in &out.transitions {
        if !edges.is_empty() && !reachable.contains(vertex) {
            return Err(NetworkProjectError::Unreachable { state: out.label(*vertex) });
        }
    }
    out.states.retain(|vertex| reachable.contains(vertex));
    out.transitions.retain(|vertex, _| reachable.contains(vertex));
    for edges in out.transitions.values_mut() {
        edges.retain(|_, to| reachable.contains(to));
    }
    out.names.retain(|vertex, _| reachable.contains(vertex));
    agency.retain(|vertex, _| reachable.contains(vertex));

    Ok(Cfsm::from_parts(out.states, initial_vertex, agency, out.transitions, out.names))
}

fn reachable_from(initial: Vertex, transitions: &BTreeMap<Vertex, BTreeMap<Label, Vertex>>) -> BTreeSet<Vertex> {
    let mut seen = BTreeSet::new();
    let mut stack = vec![initial];
    while let Some(vertex) = stack.pop() {
        if !seen.insert(vertex) {
            continue;
        }
        if let Some(edges) = transitions.get(&vertex) {
            stack.extend(edges.values().copied());
        }
    }
    seen
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use super::*;
    use crate::typestate::{EffectAst, RemainderAst, ThenAst};

    fn call(payload: &'static str) -> EffectAst {
        EffectAst::Call { role: "Peer", payload, response: "()" }
    }

    fn call_reply(payload: &'static str, response: &'static str) -> EffectAst {
        EffectAst::Call { role: "ToMux", payload, response }
    }

    fn local_send(payload: &'static str) -> EffectAst {
        EffectAst::Send { role: "Local", payload }
    }

    fn to(effects: Vec<EffectAst>, next: &'static str) -> RemainderAst {
        RemainderAst { alternatives: vec![ThenAst { parallel: vec![effects], next }] }
    }

    fn graph(
        initial: &'static str,
        receives: BTreeMap<&'static str, BTreeMap<&'static str, RemainderAst>>,
    ) -> TypeGraph {
        TypeGraph::new(initial, BTreeMap::new(), receives)
    }

    fn project(g: &TypeGraph, role: Agency, wire: &[&'static str]) -> Result<Cfsm, NetworkProjectError> {
        project_network(
            g,
            &NetworkProjection {
                role,
                wire_messages: wire.iter().copied().collect(),
                targets: BTreeSet::from(["Peer", "ToMux"]),
            },
        )
    }

    fn edge_labels(cfsm: &Cfsm) -> BTreeSet<String> {
        cfsm.transitions.values().flat_map(|edges| edges.keys().map(ToString::to_string)).collect()
    }

    #[test]
    fn drain_twin_collapses_and_unions_sends() {
        let g = graph(
            "Live",
            BTreeMap::from([
                (
                    "Live",
                    BTreeMap::from([
                        ("Go", to(vec![call("Left")], "Remote")),
                        ("Stop", to(vec![], "Drain")),
                        ("Shutdown", to(vec![call("Bye")], "End")),
                    ]),
                ),
                (
                    "Drain",
                    BTreeMap::from([
                        ("Go", to(vec![call("Right")], "Remote")),
                        ("Stop", to(vec![], "Drain")),
                        ("Shutdown", to(vec![call("Bye")], "End")),
                    ]),
                ),
                ("Remote", BTreeMap::from([("Ack", to(vec![], "Live"))])),
                ("End", BTreeMap::new()),
            ]),
        );
        let got = project(&g, Agency::Initiator, &["Left", "Right", "Ack", "Bye"]).unwrap();
        let live = got.initial;
        assert_eq!(got.agency[&live], Agency::Initiator);
        let remote = got.dest(live, "Left");
        assert_eq!(got.dest(live, "Right"), remote);
        assert_eq!(got.agency[&remote], Agency::Responder);
        assert_eq!(got.dest(remote, "Ack"), live);
        assert!(got.terminal.contains(&got.dest(live, "Bye")));
        assert_eq!(
            edge_labels(&got),
            BTreeSet::from(["!Bye".to_string(), "!Left".to_string(), "!Right".to_string(), "?Ack".to_string(),])
        );
    }

    #[test]
    fn internal_edge_that_changes_incoming_messages_is_an_error() {
        let g = graph(
            "Live",
            BTreeMap::from([
                ("Live", BTreeMap::from([("Stop", to(vec![], "Wait"))])),
                ("Wait", BTreeMap::from([("Msg", to(vec![], "End"))])),
                ("End", BTreeMap::new()),
            ]),
        );
        let err = project(&g, Agency::Initiator, &["Msg"]).unwrap_err();
        assert_eq!(
            err,
            NetworkProjectError::IncomingChanged {
                left: "Live",
                right: "Wait",
                left_messages: BTreeSet::new(),
                right_messages: BTreeSet::from(["Msg"]),
            }
        );
    }

    #[test]
    fn local_command_uses_its_own_name() {
        let g = graph(
            "Idle",
            BTreeMap::from([
                ("Idle", BTreeMap::from([("Ask", to(vec![call("Request")], "Busy")), ("Stop", to(vec![], "Drain"))])),
                ("Busy", BTreeMap::from([("Reply", to(vec![], "Idle"))])),
                ("Drain", BTreeMap::from([("Ask", to(vec![], "Drain"))])),
            ]),
        );
        let got = project(&g, Agency::Initiator, &["Request", "Reply"]).unwrap();
        assert_eq!(edge_labels(&got), BTreeSet::from(["!Request".to_string(), "?Reply".to_string()]));
        assert_eq!(got.dest(got.dest(got.initial, "Request"), "Reply"), got.initial);
    }

    #[test]
    fn command_name_reusing_a_wire_message_is_rejected() {
        let g =
            graph("Idle", BTreeMap::from([("Idle", BTreeMap::from([("Request", to(vec![call("Request")], "Busy"))]))]));
        let err = project(&g, Agency::Initiator, &["Request"]).unwrap_err();
        assert_eq!(err, NetworkProjectError::OverlappingAlphabet { name: "Request" });
    }

    #[test]
    fn wire_message_sent_to_a_non_target_is_rejected() {
        let g = graph(
            "Idle",
            BTreeMap::from([
                ("Idle", BTreeMap::from([("Go", to(vec![call("Ping")], "Busy"))])),
                ("Busy", BTreeMap::from([("Roll", to(vec![local_send("Roll")], "Idle"))])),
            ]),
        );
        let err = project(&g, Agency::Initiator, &["Ping", "Roll"]).unwrap_err();
        assert_eq!(err, NetworkProjectError::OverlappingAlphabet { name: "Roll" });
    }

    #[test]
    fn send_to_a_target_matches_a_call() {
        let via_send = graph(
            "Idle",
            BTreeMap::from([
                (
                    "Idle",
                    BTreeMap::from([("Go", to(vec![EffectAst::Send { role: "ToMux", payload: "Ping" }], "Busy"))]),
                ),
                ("Busy", BTreeMap::from([("Ack", to(vec![], "Idle"))])),
            ]),
        );
        let via_call = graph(
            "Idle",
            BTreeMap::from([
                ("Idle", BTreeMap::from([("Go", to(vec![call_reply("Ping", "Sent")], "Busy"))])),
                ("Busy", BTreeMap::from([("Ack", to(vec![], "Idle"))])),
            ]),
        );
        let wire = ["Ping", "Ack"];
        let sent = project(&via_send, Agency::Initiator, &wire).unwrap();
        let called = project(&via_call, Agency::Initiator, &wire).unwrap();
        sent.assert_structurally_eq(&called);
        assert_eq!(edge_labels(&sent), BTreeSet::from(["!Ping".to_string(), "?Ack".to_string()]));
    }

    #[test]
    fn call_response_is_a_receive_without_a_mailbox_input() {
        let g = graph(
            "Idle",
            BTreeMap::from([
                ("Idle", BTreeMap::from([("Go", to(vec![call_reply("Query", "Accept")], "Done"))])),
                ("Done", BTreeMap::new()),
            ]),
        );
        let got = project(&g, Agency::Initiator, &["Query", "Accept"]).unwrap();
        let replied = got.dest(got.initial, "Query");
        let done = got.dest(replied, "Accept");
        assert_eq!(got.agency[&got.initial], Agency::Initiator);
        assert_eq!(got.agency[&replied], Agency::Responder);
        assert!(got.terminal.contains(&done));
        assert_eq!(edge_labels(&got), BTreeSet::from(["!Query".to_string(), "?Accept".to_string()]));
    }

    #[test]
    fn a_message_can_be_sent_and_later_received() {
        let g = graph(
            "Open",
            BTreeMap::from([
                ("Open", BTreeMap::from([("Start", to(vec![call("Propose")], "Confirm"))])),
                ("Confirm", BTreeMap::from([("Propose", to(vec![], "Done")), ("Accept", to(vec![], "Done"))])),
                ("Done", BTreeMap::new()),
            ]),
        );
        let got = project(&g, Agency::Initiator, &["Propose", "Accept"]).unwrap();
        let confirm = got.dest(got.initial, "Propose");
        let done = got.dest(confirm, "Propose");
        assert_eq!(got.dest(confirm, "Accept"), done);
        assert!(got.terminal.contains(&done));
        assert_eq!(got.agency[&got.initial], Agency::Initiator);
        assert_eq!(got.agency[&confirm], Agency::Responder);
    }

    #[test]
    fn collapsed_send_to_two_destinations_is_nondeterministic() {
        let g = graph(
            "Idle",
            BTreeMap::from([
                ("Idle", BTreeMap::from([("Go", to(vec![call("M")], "A")), ("Stop", to(vec![], "Drain"))])),
                ("Drain", BTreeMap::from([("Go", to(vec![call("M")], "B"))])),
                ("A", BTreeMap::new()),
                ("B", BTreeMap::new()),
            ]),
        );
        let err = project(&g, Agency::Initiator, &["M"]).unwrap_err();
        assert!(matches!(err, NetworkProjectError::Nondeterministic { .. }), "{err}");
    }

    #[test]
    fn unreachable_wire_fragment_is_an_error() {
        let g = graph(
            "Idle",
            BTreeMap::from([
                ("Idle", BTreeMap::new()),
                ("Other", BTreeMap::from([("Msg", to(vec![], "End"))])),
                ("End", BTreeMap::new()),
            ]),
        );
        let err = project(&g, Agency::Initiator, &["Msg"]).unwrap_err();
        assert_eq!(err, NetworkProjectError::Unreachable { state: "Other".to_string() });
    }

    #[test]
    fn mixed_agency_is_an_error() {
        let g = graph(
            "Idle",
            BTreeMap::from([(
                "Idle",
                BTreeMap::from([("Go", to(vec![call("Ping")], "Idle")), ("Ack", to(vec![], "Busy"))]),
            )]),
        );
        let err = project(&g, Agency::Initiator, &["Ping", "Ack"]).unwrap_err();
        assert!(matches!(err, NetworkProjectError::MixedAgency { .. }), "{err}");
    }

    #[test]
    fn trailing_repeat_that_changes_state_is_an_error() {
        let g = graph(
            "Idle",
            BTreeMap::from([
                ("Idle", BTreeMap::from([("Go", to(vec![EffectAst::Repeat(vec![call("Ping")])], "Other"))])),
                ("Other", BTreeMap::new()),
            ]),
        );
        let err = project(&g, Agency::Initiator, &["Ping"]).unwrap_err();
        assert!(matches!(err, NetworkProjectError::TrailingRepeat { .. }), "{err}");
    }

    #[test]
    fn receive_then_star_matches_a_pipelined_reply() {
        let range = RemainderAst {
            alternatives: vec![
                ThenAst {
                    parallel: vec![vec![call("Start"), EffectAst::Repeat(vec![call("Block")]), call("Batch")]],
                    next: "Idle",
                },
                ThenAst { parallel: vec![vec![call("None")]], next: "Idle" },
            ],
        };
        let g = graph(
            "Idle",
            BTreeMap::from([
                ("Idle", BTreeMap::from([("Range", range), ("Quit", to(vec![], "Done"))])),
                ("Done", BTreeMap::new()),
            ]),
        );
        let got = project(&g, Agency::Responder, &["Range", "Start", "Block", "Batch", "None", "Quit"]).unwrap();
        assert_eq!(got.agency[&got.initial], Agency::Initiator);
        let syn = got.dest(got.initial, "Range");
        assert_eq!(got.agency[&syn], Agency::Responder);
        assert_eq!(got.dest(syn, "None"), got.initial);
        let streaming = got.dest(syn, "Start");
        assert_eq!(got.dest(streaming, "Block"), streaming);
        assert_eq!(got.dest(streaming, "Batch"), got.initial);
        assert!(got.terminal.contains(&got.dest(got.initial, "Quit")));
    }
}
