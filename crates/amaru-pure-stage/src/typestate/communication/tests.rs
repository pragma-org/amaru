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

//! End-to-end communication projection tests.
//!
//! Each case declares a typestate, projects it, and either matches a session
//! spec or panics with a specific message.

use super::{CommunicationProjection, project_communication};
use crate::{Cfsm, Direction, Label, SessionSpec, session::Agency, typestate::TypeGraph};

fn project<const W: usize, const T: usize>(
    types: &TypeGraph,
    wire: [&dyn crate::typestate::MessageLabel; W],
    targets: [&dyn crate::typestate::RoleTagApi; T],
) -> Cfsm {
    project_communication(types, &CommunicationProjection::new(wire, targets))
}

fn check(graph: Cfsm, spec: Cfsm) {
    graph.assert_structurally_eq(&spec);
}

fn terminal(name: &'static str) -> Cfsm {
    let mut spec = SessionSpec::default();
    spec.start(name);
    spec.project(Agency::Initiator)
}

/// `session_spec!` gives each state one agency. Flip listed messages to receives
/// when the projected graph both sends and receives on the same state.
fn with_receives(mut spec: Cfsm, messages: &[&'static str]) -> Cfsm {
    for state in spec.states.values_mut() {
        let edges = &mut state.transitions;
        let flips: Vec<_> = edges
            .iter()
            .filter(|(label, _)| label.direction == Direction::Send && messages.contains(&label.message))
            .map(|(label, dest)| (*label, *dest))
            .collect();
        for (label, dest) in flips {
            edges.remove(&label);
            edges.insert(Label { direction: Direction::Recv, message: label.message }, dest);
        }
    }
    spec
}

mod silent_step {
    use super::*;
    use crate::typestate::prelude::*;

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;
    make_states!(Live { Idle; Done });
    on_receive!(Idle as IdleIn { Go => { Done } });
    on_receive!(Done as DoneIn {});

    #[test]
    fn silent_step_collapses_to_the_initial_state() {
        check(project(&Live::type_graph(), [], []), terminal("Idle"));
    }
}

mod silent_chain {
    use super::*;
    use crate::typestate::prelude::*;

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Tick;
    make_states!(Live { Idle; Mid, Done });
    on_receive!(Idle as IdleIn { Go => { Mid } });
    on_receive!(Mid as MidIn { Tick => { Done } });
    on_receive!(Done as DoneIn {});

    #[test]
    fn silent_chain_collapses_to_the_initial_state() {
        check(project(&Live::type_graph(), [], []), terminal("Idle"));
    }
}

mod silent_meet {
    use super::*;
    use crate::typestate::prelude::*;

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Tick;
    make_states!(Live { Idle; Left, Right });
    on_receive!(Idle as IdleIn {
        Go => { Left }
        Tick => { Right }
    });
    on_receive!(Left as LeftIn {});
    on_receive!(Right as RightIn {});

    #[test]
    fn silent_branches_that_meet_collapse_together() {
        check(project(&Live::type_graph(), [], []), terminal("Idle"));
    }
}

mod silent_repeat {
    use super::*;
    use crate::typestate::prelude::*;

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;
    make_states!(Live { Idle; Done });
    on_receive!(Idle as IdleIn { Go => { Repeat<SetTimeout> => Done } });
    on_receive!(Done as DoneIn {});

    #[test]
    fn repeat_of_a_silent_effect_collapses() {
        check(project(&Live::type_graph(), [], []), terminal("Idle"));
    }
}

mod wire_send {
    use super::*;
    use crate::typestate::prelude::*;

    define_role_tag!(Peer);
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;
    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Message { Ping, Unused }
    }
    make_states!(Live { Idle; Done });
    on_receive!(Idle as IdleIn { Go => { Send<Peer, Ping> => Done } });
    on_receive!(Done as DoneIn {});

    #[test]
    fn wire_send_reaches_the_next_state() {
        let spec = session_spec! {
            Message unused [Unused];
            [*] --> Idle
            Idle --> Done: Ping
            note left of Idle: Initiator
        };
        check(project(&Live::type_graph(), [Ping::LABEL], [&Peer]), spec.project(Agency::Initiator));
    }
}

mod send_self_loop {
    use super::*;
    use crate::typestate::prelude::*;

    define_role_tag!(Peer);
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;
    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Message { Ping, Unused }
    }
    make_states!(Live { Idle; Done });
    on_receive!(Idle as IdleIn { Go => { Send<Peer, Ping> => Idle } });
    on_receive!(Done as DoneIn {});

    #[test]
    fn send_back_to_the_same_state_is_a_self_loop() {
        let spec = session_spec! {
            Message unused [Unused];
            [*] --> Idle
            Idle --> Idle: Ping
            note left of Idle: Initiator
        };
        check(project(&Live::type_graph(), [Ping::LABEL], [&Peer]), spec.project(Agency::Initiator));
    }
}

mod two_sends_same_dest {
    use super::*;
    use crate::typestate::prelude::*;

    define_role_tag!(Peer);
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Tick;
    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Message { Ping, Pong }
    }
    make_states!(Live { Idle; Done });
    on_receive!(Idle as IdleIn {
        Go => { Send<Peer, Ping> => Done }
        Tick => { Send<Peer, Pong> => Done }
    });
    on_receive!(Done as DoneIn {});

    #[test]
    fn two_sends_can_share_the_next_state() {
        let spec = session_spec! {
            Message;
            [*] --> Idle
            Idle --> Done: Ping
            Idle --> Done: Pong
            note left of Idle: Initiator
        };
        check(project(&Live::type_graph(), [Ping::LABEL, Pong::LABEL], [&Peer]), spec.project(Agency::Initiator));
    }
}

mod reused_send {
    use super::*;
    use crate::typestate::prelude::*;

    define_role_tag!(Peer);
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Tick;
    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Message { Ping, Unused }
    }
    make_states!(Live { Idle; Done });
    on_receive!(Idle as IdleIn {
        Go => { Send<Peer, Ping> => Done }
        Tick => { Send<Peer, Ping> => Done }
    });
    on_receive!(Done as DoneIn {});

    #[test]
    fn the_same_send_label_is_reused() {
        let spec = session_spec! {
            Message unused [Unused];
            [*] --> Idle
            Idle --> Done: Ping
            note left of Idle: Initiator
        };
        check(project(&Live::type_graph(), [Ping::LABEL], [&Peer]), spec.project(Agency::Initiator));
    }
}

mod same_label_split {
    use super::*;
    use crate::typestate::prelude::*;

    define_role_tag!(Peer);
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Tick;
    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Message { Ping, Unused }
    }
    make_states!(Live { Idle; Done, NotDone });
    on_receive!(Idle as IdleIn {
        Go => { Send<Peer, Ping> => Done }
        Tick => { Send<Peer, Ping> => NotDone }
    });
    on_receive!(Done as DoneIn {});
    on_receive!(NotDone as NotDoneIn {});

    #[test]
    fn the_same_send_label_to_two_terminals_collapses() {
        let spec = session_spec! {
            Message unused [Unused];
            [*] --> Idle
            Idle --> Done: Ping
            note left of Idle: Initiator
        };
        check(project(&Live::type_graph(), [Ping::LABEL], [&Peer]), spec.project(Agency::Initiator));
    }
}

mod same_label_split_receives {
    use super::*;
    use crate::typestate::prelude::*;

    define_role_tag!(Peer);
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Tick;
    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Message { Ping, Ack, Nack }
    }
    make_states!(Live { Idle; Done, NotDone });
    on_receive!(Idle as IdleIn {
        Go => { Send<Peer, Ping> => Done }
        Tick => { Send<Peer, Ping> => NotDone }
    });
    on_receive!(Done as DoneIn { Ack => { Done } });
    on_receive!(NotDone as NotDoneIn { Nack => { NotDone } });

    #[test]
    #[should_panic(expected = "receive actions in state")]
    fn the_same_send_label_to_different_receives_panics() {
        let _ = project(&Live::type_graph(), [Ping::LABEL, Ack::LABEL, Nack::LABEL], [&Peer]);
    }
}

mod wire_receive {
    use super::*;
    use crate::typestate::prelude::*;

    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Message { Ping, Unused }
    }
    make_states!(Live { Idle; Done });
    on_receive!(Idle as IdleIn { Ping => { Done } });
    on_receive!(Done as DoneIn {});

    #[test]
    fn wire_receive_reaches_the_next_state() {
        let spec = session_spec! {
            Message unused [Unused];
            [*] --> Idle
            Idle --> Done: Ping
            note left of Idle: Responder
        };
        check(project(&Live::type_graph(), [Ping::LABEL], []), spec.project(Agency::Initiator));
    }
}

mod receive_self_loop {
    use super::*;
    use crate::typestate::prelude::*;

    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Message { Ping, Unused }
    }
    make_states!(Live { Idle; Done });
    on_receive!(Idle as IdleIn { Ping => { Idle } });
    on_receive!(Done as DoneIn {});

    #[test]
    fn wire_receive_can_loop_on_the_same_state() {
        let spec = session_spec! {
            Message unused [Unused];
            [*] --> Idle
            Idle --> Idle: Ping
            note left of Idle: Responder
        };
        check(project(&Live::type_graph(), [Ping::LABEL], []), spec.project(Agency::Initiator));
    }
}

mod receive_then_silent {
    use super::*;
    use crate::typestate::prelude::*;

    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Message { Ping, Unused }
    }
    make_states!(Live { Idle; Busy, Done });
    on_receive!(Idle as IdleIn { Ping => { Busy } });
    on_receive!(Busy as BusyIn { Ping => { Done } });
    on_receive!(Done as DoneIn {});

    #[test]
    fn wire_receive_with_no_further_wire_lands_on_the_next_state() {
        let spec = session_spec! {
            Message unused [Unused];
            [*] --> Idle
            Idle --> Busy: Ping
            Busy --> Done: Ping
            note left of Idle: Responder
            note left of Busy: Responder
        };
        check(project(&Live::type_graph(), [Ping::LABEL], []), spec.project(Agency::Initiator));
    }
}

mod receive_then_send {
    use super::*;
    use crate::typestate::prelude::*;

    define_role_tag!(Peer);
    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Message { Ping, Pong }
    }
    make_states!(Live { Idle; Done, Await });
    on_receive!(Idle as IdleIn { Ping => { Send<Peer, Pong> => Done } });
    on_receive!(Done as DoneIn {});
    on_receive!(Await as AwaitIn {});

    #[test]
    fn wire_receive_then_send_inserts_the_reply_state() {
        let spec = session_spec! {
            Message;
            [*] --> Idle
            Idle --> Await: Ping
            Await --> Done: Pong
            note left of Idle: Responder
            note left of Await: Initiator
        };
        check(project(&Live::type_graph(), [Ping::LABEL, Pong::LABEL], [&Peer]), spec.project(Agency::Initiator));
    }
}

mod send_then_receive {
    use super::*;
    use crate::typestate::prelude::*;

    define_role_tag!(Peer);
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;
    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Message { Ping, Pong }
    }
    make_states!(Live { Idle; Await, Done });
    on_receive!(Idle as IdleIn { Go => { Send<Peer, Ping> => Await } });
    on_receive!(Await as AwaitIn { Pong => { Done } });
    on_receive!(Done as DoneIn {});

    #[test]
    fn send_then_receive_is_two_states() {
        let spec = session_spec! {
            Message;
            [*] --> Idle
            Idle --> Await: Ping
            Await --> Done: Pong
            note left of Idle: Initiator
            note left of Await: Responder
        };
        check(project(&Live::type_graph(), [Ping::LABEL, Pong::LABEL], [&Peer]), spec.project(Agency::Initiator));
    }
}

mod two_receives {
    use super::*;
    use crate::typestate::prelude::*;

    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Message { Ping, Pong }
    }
    make_states!(Live { Idle; Done });
    on_receive!(Idle as IdleIn {
        Ping => { Done }
        Pong => { Done }
    });
    on_receive!(Done as DoneIn {});

    #[test]
    fn two_wire_receives_leave_the_same_state() {
        let spec = session_spec! {
            Message;
            [*] --> Idle
            Idle --> Done: Ping
            Idle --> Done: Pong
            note left of Idle: Responder
        };
        check(project(&Live::type_graph(), [Ping::LABEL, Pong::LABEL], []), spec.project(Agency::Initiator));
    }
}

mod receive_then_choice {
    use super::*;
    use crate::typestate::prelude::*;

    define_role_tag!(Peer);
    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Message { Ping, Left, Right }
    }
    make_states!(Live { Idle; Await, Done });
    on_receive!(Idle as IdleIn {
        Ping => { Send<Peer, Left> => Done | Send<Peer, Right> => Done }
    });
    on_receive!(Done as DoneIn {});
    on_receive!(Await as AwaitIn {});

    #[test]
    fn receive_then_choice_keeps_both_sends() {
        let spec = session_spec! {
            Message;
            [*] --> Idle
            Idle --> Await: Ping
            Await --> Done: Left
            Await --> Done: Right
            note left of Idle: Responder
            note left of Await: Initiator
        };
        check(
            project(&Live::type_graph(), [Ping::LABEL, Left::LABEL, Right::LABEL], [&Peer]),
            spec.project(Agency::Initiator),
        );
    }
}

mod call_response {
    use super::*;
    use crate::typestate::prelude::*;

    define_role_tag!(Peer);
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;
    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Message { Ping, Pong }
    }
    make_states!(Live { Idle; Done, Await });
    on_receive!(Idle as IdleIn { Go => { Call<Peer, Ping, Pong> => Done } });
    on_receive!(Done as DoneIn {});
    on_receive!(Await as AwaitIn {});

    #[test]
    fn call_is_a_send_then_a_receive() {
        let spec = session_spec! {
            Message;
            [*] --> Idle
            Idle --> Await: Ping
            Await --> Done: Pong
            note left of Idle: Initiator
            note left of Await: Responder
        };
        check(project(&Live::type_graph(), [Ping::LABEL, Pong::LABEL], [&Peer]), spec.project(Agency::Initiator));
    }
}

mod call_send_only {
    use super::*;
    use crate::typestate::prelude::*;

    define_role_tag!(Peer);
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;
    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Message { Ping, Sent }
    }
    make_states!(Live { Idle; Done });
    on_receive!(Idle as IdleIn { Go => { Call<Peer, Ping, Sent> => Done } });
    on_receive!(Done as DoneIn {});

    #[test]
    fn call_keeps_only_the_wire_payload() {
        let spec = session_spec! {
            Message unused [Sent];
            [*] --> Idle
            Idle --> Done: Ping
            note left of Idle: Initiator
        };
        check(project(&Live::type_graph(), [Ping::LABEL], [&Peer]), spec.project(Agency::Initiator));
    }
}

mod call_recv_only {
    use super::*;
    use crate::typestate::prelude::*;

    define_role_tag!(Peer);
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;
    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Message { LocalMsg, Pong }
    }
    make_states!(Live { Idle; Done });
    on_receive!(Idle as IdleIn { Go => { Call<Peer, LocalMsg, Pong> => Done } });
    on_receive!(Done as DoneIn {});

    #[test]
    fn call_keeps_only_the_wire_response() {
        let spec = session_spec! {
            Message unused [LocalMsg];
            [*] --> Idle
            Idle --> Done: Pong
            note left of Idle: Responder
        };
        check(project(&Live::type_graph(), [Pong::LABEL], [&Peer]), spec.project(Agency::Initiator));
    }
}

mod call_non_target {
    use super::*;
    use crate::typestate::prelude::*;

    define_role_tag!(Peer);

    define_role_tag!(Local);
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;
    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Message { Ping, Pong }
    }
    make_states!(Live { Idle; Done });
    on_receive!(Idle as IdleIn { Go => { Call<Local, Ping, Pong> => Done } });
    on_receive!(Done as DoneIn {});

    #[test]
    fn call_to_an_untracked_role_keeps_a_wire_response() {
        let spec = session_spec! {
            Message unused [Ping];
            [*] --> Idle
            Idle --> Done: Pong
            note left of Idle: Responder
        };
        check(project(&Live::type_graph(), [Ping::LABEL, Pong::LABEL], [&Peer]), spec.project(Agency::Initiator));
    }
}

mod repeat_then_exit {
    use super::*;
    use crate::typestate::prelude::*;

    define_role_tag!(Peer);
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;
    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Message { Ping, Finish }
    }
    make_states!(Live { Idle; Done });
    on_receive!(Idle as IdleIn {
        Go => { Repeat<Send<Peer, Ping>>, Send<Peer, Finish> => Done }
    });
    on_receive!(Done as DoneIn {});

    #[test]
    fn repeated_wire_send_loops_until_the_exit_send() {
        let spec = session_spec! {
            Message;
            [*] --> Idle
            Idle --> Idle: Ping
            Idle --> Done: Finish
            note left of Idle: Initiator
        };
        check(project(&Live::type_graph(), [Ping::LABEL, Finish::LABEL], [&Peer]), spec.project(Agency::Initiator));
    }
}

mod send_then_repeat {
    use super::*;
    use crate::typestate::prelude::*;

    define_role_tag!(Peer);
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;
    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Message { Ping, Pong }
    }
    make_states!(Live { Idle; Done });
    on_receive!(Idle as IdleIn {
        Go => { Send<Peer, Ping>, Repeat<Send<Peer, Pong>> => Done }
    });
    on_receive!(Done as DoneIn {});

    #[test]
    fn send_then_trailing_repeat_loops_on_the_successor() {
        let spec = session_spec! {
            Message;
            [*] --> Idle
            Idle --> Done: Ping
            Done --> Done: Pong
            note left of Idle: Initiator
            note left of Done: Initiator
        };
        check(project(&Live::type_graph(), [Ping::LABEL, Pong::LABEL], [&Peer]), spec.project(Agency::Initiator));
    }
}

mod trailing_repeat {
    use super::*;
    use crate::typestate::prelude::*;

    define_role_tag!(Peer);
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Stop;
    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Message { Ping, Finish }
    }
    make_states!(Live { Idle; Done });
    on_receive!(Idle as IdleIn {
        Go => { Repeat<Send<Peer, Ping>> => Idle }
        Stop => { Send<Peer, Finish> => Done }
    });
    on_receive!(Done as DoneIn {});

    #[test]
    fn trailing_wire_repeat_loops_on_the_same_state() {
        let spec = session_spec! {
            Message;
            [*] --> Idle
            Idle --> Idle: Ping
            Idle --> Done: Finish
            note left of Idle: Initiator
        };
        check(project(&Live::type_graph(), [Ping::LABEL, Finish::LABEL], [&Peer]), spec.project(Agency::Initiator));
    }
}

mod choice_sends {
    use super::*;
    use crate::typestate::prelude::*;

    define_role_tag!(Peer);
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;
    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Message { Left, Right }
    }
    make_states!(Live { Idle; Done });
    on_receive!(Idle as IdleIn {
        Go => { Send<Peer, Left> => Done | Send<Peer, Right> => Done }
    });
    on_receive!(Done as DoneIn {});

    #[test]
    fn choice_keeps_both_sends() {
        let spec = session_spec! {
            Message;
            [*] --> Idle
            Idle --> Done: Left
            Idle --> Done: Right
            note left of Idle: Initiator
        };
        check(project(&Live::type_graph(), [Left::LABEL, Right::LABEL], [&Peer]), spec.project(Agency::Initiator));
    }
}

mod choice_destinations {
    use super::*;
    use crate::typestate::prelude::*;

    define_role_tag!(Peer);
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;
    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Message { Left, Right }
    }
    make_states!(Live { Idle; LeftDone, RightDone });
    on_receive!(Idle as IdleIn {
        Go => { Send<Peer, Left> => LeftDone | Send<Peer, Right> => RightDone }
    });
    on_receive!(LeftDone as LeftDoneIn {});
    on_receive!(RightDone as RightDoneIn {});

    #[test]
    fn choice_can_reach_different_states() {
        let spec = session_spec! {
            Message;
            [*] --> Idle
            Idle --> LeftDone: Left
            Idle --> RightDone: Right
            note left of Idle: Initiator
        };
        check(project(&Live::type_graph(), [Left::LABEL, Right::LABEL], [&Peer]), spec.project(Agency::Initiator));
    }
}

mod matching_join {
    use super::*;
    use crate::typestate::prelude::*;

    define_role_tag!(Peer);
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Stop;
    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Message { Ping, Unused }
    }
    make_states!(Live { Idle; Drain, Done, Reply });
    on_receive!(Idle as IdleIn {
        Ping => { Send<Peer, Ping> => Done }
        Stop => { Drain }
    });
    on_receive!(Drain as DrainIn {
        Ping => { Send<Peer, Ping> => Done }
        Stop => { Drain }
    });
    on_receive!(Done as DoneIn {});
    on_receive!(Reply as ReplyIn {});

    #[test]
    fn silent_join_keeps_the_shared_receive_and_unions_sends() {
        let spec = session_spec! {
            Message unused [Unused];
            [*] --> Idle
            Idle --> Reply: Ping
            Reply --> Done: Ping
            note left of Idle: Responder
            note left of Reply: Initiator
        };
        check(project(&Live::type_graph(), [Ping::LABEL], [&Peer]), spec.project(Agency::Initiator));
    }
}

mod silent_then_send {
    use super::*;
    use crate::typestate::prelude::*;

    define_role_tag!(Peer);
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Tick;
    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Message { Ping, Unused }
    }
    make_states!(Live { Idle; Mid, Done });
    on_receive!(Idle as IdleIn { Go => { Mid } });
    on_receive!(Mid as MidIn { Tick => { Send<Peer, Ping> => Done } });
    on_receive!(Done as DoneIn {});

    #[test]
    fn silent_join_unions_a_later_send_onto_the_leader() {
        let spec = session_spec! {
            Message unused [Unused];
            [*] --> Idle
            Idle --> Done: Ping
            note left of Idle: Initiator
        };
        check(project(&Live::type_graph(), [Ping::LABEL], [&Peer]), spec.project(Agency::Initiator));
    }
}

mod collapse_new_tau {
    use super::*;
    use crate::typestate::prelude::*;

    define_role_tag!(Peer);
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Stop;
    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Message { Ping, Unused }
    }
    make_states!(Live { Idle; Drain, Done, Other });
    on_receive!(Idle as IdleIn {
        Stop => { Drain }
        Go => { Send<Peer, Ping> => Done }
    });
    on_receive!(Drain as DrainIn {
        Go => { Send<Peer, Ping> => Other }
    });
    on_receive!(Done as DoneIn {});
    on_receive!(Other as OtherIn {});

    #[test]
    fn joining_two_destinations_of_one_label_needs_another_collapse() {
        let spec = session_spec! {
            Message unused [Unused];
            [*] --> Idle
            Idle --> Done: Ping
            note left of Idle: Initiator
        };
        check(project(&Live::type_graph(), [Ping::LABEL], [&Peer]), spec.project(Agency::Initiator));
    }
}

mod internal_join {
    use super::*;
    use crate::typestate::prelude::*;

    define_role_tag!(Peer);
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Tick;
    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Message { Ping, Pong }
    }
    make_states!(Live { Idle; Done } internal Step);
    on_receive!(Idle as IdleIn {
        Pong => { Idle }
        Go => { Step }
    });
    on_receive!(Step as StepIn {
        Tick => { Send<Peer, Ping> => Done }
    });
    on_receive!(Done as DoneIn {});

    #[test]
    fn internal_state_joins_without_matching_receives() {
        let spec = session_spec! {
            Message;
            [*] --> Idle
            Idle --> Idle: Pong
            Idle --> Done: Ping
            note left of Idle: Initiator
        };
        check(
            project(&Live::type_graph(), [Ping::LABEL, Pong::LABEL], [&Peer]),
            with_receives(spec.project(Agency::Initiator), &["Pong"]),
        );
    }
}

mod internal_receives {
    use super::*;
    use crate::typestate::prelude::*;

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Tick;
    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Message { Ping, Pong }
    }
    make_states!(Live { Idle; Done } internal Step, Hold);
    on_receive!(Idle as IdleIn {
        Go => { Step }
        Tick => { Hold }
    });
    on_receive!(Step as StepIn { Ping => { Done } });
    on_receive!(Hold as HoldIn { Pong => { Done } });
    on_receive!(Done as DoneIn {});

    #[test]
    fn internal_states_may_join_with_different_receives() {
        let spec = session_spec! {
            Message;
            [*] --> Idle
            Idle --> Done: Ping
            Idle --> Done: Pong
            note left of Idle: Responder
        };
        check(project(&Live::type_graph(), [Ping::LABEL, Pong::LABEL], []), spec.project(Agency::Initiator));
    }
}

mod parallel_silent_wire {
    use super::*;
    use crate::typestate::prelude::*;

    define_role_tag!(Peer);
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;
    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Message { Ping, Unused }
    }
    make_states!(Live { Idle; Done });
    on_receive!(Idle as IdleIn {
        Go => { SetTimeout | Send<Peer, Ping> => Done }
    });
    on_receive!(Done as DoneIn {});

    #[test]
    fn one_silent_parallel_branch_leaves_the_wire_send() {
        let spec = session_spec! {
            Message unused [Unused];
            [*] --> Idle
            Idle --> Done: Ping
            note left of Idle: Initiator
        };
        check(project(&Live::type_graph(), [Ping::LABEL], [&Peer]), spec.project(Agency::Initiator));
    }
}

mod dropped_effects {
    use super::*;
    use crate::typestate::prelude::*;

    define_role_tag!(Peer);
    define_role_tag!(Local);
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;
    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Message { Ping, LocalMsg }
    }
    make_states!(Live { Idle; Done });
    on_receive!(Idle as IdleIn {
        Go => { Send<Local, LocalMsg>, SetTimeout, Send<Peer, Ping> => Done }
    });
    on_receive!(Done as DoneIn {});

    #[test]
    fn non_wire_effects_and_non_target_sends_leave_only_the_wire_send() {
        let spec = session_spec! {
            Message unused [LocalMsg];
            [*] --> Idle
            Idle --> Done: Ping
            note left of Idle: Initiator
        };
        check(project(&Live::type_graph(), [Ping::LABEL, LocalMsg::LABEL], [&Peer]), spec.project(Agency::Initiator));
    }
}

mod send_any_local {
    use super::*;
    use crate::typestate::prelude::*;

    define_role_tag!(Peer);

    define_role_tag!(Local);
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;
    make_states!(Live { Idle; Done });
    on_receive!(Idle as IdleIn { Go => { SendAny<Local> => Done } });
    on_receive!(Done as DoneIn {});

    #[test]
    fn send_any_to_an_untracked_role_is_silent() {
        check(project(&Live::type_graph(), [], [&Peer]), terminal("Idle"));
    }
}

mod parallel_wire {
    use super::*;
    use crate::typestate::prelude::*;

    define_role_tag!(Peer);
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;
    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Message { Left, Right }
    }
    make_states!(Live { Idle; Done });
    on_receive!(Idle as IdleIn {
        Go => { Send<Peer, Left> | Send<Peer, Right> => Done }
    });
    on_receive!(Done as DoneIn {});

    #[test]
    #[should_panic(expected = "wire effects present in parallel branches at state Idle")]
    fn wire_in_two_parallel_branches_panics() {
        let _ = project(&Live::type_graph(), [Left::LABEL, Right::LABEL], [&Peer]);
    }
}

mod send_any {
    use super::*;
    use crate::typestate::prelude::*;

    define_role_tag!(Peer);
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;
    make_states!(Live { Idle; Done });
    on_receive!(Idle as IdleIn { Go => { SendAny<Peer> => Done } });
    on_receive!(Done as DoneIn {});

    #[test]
    #[should_panic(expected = "SendAny to tracked role Peer in state Idle")]
    fn send_any_to_a_tracked_role_panics() {
        let _ = project(&Live::type_graph(), [], [&Peer]);
    }
}

mod wide_repeat {
    use super::*;
    use crate::typestate::prelude::*;

    define_role_tag!(Peer);
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;
    make_states!(Live { Idle; Done });
    on_receive!(Idle as IdleIn {
        Go => { Repeat<Call<Peer, Ping, Pong>> => Done }
    });
    on_receive!(Done as DoneIn {});

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Ping;
    impl_label!(Ping);
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Pong;
    impl_label!(Pong);

    #[test]
    #[should_panic(expected = "Repeat contains more than one wire action in state Idle")]
    fn repeat_of_two_wire_actions_panics() {
        let _ = project(&Live::type_graph(), [Ping::LABEL, Pong::LABEL], [&Peer]);
    }
}

mod receive_mismatch {
    use super::*;
    use crate::typestate::prelude::*;

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Stop;
    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Message { Ping, Pong }
    }
    make_states!(Live { Idle; Drain });
    on_receive!(Idle as IdleIn {
        Ping => { Idle }
        Stop => { Drain }
    });
    on_receive!(Drain as DrainIn {
        Pong => { Drain }
    });

    #[test]
    #[should_panic(expected = "receive actions in state")]
    fn tau_join_of_different_receives_panics() {
        let _ = project(&Live::type_graph(), [Ping::LABEL, Pong::LABEL], []);
    }
}

mod injected_wire {
    use super::*;
    use crate::typestate::prelude::*;

    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Message { Ping, Pong }
    }
    make_states!(Live { Idle; Done } internal Step);
    on_receive!(Idle as IdleIn { Go => { Step } });
    on_receive!(Step as StepIn { Ping => { Done } });
    on_receive!(Done as DoneIn {});

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;

    #[test]
    #[should_panic(expected = "assert_structurally_eq mismatch")]
    fn wire_receive_on_an_internal_state_fails_the_spec() {
        let graph = project(&Live::type_graph(), [Ping::LABEL], []);
        graph.assert_structurally_eq(&terminal("Idle"));
    }
}

mod spec_mismatch {
    use super::*;
    use crate::typestate::prelude::*;

    define_role_tag!(Peer);
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;
    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Message { Ping, Pong }
    }
    make_states!(Live { Idle; Done });
    on_receive!(Idle as IdleIn { Go => { Send<Peer, Ping> => Done } });
    on_receive!(Done as DoneIn {});

    #[test]
    #[should_panic(expected = "labels")]
    fn missing_spec_edge_panics() {
        project(&Live::type_graph(), [Ping::LABEL], [&Peer]).assert_structurally_eq(&terminal("Idle"));
    }

    #[test]
    #[should_panic(expected = "disagrees")]
    fn crossed_destination_panics() {
        let spec = session_spec! {
            Message unused [Pong];
            [*] --> Idle
            Idle --> Idle: Ping
            note left of Idle: Initiator
        };
        project(&Live::type_graph(), [Ping::LABEL], [&Peer]).assert_structurally_eq(&spec.project(Agency::Initiator));
    }
}

mod missing_state {
    use super::*;
    use crate::typestate::prelude::*;

    define_role_tag!(Peer);
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;
    make_states!(Live { Idle; Done });
    on_receive!(Idle as IdleIn { Go => { Send<Peer, Ping> => Done } });
    on_receive!(Done as DoneIn {});

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Ping;
    impl_label!(Ping);

    #[test]
    #[should_panic(expected = "state must exist")]
    fn missing_receive_map_panics() {
        // NOTE: unreachable from a real typestate. `Live::type_graph()` records a
        // receive map for every `make_states!` state, and a remainder can only
        // name those states. This case deletes `"Done"` after the fact.
        let mut types = Live::type_graph();
        types.receives.remove("Done");
        let _ = project(&types, [Ping::LABEL], [&Peer]);
    }
}

mod leftover_tau {
    use super::*;
    use crate::typestate::prelude::*;

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;
    make_states!(Live { Idle; Done });
    on_receive!(Idle as IdleIn { Go => { Done } });
    on_receive!(Done as DoneIn {});

    #[test]
    #[should_panic(expected = "graph still has tau transitions")]
    fn without_tau_panics_when_tau_remains() {
        // NOTE: unreachable from a real typestate. `project_communication`
        // collapses tau until none remain, then calls `without_tau`. This case
        // skips that loop and converts the raw `project` graph.
        let cfg = CommunicationProjection::new([], []);
        let graph = super::super::project::project(&Live::type_graph(), &cfg);
        let _ = graph.without_tau();
    }
}

mod internal_initial {
    use super::*;
    use crate::typestate::prelude::*;

    make_states!(Live { Idle; Done });
    on_receive!(Idle as IdleIn {});
    on_receive!(Done as DoneIn {});

    #[test]
    #[should_panic(expected = "an internal state cannot be initial")]
    fn internal_initial_state_panics() {
        let mut types = Live::type_graph();
        types.internal.insert(types.initial);
        let _ = project(&types, [], []);
    }
}

mod tau_group_union {
    use super::*;
    use crate::typestate::prelude::*;

    define_role_tag!(Peer);
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct StartA;
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct StartB;
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct StartC;
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct EnterFour;
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Tick;
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Tock;
    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Message { A, B, C }
    }
    make_states!(Live { Idle; One, Two, Three, Four });
    on_receive!(Idle as IdleIn {
        StartA => { Send<Peer, A> => One }
        StartB => { Send<Peer, B> => Two }
        StartC => { Send<Peer, C> => Three }
        EnterFour => { Four }
    });
    on_receive!(One as OneIn {
        Tick => { Two }
        Tock => { Three }
    });
    on_receive!(Four as FourIn { Tick => { Two } });
    on_receive!(Two as TwoIn {});
    on_receive!(Three as ThreeIn {});

    #[test]
    fn joining_two_tau_groups_keeps_the_sends() {
        let spec = session_spec! {
            Message;
            [*] --> Idle
            Idle --> Idle: A
            Idle --> Idle: B
            Idle --> Idle: C
            note left of Idle: Initiator
        };
        check(project(&Live::type_graph(), [A::LABEL, B::LABEL, C::LABEL], [&Peer]), spec.project(Agency::Initiator));
    }
}

mod named_timeout {
    use std::time::Duration;

    use super::*;
    use crate::typestate::{StateTimeout, prelude::*};

    define_role_tag!(Peer);
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;
    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Message { Ping, Pong }
    }
    struct RecvTimeout;
    impl StateTimeout for RecvTimeout {
        const TIMEOUT: Duration = Duration::from_secs(5);
    }
    const RECV: Duration = Duration::from_secs(5);
    make_states!(Live { Idle; Busy, Done });
    on_receive!(Idle as IdleIn { Go => { Send<Peer, Ping>, SetTimeout<RecvTimeout> => Busy } });
    on_receive!(Busy as BusyIn {
        Ping => { SetTimeout<RecvTimeout> => Busy }
        Pong => { ClearTimeout<RecvTimeout> => Done }
    });
    on_receive!(Done as DoneIn {});

    fn cfg() -> CommunicationProjection {
        CommunicationProjection::new([Ping::LABEL, Pong::LABEL], [&Peer]).with_timeouts([&RecvTimeout])
    }

    #[test]
    fn named_timeout_matches_the_spec_duration() {
        let spec = session_spec! {
            Message;
            [*] --> Idle
            Idle --> Busy: Ping
            Busy --> Busy: Ping
            Busy --> Done: Pong
            note left of Idle: Initiator
            note left of Busy: Responder timeout RECV
        };
        let graph = project_communication(&Live::type_graph(), &cfg());
        let projected = spec.project(Agency::Initiator);
        graph.assert_structurally_eq(&projected);
    }
}

mod named_timeout_partial_set {
    use std::time::Duration;

    use super::*;
    use crate::typestate::{StateTimeout, prelude::*};

    define_role_tag!(Peer);
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Skip;
    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Message { Ping, Pong }
    }
    struct RecvTimeout;
    impl StateTimeout for RecvTimeout {
        const TIMEOUT: Duration = Duration::from_secs(5);
    }
    make_states!(Live { Idle; Busy, Done });
    on_receive!(Idle as IdleIn {
        Go => { Send<Peer, Ping>, SetTimeout<RecvTimeout> => Busy }
        Skip => { Send<Peer, Pong> => Busy }
    });
    on_receive!(Busy as BusyIn {});
    on_receive!(Done as DoneIn {});

    #[test]
    #[should_panic(expected = "must all set timeout")]
    fn incoming_transitions_must_agree_on_the_named_timeout() {
        let _ = project_communication(
            &Live::type_graph(),
            &CommunicationProjection::new([Ping::LABEL, Pong::LABEL], [&Peer]).with_timeouts([&RecvTimeout]),
        );
    }
}

mod tau_reachability {
    use crate::typestate::communication::{Graph, WithTau};

    #[test]
    fn tau_destination_is_reachable() {
        let mut graph = Graph::<WithTau>::new("Idle");
        let idle = graph.named_vertex("Idle");
        let dest = graph.tau(idle, None);
        assert!(graph.reachable().contains(&dest));
        graph.assert_contiguous();
    }
}

mod named_timeout_missing_clear {
    use std::time::Duration;

    use super::*;
    use crate::typestate::{StateTimeout, prelude::*};

    define_role_tag!(Peer);
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;
    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Message { Ping, Pong }
    }
    struct RecvTimeout;
    impl StateTimeout for RecvTimeout {
        const TIMEOUT: Duration = Duration::from_secs(5);
    }
    make_states!(Live { Idle; Busy, Done });
    on_receive!(Idle as IdleIn { Go => { Send<Peer, Ping>, SetTimeout<RecvTimeout> => Busy } });
    on_receive!(Busy as BusyIn { Pong => { Done } });
    on_receive!(Done as DoneIn {});

    #[test]
    #[should_panic(expected = "must clear RecvTimeout")]
    fn timed_state_must_clear_on_exit() {
        let _ = project_communication(
            &Live::type_graph(),
            &CommunicationProjection::new([Ping::LABEL, Pong::LABEL], [&Peer]).with_timeouts([&RecvTimeout]),
        );
    }
}

mod named_timeout_tau {
    use std::time::Duration;

    use super::*;
    use crate::typestate::{StateTimeout, prelude::*};

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;
    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Message { Ping, Pong }
    }
    struct RecvTimeout;
    impl StateTimeout for RecvTimeout {
        const TIMEOUT: Duration = Duration::from_secs(5);
    }
    make_states!(Live { Idle; Busy, Done });
    on_receive!(Idle as IdleIn { Go => { SetTimeout<RecvTimeout> => Busy } });
    on_receive!(Busy as BusyIn { Ping => { ClearTimeout<RecvTimeout> => Done } });
    on_receive!(Done as DoneIn {});

    #[test]
    #[should_panic(expected = "changes a timeout")]
    fn silent_transition_must_not_change_a_timeout() {
        let _ = project_communication(
            &Live::type_graph(),
            &CommunicationProjection::new([Ping::LABEL], []).with_timeouts([&RecvTimeout]),
        );
    }
}

mod named_timeout_duration {
    use std::time::Duration;

    use super::*;
    use crate::typestate::{StateTimeout, prelude::*};

    define_role_tag!(Peer);
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;
    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Message { Ping, Pong }
    }
    struct RecvTimeout;
    impl StateTimeout for RecvTimeout {
        const TIMEOUT: Duration = Duration::from_secs(5);
    }
    const OTHER: Duration = Duration::from_secs(10);
    make_states!(Live { Idle; Busy, Done });
    on_receive!(Idle as IdleIn { Go => { Send<Peer, Ping>, SetTimeout<RecvTimeout> => Busy } });
    on_receive!(Busy as BusyIn { Pong => { ClearTimeout<RecvTimeout> => Done } });
    on_receive!(Done as DoneIn {});

    #[test]
    #[should_panic(expected = "timeout")]
    fn spec_duration_must_match_the_armed_timeout() {
        let spec = session_spec! {
            Message;
            [*] --> Idle
            Idle --> Busy: Ping
            Busy --> Done: Pong
            note left of Idle: Initiator
            note left of Busy: Responder timeout OTHER
        };
        project_communication(
            &Live::type_graph(),
            &CommunicationProjection::new([Ping::LABEL, Pong::LABEL], [&Peer]).with_timeouts([&RecvTimeout]),
        )
        .assert_structurally_eq(&spec.project(Agency::Initiator));
    }
}

mod bare_timeout {
    use super::*;
    use crate::typestate::prelude::*;

    define_role_tag!(Peer);
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;
    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Message { Ping, Pong }
    }
    make_states!(Live { Idle; Busy, Done });
    on_receive!(Idle as IdleIn { Go => { Send<Peer, Ping>, SetTimeout => Busy } });
    on_receive!(Busy as BusyIn { Pong => { ClearTimeout => Done } });
    on_receive!(Done as DoneIn {});

    #[test]
    fn bare_timeout_is_not_communication() {
        let spec = session_spec! {
            Message;
            [*] --> Idle
            Idle --> Busy: Ping
            Busy --> Done: Pong
            note left of Idle: Initiator
            note left of Busy: Responder
        };
        project(&Live::type_graph(), [Ping::LABEL, Pong::LABEL], [&Peer])
            .assert_structurally_eq(&spec.project(Agency::Initiator));
    }
}

mod named_timeout_clear_then_set {
    use std::time::Duration;

    use super::*;
    use crate::typestate::{StateTimeout, prelude::*};

    define_role_tag!(Peer);
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;
    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Message { Ping, Pong, DoneMsg }
    }
    struct RecvTimeout;
    impl StateTimeout for RecvTimeout {
        const TIMEOUT: Duration = Duration::from_secs(5);
    }
    const RECV: Duration = Duration::from_secs(5);
    make_states!(Live { Idle; Busy, Streaming, Done });
    on_receive!(Idle as IdleIn { Go => { Send<Peer, Ping>, SetTimeout<RecvTimeout> => Busy } });
    on_receive!(Busy as BusyIn { Pong => { ClearTimeout<RecvTimeout>, SetTimeout<RecvTimeout> => Streaming } });
    on_receive!(Streaming as StreamingIn { DoneMsg => { ClearTimeout<RecvTimeout> => Done } });
    on_receive!(Done as DoneIn {});

    #[test]
    fn leaving_one_timed_state_can_arm_the_next() {
        let spec = session_spec! {
            Message;
            [*] --> Idle
            Idle --> Busy: Ping
            Busy --> Streaming: Pong
            Streaming --> Done: DoneMsg
            note left of Idle: Initiator
            note left of Busy: Responder timeout RECV
            note left of Streaming: Responder timeout RECV
        };
        project_communication(
            &Live::type_graph(),
            &CommunicationProjection::new([Ping::LABEL, Pong::LABEL, DoneMsg::LABEL], [&Peer])
                .with_timeouts([&RecvTimeout]),
        )
        .assert_structurally_eq(&spec.project(Agency::Initiator));
    }
}

mod named_timeout_set_then_clear {
    use std::time::Duration;

    use super::*;
    use crate::typestate::{StateTimeout, prelude::*};

    define_role_tag!(Peer);
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;
    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Message { Ping, Pong }
    }
    struct RecvTimeout;
    impl StateTimeout for RecvTimeout {
        const TIMEOUT: Duration = Duration::from_secs(5);
    }
    const RECV: Duration = Duration::from_secs(5);
    make_states!(Live { Idle; Busy, Done });
    on_receive!(Idle as IdleIn { Go => { Send<Peer, Ping>, SetTimeout<RecvTimeout> => Busy } });
    on_receive!(Busy as BusyIn { Pong => { SetTimeout<RecvTimeout>, ClearTimeout<RecvTimeout> => Done } });
    on_receive!(Done as DoneIn {});

    #[test]
    fn a_later_clear_leaves_the_destination_untimed() {
        let spec = session_spec! {
            Message;
            [*] --> Idle
            Idle --> Busy: Ping
            Busy --> Done: Pong
            note left of Idle: Initiator
            note left of Busy: Responder timeout RECV
        };
        project_communication(
            &Live::type_graph(),
            &CommunicationProjection::new([Ping::LABEL, Pong::LABEL], [&Peer]).with_timeouts([&RecvTimeout]),
        )
        .assert_structurally_eq(&spec.project(Agency::Initiator));
    }
}

mod named_timeout_self_loop_clear {
    use std::time::Duration;

    use super::*;
    use crate::typestate::{StateTimeout, prelude::*};

    define_role_tag!(Peer);
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;
    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Message { Ping, Pong }
    }
    struct RecvTimeout;
    impl StateTimeout for RecvTimeout {
        const TIMEOUT: Duration = Duration::from_secs(5);
    }
    make_states!(Live { Idle; Busy });
    on_receive!(Idle as IdleIn { Go => { Send<Peer, Ping>, SetTimeout<RecvTimeout> => Busy } });
    on_receive!(Busy as BusyIn { Pong => { ClearTimeout<RecvTimeout> => Busy } });

    #[test]
    #[should_panic(expected = "cancels timeout RecvTimeout without resetting it")]
    fn self_loop_must_not_only_clear() {
        let _ = project_communication(
            &Live::type_graph(),
            &CommunicationProjection::new([Ping::LABEL, Pong::LABEL], [&Peer]).with_timeouts([&RecvTimeout]),
        );
    }
}

mod named_timeout_choice_disagrees {
    use std::time::Duration;

    use super::*;
    use crate::typestate::{StateTimeout, prelude::*};

    define_role_tag!(Peer);
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Go;
    define_messages! {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Message { Ping, Pong }
    }
    struct RecvTimeout;
    impl StateTimeout for RecvTimeout {
        const TIMEOUT: Duration = Duration::from_secs(5);
    }
    make_states!(Live { Idle; Busy, Done });
    on_receive!(Idle as IdleIn { Go => { Send<Peer, Ping>, SetTimeout<RecvTimeout> => Busy } });
    on_receive!(Busy as BusyIn {
        Pong => {
            ClearTimeout<RecvTimeout> => Done
            | Terminate => Done
        }
    });
    on_receive!(Done as DoneIn {});

    #[test]
    #[should_panic(expected = "conflicting timeout actions")]
    fn alternatives_that_share_an_edge_must_agree_on_timeouts() {
        let _ = project_communication(
            &Live::type_graph(),
            &CommunicationProjection::new([Ping::LABEL, Pong::LABEL], [&Peer]).with_timeouts([&RecvTimeout]),
        );
    }
}
