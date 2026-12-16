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

//! Lock-step chain-sync initiator.
//!
//! One instance is the Ouroboros client: `Idle`, `Intersect`, `CanAwait`,
//! `MustReply`, and [`StDone`]. The in-flight counter on the previous machine
//! (`CanAwait(n)` / `MustReply(n)`) is not a state here. A pipelined handler
//! runs one instance per outstanding `RequestNext`, as block-fetch does.
//! `IntersectFound` therefore does not itself emit `RequestNext(PIPELINE_DEPTH)`.
//! That burst is N later `RequestNext` inputs, one per instance. The old
//! transition sent ten wire requests and recorded `CanAwait(1)`.
//!
//! [`Done`] is the internal stop (`InitiatorMessage::Done` from `track_peers`
//! or the connection). Every state accepts it. It never sends on the wire.
//! From a live state it enters the matching drain state. Drain states still
//! take the reply that is already in flight, and they accept [`AskRequestNext`]
//! and [`AskFindIntersect`] with no effects, so a later request is not an error
//! and does not open another exchange. Nothing new is sent back to `track_peers`.
//!
//! Local commands and notices use their own names. [`AskFindIntersect`] sends wire
//! [`FindIntersect`]; [`NoteRollForward`] tells `track_peers` about wire [`RollForward`].
//! Those alphabets do not share names.
//!
//! [`MsgDone`] is sent only from client agency, by [`Shutdown`]: from [`Idle`]
//! when nothing is in flight, or from [`DrainIdle`] once the in-flight reply
//! has landed. One `Shutdown` sends one `MsgDone`. The terminal state is
//! [`StDone`] because [`Done`] is the internal request.

use amaru_pure_stage::{define_messages, define_role_tag, impl_label, make_states, on_receive, typestate::prelude::*};

use crate::{
    mux::Sent,
    protocol::{Pull, ToMux, WantNext},
};

define_role_tag!(pub ToPeer);
define_role_tag!(pub ToTrackPeers);

// Alphabet for the session spec. The running initiator still speaks `messages::Message`.
define_messages! {
    #[allow(dead_code)]
    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    pub enum Message {
        FindIntersect,
        RequestNext,
        MsgDone,
        AwaitReply,
        RollForward,
        RollBackward,
        IntersectFound,
        IntersectNotFound,
    }
}

/// Internal stop. Today's `InitiatorMessage::Done`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Done;

impl_label!(Done);

/// Send one wire `MsgDone`. Not a `track_peers` message: the handler fires it
/// when this instance has client agency and the pipeline has drained.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shutdown;

impl_label!(Shutdown);

/// Local request to send wire [`FindIntersect`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AskFindIntersect;

impl_label!(AskFindIntersect);

/// Local request to send wire [`RequestNext`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AskRequestNext;

impl_label!(AskRequestNext);

/// Notice to `track_peers` that the peer sent [`IntersectFound`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoteIntersectFound;

/// Notice to `track_peers` that the peer sent [`IntersectNotFound`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoteIntersectNotFound;

/// Notice to `track_peers` that the peer sent [`RollForward`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoteRollForward;

/// Notice to `track_peers` that the peer sent [`RollBackward`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoteRollBackward;

make_states!(pub Proto {
    Idle;
    Intersect, CanAwait, MustReply,
    DrainIntersect, DrainCanAwait, DrainMustReply, DrainIdle,
    StDone
} switch Idle | DrainIdle, terminal StDone);

on_receive!(Idle as IdleIn {
    AskFindIntersect => { Call<ToPeer, FindIntersect, Sent> => Intersect }
    AskRequestNext => { Call<ToPeer, RequestNext, Sent> => CanAwait }
    Shutdown => { Call<ToPeer, MsgDone, Sent>, Terminate => StDone }
    Done => { DrainIdle }
});

on_receive!(Intersect as IntersectIn {
    Pull => { Send<ToMux, WantNext> => Intersect }
    IntersectFound => { Send<ToTrackPeers, NoteIntersectFound> => Idle }
    IntersectNotFound => { Send<ToTrackPeers, NoteIntersectNotFound> => Idle }
    Done => { DrainIntersect }
});

on_receive!(CanAwait as CanAwaitIn {
    Pull => { Send<ToMux, WantNext> => CanAwait }
    AwaitReply => { Send<ToMux, WantNext> => MustReply }
    RollForward => { Send<ToTrackPeers, NoteRollForward> => Idle }
    RollBackward => { Send<ToTrackPeers, NoteRollBackward> => Idle }
    Done => { DrainCanAwait }
});

on_receive!(MustReply as MustReplyIn {
    RollForward => { Send<ToTrackPeers, NoteRollForward> => Idle }
    RollBackward => { Send<ToTrackPeers, NoteRollBackward> => Idle }
    Done => { DrainMustReply }
});

on_receive!(DrainIntersect as DrainIntersectIn {
    Pull => { Send<ToMux, WantNext> => DrainIntersect }
    IntersectFound => { Send<ToTrackPeers, NoteIntersectFound> => DrainIdle }
    IntersectNotFound => { Send<ToTrackPeers, NoteIntersectNotFound> => DrainIdle }
    Done => { DrainIntersect }
    AskRequestNext => { DrainIntersect }
    AskFindIntersect => { DrainIntersect }
});

on_receive!(DrainCanAwait as DrainCanAwaitIn {
    Pull => { Send<ToMux, WantNext> => DrainCanAwait }
    AwaitReply => { Send<ToMux, WantNext> => DrainMustReply }
    RollForward => { Send<ToTrackPeers, NoteRollForward> => DrainIdle }
    RollBackward => { Send<ToTrackPeers, NoteRollBackward> => DrainIdle }
    Done => { DrainCanAwait }
    AskRequestNext => { DrainCanAwait }
    AskFindIntersect => { DrainCanAwait }
});

on_receive!(DrainMustReply as DrainMustReplyIn {
    RollForward => { Send<ToTrackPeers, NoteRollForward> => DrainIdle }
    RollBackward => { Send<ToTrackPeers, NoteRollBackward> => DrainIdle }
    Done => { DrainMustReply }
    AskRequestNext => { DrainMustReply }
    AskFindIntersect => { DrainMustReply }
});

on_receive!(DrainIdle as DrainIdleIn {
    AskRequestNext => { DrainIdle }
    AskFindIntersect => { DrainIdle }
    Done => { DrainIdle }
    Shutdown => { Call<ToPeer, MsgDone, Sent>, Terminate => StDone }
});

on_receive!(StDone as StDoneIn {
    AskRequestNext => { StDone }
    AskFindIntersect => { StDone }
    Done => { StDone }
});
