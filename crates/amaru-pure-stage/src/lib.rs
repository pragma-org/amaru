// Copyright 2025 PRAGMA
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

#![feature(generic_const_exprs, const_type_name, unsized_const_params, adt_const_params)]
#![allow(incomplete_features)]
#![deny(clippy::future_not_send)]

#[cfg(all(not(target_family = "wasm"), not(target_arch = "riscv32")))]
const _: () = amaru_deps::AMARU_DEPS_USED;

pub mod drop_guard;
pub use effect::EFFECT_SPAN_TARGET;
mod duration_dist;
mod effect;
mod effect_box;
mod logging;
mod output;
mod receiver;
mod resources;
mod sender;
pub mod serde;
pub mod stage_ref;
mod stagegraph;
mod time;
mod timeouts;
pub mod tokio;
pub mod trace_buffer;
pub mod trace_match;
mod types;

#[macro_use]
mod session_macros;
pub mod network;
pub mod session;
pub mod simulation;
pub mod typestate;

pub use duration_dist::DurationDist;
pub use effect::{
    CallAdmission, CallNotAdmitted, CallTimeout, Effect, Effects, ExternalEffect, ExternalEffectAPI, ScheduleIds,
    StageResponse, TrySend, UnknownExternalEffect,
};
pub use network::{NetworkProjectError, NetworkProjection, project_network};
pub use output::OutputEffect;
pub use receiver::Receiver;
pub use resources::{Resources, WeakResources};
pub use sender::{CallError, SendError, Sender};
pub use serde::{
    DeserializerGuard, DeserializerGuards, serialize_external_effect::register_effect_deserializer,
    serialize_send_data::register_data_deserializer,
};
pub use session::{
    Agency, Cfsm, Direction, Label, ProjectError, ProjectionConfig, SessionSpec, TimeoutError, Vertex, assert_projects,
    assert_wire_inputs_cover_receives, check_timeouts, project,
};
pub use stage_ref::{StageBuildRef, StageRef};
pub use stagegraph::{ScheduleId, StageGraph, StageGraphRunning, stage_name};
pub use time::{Clock, EPOCH, Instant};
pub use trace_buffer::TerminationReason;
pub use trace_match::{
    Detached, MatchSrc, TraceMatch, assert_effect_match, assert_trace_contains, assert_trace_does_not_contain,
    assert_trace_match, assert_trace_match_filter, assert_trace_no_clock, tm_add_stage, tm_call, tm_clock,
    tm_clock_between, tm_effect, tm_external_effect, tm_external_effect_any, tm_external_effect_any_match,
    tm_external_effect_match, tm_input, tm_resume, tm_resume_external, tm_resume_external_match, tm_resume_try_send,
    tm_resume_unit, tm_send, tm_state, tm_terminate, tm_terminated, tm_try_send, tm_try_send_match, tm_try_send_type,
    tm_wire_stage,
};
pub use types::{
    BLACKHOLE_NAME, BoxFuture, DEFAULT_MAILBOX_SIZE, Name, OrTerminateWith, PRIORITY_MAILBOX_SIZE, SendData,
    TryInStage, Void, err, warn,
};
pub use typetag;
