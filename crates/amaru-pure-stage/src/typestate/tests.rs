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

//! Type-level remainder tests. Runtime driving of `Session` lives in
//! `tests/typestate.rs`.

use super::{
    Choice, EffectAst, FmtPar, Here, OnReceive, Par, RemainderAst, Select, Session, Then, ThenAst,
    effect::{Call, ClearTimeout, Repeat, Send, SendAny, SetTimeout, Terminate},
    list::{CanFinish, ConsIfPresent, DiscardRepeat, describe, describe_ast},
    session::describe_receive,
};

trait TypeEq<T> {}
impl<T> TypeEq<T> for T {}

fn assert_types_eq<A, B>()
where
    A: TypeEq<B>,
{
}

fn assert_after<R, E, Expect, I>()
where
    R: Select<E, I>,
    R::Rest: TypeEq<Expect>,
{
}

fn assert_discard<R, Expect>()
where
    R: DiscardRepeat,
    R::Out: TypeEq<Expect>,
{
}

fn describe_after<R, E, I>() -> String
where
    R: Select<E, I>,
    R::Rest: FmtPar,
{
    describe::<R::Rest>()
}

mod toy {
    use crate::typestate::prelude::*;

    make_states!(pub Live { Idle; Intersect, Done, CanAwait, MustReply });

    pub struct Peer;

    on_receive!(Idle as IdleIn {
        FindIntersect => { Send<Peer, String>, Send<Peer, u8> => Intersect | Wait => Idle }
        RequestNext => { Send<Peer, ()> => CanAwait }
        ClientDone => { Send<Peer, ()> => Done }
        Tick => { Repeat<SendAny<Peer>>, SetTimeout, Call<Peer, u8, ()> => Idle }
    });
    on_receive!(Intersect as IntersectIn {
        u8 => { Idle }
    });
    on_receive!(CanAwait as CanAwaitIn {
        String => { Idle }
        AwaitReply => { MustReply }
    });
    on_receive!(MustReply as MustReplyIn {
        String => { Idle }
    });
    on_receive!(Done as DoneIn {});

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct FindIntersect;
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct RequestNext;
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct AwaitReply;
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct ClientDone;
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct Tick;
}

#[test]
fn receive_constructor_selects_by_input_variant() {
    use toy::*;
    assert_eq!(
        describe_receive::<Idle, FindIntersect>(),
        format!(
            "Idle + Receive<{}> → Send<{}, alloc::string::String>, Send<{}, u8> => Intersect | Wait => Idle",
            std::any::type_name::<FindIntersect>(),
            std::any::type_name::<Peer>(),
            std::any::type_name::<Peer>(),
        )
    );
    assert_eq!(
        describe_receive::<Idle, ClientDone>(),
        format!(
            "Idle + Receive<{}> → Send<{}, ()> => Done",
            std::any::type_name::<ClientDone>(),
            std::any::type_name::<Peer>()
        )
    );
    assert_eq!(
        describe_receive::<CanAwait, AwaitReply>(),
        format!("CanAwait + Receive<{}> → => MustReply", std::any::type_name::<AwaitReply>())
    );
}

#[test]
fn select_picks_first_matching_head() {
    type Left = Then<Par<((Send<toy::Peer, u8>,),)>, toy::Idle>;
    type Rem = Choice<(Left, Then<Par<((Send<toy::Peer, String>,),)>, toy::Done>)>;

    assert_after::<Rem, Send<toy::Peer, u8>, Choice<(Then<Par<()>, toy::Idle>,)>, _>();
}

#[test]
fn select_call_is_required_before_finish() {
    type Rem = Choice<(Then<Par<((Call<toy::Peer, u8, ()>,),)>, toy::Done>,)>;
    fn assert_selects<R: Select<Call<toy::Peer, u8, ()>, I>, I>() {}
    assert_selects::<Rem, _>();
    assert_eq!(describe::<Rem>(), format!("Call<{}, u8, ()> => Done", std::any::type_name::<toy::Peer>()));
}

#[test]
fn exhausted_sequence_is_dropped_from_parallel() {
    assert_types_eq::<<() as ConsIfPresent<((Send<toy::Peer, u8>,),)>>::Out, ((Send<toy::Peer, u8>,),)>();
    assert_types_eq::<
        <(Send<toy::Peer, u16>,) as ConsIfPresent<((Send<toy::Peer, u8>,),)>>::Out,
        ((Send<toy::Peer, u16>,), (Send<toy::Peer, u8>,)),
    >();
}

#[test]
fn describe_remainder() {
    type Rem = <toy::Idle as OnReceive<toy::FindIntersect>>::Then;
    assert_eq!(
        describe::<Rem>(),
        format!(
            "Send<{}, alloc::string::String>, Send<{}, u8> => Intersect | Wait => Idle",
            std::any::type_name::<toy::Peer>(),
            std::any::type_name::<toy::Peer>()
        )
    );
}

fn send(role: &'static str, payload: &'static str) -> EffectAst {
    EffectAst::Send { role, payload }
}

fn call(role: &'static str, payload: &'static str) -> EffectAst {
    EffectAst::Call { role, payload, response: "()" }
}

fn then(parallel: Vec<Vec<EffectAst>>, next: &'static str) -> ThenAst {
    ThenAst { parallel, next }
}

fn rem(alternatives: Vec<ThenAst>) -> RemainderAst {
    RemainderAst { alternatives }
}

#[test]
fn describe_ast_exclusive_choice_send_or_wait() {
    type Rem = <toy::Idle as OnReceive<toy::FindIntersect>>::Then;
    assert_eq!(
        describe_ast::<Rem>(),
        rem(vec![
            then(vec![vec![send("Peer", "String"), send("Peer", "u8")]], "Intersect"),
            then(vec![vec![EffectAst::Wait]], "Idle"),
        ])
    );
    assert_eq!(Session::<(), Rem>::describe_ast(), describe_ast::<Rem>());
}

#[test]
fn describe_ast_empty_then_is_hidable_only() {
    type Rem = <toy::CanAwait as OnReceive<toy::AwaitReply>>::Then;
    assert_eq!(describe_ast::<Rem>(), rem(vec![then(vec![], "MustReply")]));
}

#[test]
fn describe_ast_single_send_to_done() {
    type Rem = <toy::Idle as OnReceive<toy::ClientDone>>::Then;
    assert_eq!(describe_ast::<Rem>(), rem(vec![then(vec![vec![send("Peer", "()")]], "Done")]));
}

#[test]
fn describe_ast_clear_timeout() {
    type Rem = Choice<(Then<Par<((ClearTimeout,),)>, toy::Idle>,)>;
    assert_eq!(describe_ast::<Rem>(), rem(vec![then(vec![vec![EffectAst::ClearTimeout]], "Idle")]));
}

#[test]
fn describe_ast_repeat_set_timeout_call() {
    type Rem = <toy::Idle as OnReceive<toy::Tick>>::Then;
    assert_eq!(
        describe_ast::<Rem>(),
        rem(vec![then(
            vec![vec![
                EffectAst::Repeat(vec![EffectAst::SendAny { role: "Peer" }]),
                EffectAst::SetTimeout,
                call("Peer", "u8"),
            ]],
            "Idle",
        )])
    );
}

#[test]
fn describe_ast_parallel_beside_repeat() {
    type Rem = Choice<(Then<Par<((Send<toy::Peer, u8>,), (Repeat<SendAny<toy::Peer>>,))>, toy::Idle>,)>;
    assert_eq!(
        describe_ast::<Rem>(),
        rem(vec![then(
            vec![vec![send("Peer", "u8")], vec![EffectAst::Repeat(vec![EffectAst::SendAny { role: "Peer" }])],],
            "Idle",
        )])
    );
}

#[test]
fn describe_ast_repeat_of_sequence() {
    type Seq = (Send<toy::Peer, u8>, Send<toy::Peer, u16>);
    type Rem = Choice<(Then<Par<((Repeat<Seq>,),)>, toy::Idle>,)>;
    assert_eq!(
        describe_ast::<Rem>(),
        rem(vec![then(vec![vec![EffectAst::Repeat(vec![send("Peer", "u8"), send("Peer", "u16")])]], "Idle",)])
    );
}

#[test]
fn describe_ast_repeat_call() {
    type Rem = Choice<(Then<Par<((Repeat<Call<toy::Peer, u8, ()>>,),)>, toy::Idle>,)>;
    assert_eq!(describe_ast::<Rem>(), rem(vec![then(vec![vec![EffectAst::Repeat(vec![call("Peer", "u8")])]], "Idle")]));
}

mod payload_generic {
    pub struct Bar;
}

#[test]
fn describe_ast_payload_keeps_generic_args() {
    type Rem = Choice<(Then<Par<((Send<toy::Peer, Option<payload_generic::Bar>>,),)>, toy::Idle>,)>;
    let EffectAst::Send { payload, .. } = &describe_ast::<Rem>().alternatives[0].parallel[0][0] else {
        panic!("expected Send");
    };
    assert_ne!(*payload, "Bar>");
    assert!(payload.starts_with("Option<"), "{payload}");
    assert!(payload.contains("Bar"), "{payload}");
}

#[test]
fn remainder_const_text_matches_describe() {
    use super::describe::ConstDesc;
    type Rem = <toy::Idle as OnReceive<toy::FindIntersect>>::Then;
    assert_eq!(Rem::TEXT, "Send<Peer, String>, Send<Peer, u8> => Intersect | Wait => Idle");
    const TEXT: &str = Rem::TEXT;
    let _: super::Remainder<{ TEXT }> = super::Remainder;
}

fn _remainder_binding_is_str<M, R: super::describe::ConstDesc>(s: &super::Session<M, R>) {
    let _: &'static str = s.remainder();
}

#[test]
fn set_timeout_is_required_before_finish() {
    type Rem = Choice<(Then<Par<((SetTimeout,),)>, toy::Idle>,)>;
    fn assert_selects<R: Select<SetTimeout, I>, I>() {}
    assert_selects::<Rem, _>();
    assert_eq!(describe::<Rem>(), "SetTimeout => Idle");
}

#[test]
fn clear_timeout_is_required_before_finish() {
    type Rem = Choice<(Then<Par<((ClearTimeout,),)>, toy::Idle>,)>;
    fn assert_selects<R: Select<ClearTimeout, I>, I>() {}
    assert_selects::<Rem, _>();
    assert_eq!(describe::<Rem>(), "ClearTimeout => Idle");
}

#[test]
fn unused_star_does_not_block_finish() {
    type Rem = Choice<(Then<Par<((Repeat<SendAny<toy::Peer>>,),)>, toy::Idle>,)>;
    fn assert_finish<R: CanFinish<toy::Idle, Here>>() {}
    assert_finish::<Rem>();
}

#[test]
fn star_then_required_send_does_not_finish() {
    type Rem = Choice<(Then<Par<((Repeat<SendAny<toy::Peer>>, Send<toy::Peer, u8>),)>, toy::Idle>,)>;
    fn assert_selects_send<R: Select<Send<toy::Peer, u8>, I>, I>() {}
    assert_selects_send::<Rem, _>();
}

#[test]
fn using_star_keeps_the_star() {
    type Rem = Choice<(Then<Par<((Repeat<SendAny<toy::Peer>>,),)>, toy::Idle>,)>;
    assert_after::<Rem, SendAny<toy::Peer>, Rem, _>();
}

#[test]
fn parallel_star_survives_selecting_the_other_branch() {
    type Rem = Choice<(Then<Par<((Repeat<Terminate>,), (Send<toy::Peer, u8>,))>, toy::Idle>,)>;
    type AfterSend = Choice<(Then<Par<((Repeat<Terminate>,),)>, toy::Idle>,)>;
    assert_after::<Rem, Send<toy::Peer, u8>, AfterSend, _>();
    fn assert_still_terminates<R: Select<Terminate, I>, I>() {}
    assert_still_terminates::<AfterSend, _>();
    fn assert_finish<R: CanFinish<toy::Idle, Here>>() {}
    assert_finish::<AfterSend>();
}

#[test]
fn parallel_star_is_usable_beside_a_required_send() {
    type Rem = Choice<(Then<Par<((Send<toy::Peer, u8>,), (Repeat<SendAny<toy::Peer>>,))>, toy::Idle>,)>;
    fn assert_send<R: Select<Send<toy::Peer, u8>, I>, I>() {}
    fn assert_any<R: Select<SendAny<toy::Peer>, I>, I>() {}
    assert_send::<Rem, _>();
    assert_any::<Rem, _>();
}

#[test]
fn repeat_sequence_unrolls_then_keeps_the_star() {
    type Seq = (Send<toy::Peer, u8>, Send<toy::Peer, u16>);
    type Rem = Choice<(Then<Par<((Repeat<Seq>,),)>, toy::Idle>,)>;
    type Expect = Choice<(Then<Par<((Send<toy::Peer, u16>, Repeat<Seq>),)>, toy::Idle>,)>;
    assert_after::<Rem, Send<toy::Peer, u8>, Expect, _>();
}

#[test]
fn discard_repeat_leaves_the_suffix() {
    type Rem = Choice<(Then<Par<((Repeat<Send<toy::Peer, u8>>, Send<toy::Peer, u16>),)>, toy::Idle>,)>;
    type Expect = Choice<(Then<Par<((Send<toy::Peer, u16>,),)>, toy::Idle>,)>;
    assert_discard::<Rem, Expect>();
}

#[test]
fn repeat_is_discarded_when_the_suffix_matches() {
    type Rem = Choice<(Then<Par<((Repeat<Send<toy::Peer, u8>>, Send<toy::Peer, u16>),)>, toy::Idle>,)>;
    assert_after::<Rem, Send<toy::Peer, u16>, Choice<(Then<Par<()>, toy::Idle>,)>, _>();
}

#[test]
fn repeat_of_sequence_is_discarded_when_the_suffix_matches() {
    type Seq = (Send<toy::Peer, u8>, Send<toy::Peer, u16>);
    type Rem = Choice<(Then<Par<((Repeat<Seq>, Send<toy::Peer, u32>),)>, toy::Idle>,)>;
    assert_after::<Rem, Send<toy::Peer, u32>, Choice<(Then<Par<()>, toy::Idle>,)>, _>();
}

#[test]
fn repeat_wins_over_a_matching_suffix() {
    type Rem = Choice<(Then<Par<((Repeat<Send<toy::Peer, u8>>, Send<toy::Peer, u8>),)>, toy::Idle>,)>;
    assert_after::<Rem, Send<toy::Peer, u8>, Rem, _>();
}

#[test]
fn leftmost_parallel_head_wins_when_both_match() {
    type Rem = Choice<(Then<Par<((Send<toy::Peer, u8>,), (Send<toy::Peer, u8>, Send<toy::Peer, u16>))>, toy::Idle>,)>;
    type Expect = Choice<(Then<Par<((Send<toy::Peer, u8>, Send<toy::Peer, u16>),)>, toy::Idle>,)>;
    assert_after::<Rem, Send<toy::Peer, u8>, Expect, _>();
    assert_eq!(
        describe_after::<Rem, Send<toy::Peer, u8>, _>(),
        format!(
            "Send<{}, u8>, Send<{}, u16> => Idle",
            std::any::type_name::<toy::Peer>(),
            std::any::type_name::<toy::Peer>()
        )
    );
}

#[test]
fn star_macro_unrolls_the_sequence() {
    use crate::typestate::prelude::*;
    type Rem = Choice<(Then<Par<((star!(Send<toy::Peer, u8>, Send<toy::Peer, u16>),),)>, toy::Idle>,)>;
    type Expect =
        Choice<(Then<Par<((Send<toy::Peer, u16>, star!(Send<toy::Peer, u8>, Send<toy::Peer, u16>)),)>, toy::Idle>,)>;
    assert_after::<Rem, Send<toy::Peer, u8>, Expect, _>();
}

/// `Send<A, A1>, Send<B, B1> => StateA | Send<C, C1>, Send<D, D1> => StateC`
#[allow(dead_code)]
mod exclusive_choice {
    use super::*;
    use crate::typestate::prelude::*;

    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    pub struct A1;
    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    pub struct B1;
    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    pub struct C1;
    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    pub struct D1;

    define_role_tag!(pub RoleA);
    define_role_tag!(pub RoleB);
    define_role_tag!(pub RoleC);
    define_role_tag!(pub RoleD);

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct Go;

    make_states!(pub Live { Idle; StateA, StateC });
    on_receive!(Idle as IdleIn {
        Go => { Send<RoleA, A1>, Send<RoleB, B1> => StateA | Send<RoleC, C1>, Send<RoleD, D1> => StateC }
    });
    on_receive!(StateA as StateAIn {});
    on_receive!(StateC as StateCIn {});

    type Rem = <Idle as OnReceive<Go>>::Then;
    type AfterAExpect = Choice<(Then<Par<((Send<RoleB, B1>,),)>, StateA>,)>;
    type AfterCExpect = Choice<(Then<Par<((Send<RoleD, D1>,),)>, StateC>,)>;

    #[test]
    fn after_a_only_b_remains() {
        assert_after::<Rem, Send<RoleA, A1>, AfterAExpect, _>();
        fn assert_b<R: Select<Send<RoleB, B1>, I>, I>() {}
        assert_b::<AfterAExpect, _>();
        assert_eq!(
            describe_after::<Rem, Send<RoleA, A1>, _>(),
            format!("Send<{}, {}> => StateA", std::any::type_name::<RoleB>(), std::any::type_name::<B1>())
        );
    }

    #[test]
    fn describe_ast_role_last_segment_matches_role_tag_name() {
        assert_eq!(
            describe_ast::<Rem>(),
            rem(vec![
                then(vec![vec![send(RoleA::NAME, "A1"), send(RoleB::NAME, "B1")]], "StateA"),
                then(vec![vec![send(RoleC::NAME, "C1"), send(RoleD::NAME, "D1")]], "StateC"),
            ])
        );
    }

    #[test]
    fn typestate_graph_extracts_grouped_remainders() {
        let g = Live::type_graph();
        assert_eq!(g.initial, Idle::NAME);
        assert_eq!(g.states, std::collections::BTreeSet::from([Idle::NAME, StateA::NAME, StateC::NAME]));
        assert!(g.occupancy.is_empty());
        assert_eq!(g.receives[Idle::NAME].get("Go"), Some(&describe_ast::<Rem>()));
        assert!(g.receives[StateA::NAME].is_empty());
        assert!(g.receives[StateC::NAME].is_empty());
    }

    #[test]
    fn after_c_only_d_remains() {
        assert_after::<Rem, Send<RoleC, C1>, AfterCExpect, _>();
        fn assert_d<R: Select<Send<RoleD, D1>, I>, I>() {}
        assert_d::<AfterCExpect, _>();
        assert_eq!(
            describe_after::<Rem, Send<RoleC, C1>, _>(),
            format!("Send<{}, {}> => StateC", std::any::type_name::<RoleD>(), std::any::type_name::<D1>())
        );
    }

    define_role_tag!(pub RoleE);
    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    pub struct E1;
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct Kick;

    make_states!(pub Live3 { Start; StateX, StateY, StateZ });
    on_receive!(Start as StartIn {
        Kick => {
            Send<RoleA, A1> => StateX
            | Send<RoleC, C1> => StateY
            | Send<RoleE, E1> => StateZ
        }
    });
    on_receive!(StateX as StateXIn {});
    on_receive!(StateY as StateYIn {});
    on_receive!(StateZ as StateZIn {});

    type Rem3 = <Start as OnReceive<Kick>>::Then;
    type AfterEExpect = Choice<(Then<Par<()>, StateZ>,)>;

    #[test]
    fn three_way_choice_picks_the_last_alternative() {
        assert_after::<Rem3, Send<RoleE, E1>, AfterEExpect, _>();
        fn assert_done<R: CanFinish<StateZ, crate::typestate::list::Here>>() {}
        assert_done::<AfterEExpect>();
        assert_eq!(describe_after::<Rem3, Send<RoleE, E1>, _>(), "=> StateZ");
    }

    #[test]
    fn describe_ast_three_way_choice() {
        assert_eq!(
            describe_ast::<Rem3>(),
            rem(vec![
                then(vec![vec![send(RoleA::NAME, "A1")]], "StateX"),
                then(vec![vec![send(RoleC::NAME, "C1")]], "StateY"),
                then(vec![vec![send(RoleE::NAME, "E1")]], "StateZ"),
            ])
        );
    }
}

#[test]
fn initial_state_wraps_into_live_enum() {
    let live: toy::Live = super::initial_state::<toy::Idle>().into();
    assert!(matches!(live, toy::Live::Idle(_)));
}

#[allow(dead_code)]
mod convert {
    use crate::typestate::{DescribeAst, OnReceive, prelude::*};

    make_states!(Live { Idle; Done });

    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    struct Ping(u8);
    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    struct Pong(u16);

    define_mailbox!(Mail { Ping(Ping), Pong(Pong) });
    on_receive!(Idle as IdleIn { Ping => { Done } });
    on_receive!(Done as DoneIn {});

    #[test]
    fn empty_done_extracts_no_receives() {
        let g = Live::type_graph();
        assert_eq!(g.initial, Idle::NAME);
        assert_eq!(g.states, std::collections::BTreeSet::from([Done::NAME, Idle::NAME]));
        assert!(g.occupancy.is_empty());
        assert_eq!(
            g.receives[Idle::NAME].get("Ping"),
            Some(&<<Idle as OnReceive<Ping>>::Then as DescribeAst>::describe_ast())
        );
        assert!(g.receives[Done::NAME].is_empty());
    }

    #[test]
    fn convert_input_rejects_inadmissible_mailbox() {
        let idle = initial_state::<Idle>();
        match idle.convert_input(Mail::Pong(Pong(1))) {
            Ok(IdleIn::Ping(_)) => panic!("Pong must not convert in Idle"),
            Err(Mail::Pong(Pong(1))) => {}
            Err(other) => panic!("unexpected mailbox {other:?}"),
        }
    }
}

#[allow(dead_code)]
mod live_convert {
    use crate::typestate::prelude::*;

    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    struct Ping(u8);
    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    struct Pong(u16);

    define_mailbox!(Mail { Ping(Ping), Pong(Pong) });
    make_states!(Live as LiveIn { Idle(IdleIn); Signed(!) });
    on_receive!(Idle as IdleIn { Ping => { Idle } });

    #[test]
    fn ok_pairs_the_idle_token_with_the_input() {
        let live = Live::from(initial_state::<Idle>());
        match live.convert_input(Mail::Ping(Ping(1))) {
            Ok(LiveIn::Idle(idle, IdleIn::Ping(ping))) => {
                assert_eq!(ping, Ping(1));
                assert_eq!(idle.name(), "Idle");
            }
            Ok(LiveIn::Signed(_, void)) => match void {},
            Err((_, msg)) => panic!("Ping is admissible, got {msg:?}"),
        }
    }

    #[test]
    fn err_returns_the_token_and_the_message() {
        let live = Live::from(initial_state::<Idle>());
        match live.convert_input(Mail::Pong(Pong(9))) {
            Ok(LiveIn::Idle(_, _)) => panic!("Pong is not admissible in Idle"),
            Ok(LiveIn::Signed(_, void)) => match void {},
            Err((Live::Idle(idle), Mail::Pong(Pong(9)))) => assert_eq!(idle.name(), "Idle"),
            Err((_, other)) => panic!("unexpected {other:?}"),
        }
    }
}

#[allow(dead_code)]
mod internal_live_input {
    use crate::typestate::prelude::*;

    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    struct Ping;
    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    struct Tick;

    define_mailbox!(Mail { Ping(Ping), Tick(Tick) });
    make_states!(Live as LiveIn { Idle(IdleIn); Done(DoneIn) } internal Step(StepIn));
    on_receive!(Idle as IdleIn { Ping => { Step } });
    on_receive!(Step as StepIn { Tick => { Done } });
    on_receive!(Done as DoneIn {});

    #[test]
    fn convert_input_matches_live_states_and_type_graph_records_internal() {
        let live = Live::from(initial_state::<Idle>());
        match live.convert_input(Mail::Ping(Ping)) {
            Ok(LiveIn::Idle(idle, IdleIn::Ping(_))) => assert_eq!(idle.name(), "Idle"),
            Err((_, msg)) => panic!("Ping is admissible, got {msg:?}"),
        }
        let graph = Live::type_graph();
        assert!(graph.internal.contains(Step::NAME));
        assert!(graph.receives.contains_key(Step::NAME));
        assert!(graph.receives.contains_key(Idle::NAME));
        assert!(graph.receives.contains_key(Done::NAME));
    }
}

#[allow(dead_code)]
mod messages_macro {
    use crate::typestate::prelude::*;

    define_messages! {
        /// Outer docs stay on the enum, not the structs.
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
        pub enum Mail {
            Ping { n: u8 },
            #[derive(Copy)]
            Pong(u16),
            Bye,
        }
    }

    #[test]
    fn from_wraps_named_tuple_and_unit() {
        let ping: Mail = Ping { n: 1 }.into();
        assert_eq!(ping, Mail::Ping(Ping { n: 1 }));
        let pong: Mail = Pong(2).into();
        assert_eq!(pong, Mail::Pong(Pong(2)));
        let bye: Mail = Bye.into();
        assert_eq!(bye, Mail::Bye(Bye));
    }

    #[test]
    fn from_mailbox_round_trips_and_rejects() {
        let mail: Mail = Ping { n: 7 }.into();
        assert_eq!(<Ping as FromMailbox<Mail>>::from_mailbox(mail.clone()), Ok(Ping { n: 7 }));
        assert!(matches!(<Bye as FromMailbox<Mail>>::from_mailbox(mail), Err(Mail::Ping(_))));
    }

    #[test]
    fn extra_variant_derive_is_copy() {
        let p = Pong(3);
        let q = p;
        assert_eq!(p, q);
    }

    #[test]
    fn extra_enum_derive_is_ord() {
        assert!(Mail::from(Ping { n: 1 }) < Mail::from(Ping { n: 2 }));
    }

    #[test]
    fn message_labels_are_variant_names() {
        use crate::typestate::{MessageLabel, MessageLabels, assert_message_alphabet_covered};

        assert_eq!(Mail::labels(), &["Ping", "Pong", "Bye"]);
        assert_eq!(Mail::from(Ping { n: 1 }).label(), "Ping");
        assert_eq!(Mail::from(Pong(2)).label(), "Pong");
        assert_eq!(Mail::from(Bye).label(), "Bye");
        assert_message_alphabet_covered::<Mail>(["Ping", "Pong"], &["Bye"]);
        assert_eq!(
            crate::typestate::labels([Ping::LABEL, Pong::LABEL, Bye::LABEL]),
            ["Ping", "Pong", "Bye"].into_iter().collect()
        );
        assert_eq!(Ping { n: 0 }.label(), "Ping");
    }
}

#[allow(dead_code)]
mod occupancy {
    use crate::typestate::{DescribeStates, prelude::*};

    make_states!(Live { Idle; Busy, Done } switch Idle, terminal Done);
    on_receive!(Idle as IdleIn {});
    on_receive!(Busy as BusyIn {});
    on_receive!(Done as DoneIn {});

    #[test]
    fn switch_and_terminal_are_named() {
        let idle: Live = initial_state::<Idle>().into();
        assert_eq!(idle.occupancy(), Occupancy::Switch);
        assert!(idle.in_switch());
        assert!(!idle.is_remote());
        assert!(!idle.is_terminal());
    }

    #[test]
    fn describe_states_maps_occupancy_when_switch_is_named() {
        let occ = <Live as DescribeStates>::describe_states();
        assert_eq!(<Live as DescribeStates>::initial(), Idle::NAME);
        assert_eq!(occ.get(Idle::NAME), Some(&Occupancy::Switch));
        assert_eq!(occ.get(Busy::NAME), Some(&Occupancy::Remote));
        assert_eq!(occ.get(Done::NAME), Some(&Occupancy::Terminal));
    }
}

#[allow(dead_code)]
mod occupancy_two_switches {
    use crate::typestate::{DescribeStates, prelude::*};

    make_states!(Live { Idle, Hold; Busy, Done } switch Idle | Hold, terminal Done);
    on_receive!(Idle as IdleIn {});
    on_receive!(Hold as HoldIn {});
    on_receive!(Busy as BusyIn {});
    on_receive!(Done as DoneIn {});

    #[test]
    fn every_listed_switch_is_switch() {
        let idle: Live = initial_state::<Idle>().into();
        let hold: Live = initial_state::<Hold>().into();
        assert!(idle.in_switch());
        assert!(hold.in_switch());
        assert!(!idle.is_terminal());
        let occ = <Live as DescribeStates>::describe_states();
        assert_eq!(occ.get(Idle::NAME), Some(&Occupancy::Switch));
        assert_eq!(occ.get(Hold::NAME), Some(&Occupancy::Switch));
        assert_eq!(occ.get(Busy::NAME), Some(&Occupancy::Remote));
        assert_eq!(occ.get(Done::NAME), Some(&Occupancy::Terminal));
        assert_eq!(<Live as DescribeStates>::initial(), Idle::NAME);
    }
}

#[allow(dead_code)]
mod occupancy_switch_only {
    use crate::typestate::{DescribeStates, prelude::*};

    make_states!(Live { Start; RemoteSt } switch Start);
    on_receive!(Start as StartIn {});
    on_receive!(RemoteSt as RemoteStIn {});

    #[test]
    fn unnamed_terminal_is_remote() {
        let occ = <Live as DescribeStates>::describe_states();
        assert_eq!(occ.get(Start::NAME), Some(&Occupancy::Switch));
        assert_eq!(occ.get(RemoteSt::NAME), Some(&Occupancy::Remote));
        assert_eq!(occ.len(), 2);
    }
}

#[allow(dead_code)]
mod extract_graph {
    use super::{rem, send, then};
    use crate::typestate::{DescribeAst, Occupancy, OnReceive, prelude::*};

    define_role_tag!(Peer);

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Ping;
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Pong;

    make_states!(Live { Idle; Busy, Done } switch Idle, terminal Done);

    on_receive!(Idle as IdleIn {
        Ping => { Send<Peer, u8> => Busy }
        Pong => { Done }
    });
    on_receive!(Busy as BusyIn {
        Ping => { Wait => Idle }
    });
    on_receive!(Done as DoneIn {});

    #[test]
    fn extracts_remainders_occupancy_and_empty_done() {
        let g = Live::type_graph();
        assert_eq!(g.initial, Idle::NAME);
        assert_eq!(g.states, std::collections::BTreeSet::from([Busy::NAME, Done::NAME, Idle::NAME]));
        assert_eq!(g.occupancy.get(Idle::NAME), Some(&Occupancy::Switch));
        assert_eq!(g.occupancy.get(Busy::NAME), Some(&Occupancy::Remote));
        assert_eq!(g.occupancy.get(Done::NAME), Some(&Occupancy::Terminal));
        assert_eq!(g.receives[Idle::NAME].get("Ping"), Some(&rem(vec![then(vec![vec![send("Peer", "u8")]], "Busy")])));
        assert_eq!(
            g.receives[Idle::NAME].get("Pong"),
            Some(&<<Idle as OnReceive<Pong>>::Then as DescribeAst>::describe_ast())
        );
        assert_eq!(
            g.receives[Busy::NAME].get("Ping"),
            Some(&<<Busy as OnReceive<Ping>>::Then as DescribeAst>::describe_ast())
        );
        assert!(g.receives[Done::NAME].is_empty());
    }
}

#[allow(dead_code)]
mod two_initial {
    use crate::typestate::prelude::*;

    make_states!(Live { Alpha, Beta; Done });
    on_receive!(Alpha as AlphaIn {});
    on_receive!(Beta as BetaIn {});
    on_receive!(Done as DoneIn {});

    #[test]
    fn initial_is_first_name_before_semicolon() {
        let g = Live::type_graph();
        assert_eq!(g.initial, Alpha::NAME);
        assert!(g.receives[Alpha::NAME].is_empty());
        assert!(g.receives[Beta::NAME].is_empty());
        assert!(g.receives[Done::NAME].is_empty());
        assert!(g.occupancy.is_empty());
    }
}

mod selectable {

    use super::*;
    use crate::{BoxFuture, ExternalEffectAPI, Resources, SendData, typestate::prelude::*};

    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    struct SomeEffect;

    impl ExternalEffectAPI for SomeEffect {
        type Response = ();

        fn run(self: Box<Self>, _resources: Resources) -> BoxFuture<'static, Box<dyn SendData>> {
            self.wrap_sync(())
        }
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Lead;
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Tick;
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Kick;
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Stop;
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct RepeatStop;

    make_states!(Live { Idle; Done });
    const _: Option<Live> = None;

    on_receive!(Idle as IdleIn {
        Tick => { Clock => Done }
        Go => { External<SomeEffect> => Done }
        Kick => { Detach<SomeEffect> => Done }
        Lead => { Schedule<Lead> => Done }
        Stop => { CancelSchedule => Done }
        RepeatStop => { Repeat<CancelSchedule> => Done }
    });
    on_receive!(Done as DoneIn {});

    #[test]
    fn describe_clock_remainder() {
        assert_eq!(
            describe_receive::<Idle, Tick>(),
            format!("Idle + Receive<{}> → Clock => Done", std::any::type_name::<Tick>())
        );
    }

    #[test]
    fn describe_external_remainder() {
        assert_eq!(
            describe_receive::<Idle, Go>(),
            format!(
                "Idle + Receive<{}> → External<{}> => Done",
                std::any::type_name::<Go>(),
                std::any::type_name::<SomeEffect>()
            )
        );
    }

    #[test]
    fn describe_detach_remainder() {
        assert_eq!(
            describe_receive::<Idle, Kick>(),
            format!(
                "Idle + Receive<{}> → Detach<{}> => Done",
                std::any::type_name::<Kick>(),
                std::any::type_name::<SomeEffect>()
            )
        );
    }

    #[test]
    fn describe_schedule_remainder() {
        assert_eq!(
            describe_receive::<Idle, Lead>(),
            format!(
                "Idle + Receive<{}> → Schedule<{}> => Done",
                std::any::type_name::<Lead>(),
                std::any::type_name::<Lead>()
            )
        );
    }

    #[test]
    fn describe_cancel_schedule_remainder() {
        assert_eq!(
            describe_receive::<Idle, Stop>(),
            format!("Idle + Receive<{}> → CancelSchedule => Done", std::any::type_name::<Stop>())
        );
    }

    #[test]
    fn describe_repeat_cancel_schedule_remainder() {
        assert_eq!(
            describe_receive::<Idle, RepeatStop>(),
            format!("Idle + Receive<{}> → Repeat<CancelSchedule> => Done", std::any::type_name::<RepeatStop>())
        );
    }

    #[test]
    fn clock_is_required_before_finish() {
        type Rem = Choice<(Then<Par<((Clock,),)>, Idle>,)>;
        fn assert_selects<R: Select<Clock, I>, I>() {}
        assert_selects::<Rem, _>();
        assert_eq!(describe::<Rem>(), "Clock => Idle");
    }

    #[test]
    fn cancel_schedule_is_required_before_finish() {
        type Rem = Choice<(Then<Par<((CancelSchedule,),)>, Idle>,)>;
        fn assert_selects<R: Select<CancelSchedule, I>, I>() {}
        assert_selects::<Rem, _>();
        assert_eq!(describe::<Rem>(), "CancelSchedule => Idle");
    }
}
