#![expect(clippy::expect_used)]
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

#[cfg(not(target_arch = "riscv32"))]
use std::sync::atomic::AtomicU64;
use std::{
    any::{Any, type_name},
    borrow::Borrow,
    fmt::{Debug, Display, Formatter},
    future,
    marker::PhantomData,
    sync::Arc,
    time::Duration,
};

use cbor4ii::{core::Value, serde::from_slice};
use parking_lot::Mutex;
#[cfg(target_arch = "riscv32")]
use parking_lot::Mutex;
use serde::de::DeserializeOwned;
use tracing::Instrument;

use crate::{
    BLACKHOLE_NAME, BoxFuture, DurationDist, Instant, Name, Resources, ScheduleId, SendData, StageBuildRef, StageRef,
    effect_box::{EffectBox, airlock_effect},
    serde::{NoDebug, SendDataValue, never, to_cbor},
    simulation::Transition,
    time::Clock,
    timeouts::TimeoutKey,
    trace_buffer::TraceBuffer,
    types::Void,
    typestate::{DynamicTimeout, StateTimeout},
};

/// A handle for performing effects on the current stage.
///
/// This is used to send messages to other stages, wait for durations, and call other stages.
///
/// The [`StageRef`] is used to obtain a reference to the current stage, which can be used
/// in messages sent to other stages.
pub struct Effects<M> {
    me: StageRef<M>,
    effect: EffectBox,
    clock: Arc<dyn Clock + Send + Sync>,
    global_epoch_offset: Duration,
    resources: Resources,
    schedule_ids: ScheduleIds,
    trace_buffer: Arc<Mutex<TraceBuffer>>,
    /// Builder default copied onto stages this one wires up. Not this stage's own capacity.
    mailbox_size: usize,
}

impl<M> Clone for Effects<M> {
    fn clone(&self) -> Self {
        Self {
            me: self.me.clone(),
            effect: self.effect.clone(),
            schedule_ids: self.schedule_ids.clone(),
            clock: self.clock.clone(),
            global_epoch_offset: self.global_epoch_offset,
            resources: self.resources.clone(),
            trace_buffer: self.trace_buffer.clone(),
            mailbox_size: self.mailbox_size,
        }
    }
}

impl<M> Debug for Effects<M> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Effects").field("me", &self.me).field("effect", &self.effect).finish()
    }
}

impl<M: SendData> Effects<M> {
    #[expect(clippy::too_many_arguments)]
    pub(crate) fn new(
        me: StageRef<M>,
        effect: EffectBox,
        clock: Arc<dyn Clock + Send + Sync>,
        global_epoch_offset: Duration,
        resources: Resources,
        schedule_ids: ScheduleIds,
        trace_buffer: Arc<Mutex<TraceBuffer>>,
        mailbox_size: usize,
    ) -> Self {
        Self { me, effect, clock, global_epoch_offset, resources, schedule_ids, trace_buffer, mailbox_size }
    }

    /// Obtain a reference to the current stage.
    ///
    /// This is useful for sending to other stages that may want to send or call back.
    pub fn me(&self) -> StageRef<M> {
        self.me.clone()
    }

    /// Obtain a reference to the current stage.
    ///
    /// Returns a borrowed reference without cloning. Use this e.g. when sending a
    /// message to the current stage. For owned access, see [`me()`](Self::me).
    pub fn me_ref(&self) -> &StageRef<M> {
        &self.me
    }

    /// Return an erased version of Effects to be used when a self reference is not necessary.
    pub fn erase(&self) -> Effects<Void> {
        let me = StageRef::new(self.me.name().clone());
        let me = match self.me.extra().cloned() {
            Some(extra) => me.with_extra(extra),
            None => me,
        };
        Effects {
            me,
            effect: self.effect.clone(),
            clock: self.clock.clone(),
            global_epoch_offset: self.global_epoch_offset,
            resources: self.resources.clone(),
            schedule_ids: self.schedule_ids.clone(),
            trace_buffer: self.trace_buffer.clone(),
            mailbox_size: self.mailbox_size,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ScheduleIds {
    #[cfg(not(target_arch = "riscv32"))]
    counter: Arc<AtomicU64>,
    #[cfg(target_arch = "riscv32")]
    counter: Arc<parking_lot::Mutex<u64>>,
}

impl Default for ScheduleIds {
    fn default() -> Self {
        Self::new()
    }
}

impl ScheduleIds {
    pub fn new() -> Self {
        Self::starting_at(0)
    }

    /// Ids for simulator bookkeeping that stages never observe.
    ///
    /// The counter starts in the high half of `u64` so these ids cannot collide
    /// with ids handed out by [`Self::new`].
    pub(crate) fn internal() -> Self {
        Self::starting_at(1_u64 << 63)
    }

    fn starting_at(start: u64) -> Self {
        Self {
            #[cfg(not(target_arch = "riscv32"))]
            counter: Arc::new(AtomicU64::new(start)),
            #[cfg(target_arch = "riscv32")]
            counter: Arc::new(parking_lot::Mutex::new(start)),
        }
    }

    pub fn next_at(&self, instant: Instant) -> ScheduleId {
        #[cfg(not(target_arch = "riscv32"))]
        let id = self.counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        #[cfg(target_arch = "riscv32")]
        let id = {
            let mut guard = self.counter.lock();
            let id = *guard;
            *guard += 1;
            id
        };
        ScheduleId::new(id, instant)
    }
}

/// Token for [`CallAdmission::TimedOut`].
///
/// The request was admitted, then the deadline passed. It stays queued. A later
/// receive may use this token to allow termination.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CallTimeout;

impl CallTimeout {
    /// The value a caller observes as [`CallAdmission::TimedOut`]: the request was admitted,
    /// then the deadline passed. The request stays queued. A late reply is ignored.
    pub(crate) fn boxed() -> Box<dyn SendData> {
        Box::new(Self)
    }
}

/// Token for [`CallAdmission::NotAdmitted`].
///
/// The deadline fired before admission. The request is never delivered. A later
/// receive may use this token to open the follow-up transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CallNotAdmitted;

impl CallNotAdmitted {
    pub(crate) fn boxed() -> Box<dyn SendData> {
        Box::new(Self)
    }
}

/// Result of [`Effects::try_send`].
///
/// See that method for how each variant is chosen, including blackhole, self-send,
/// capacity zero, and parked senders.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TrySend {
    /// The message is in the destination mailbox, or was handed straight to a waiting receiver.
    Queued,
    /// Not admitted, and will not be admitted later.
    Full,
    /// The destination stage does not exist.
    Gone,
}

/// Result of [`Effects::call_with_admission`].
///
/// [`Effects::call`] maps both [`NotAdmitted`](Self::NotAdmitted) and [`TimedOut`](Self::TimedOut)
/// to `None`.
#[derive(Debug, PartialEq)]
pub enum CallAdmission<T> {
    /// A reply arrived before the deadline. The value is the callee's token.
    Reply(T),
    /// The deadline fired before admission. The request is never delivered.
    NotAdmitted(CallNotAdmitted),
    /// The request was admitted, then the deadline passed. The request stays queued.
    /// A late reply is ignored.
    TimedOut(CallTimeout),
}

pub(crate) fn call_admission<Resp: SendData + DeserializeOwned>(resp: Box<dyn SendData>) -> CallAdmission<Resp> {
    if resp.typetag_name() == type_name::<CallNotAdmitted>() {
        CallAdmission::NotAdmitted(CallNotAdmitted)
    } else if resp.typetag_name() == type_name::<CallTimeout>() {
        CallAdmission::TimedOut(CallTimeout)
    } else {
        CallAdmission::Reply(resp.cast_deserialize::<Resp>().expect("internal message type error"))
    }
}

impl<M> Effects<M> {
    /// Send a message to the given stage, blocking the current stage until space has been
    /// made available in the target stage’s send queue.
    pub fn send<Msg: SendData>(&self, target: &StageRef<Msg>, msg: Msg) -> BoxFuture<'static, ()> {
        let (name, call, payload) = target.materialize_send(msg);
        airlock_effect(&self.effect, StageEffect::Send(name, call, payload), |_eff| Some(()))
    }

    /// Admit `msg` into `target`'s bulk mailbox, or report why it was not admitted.
    ///
    /// Returns immediately. The sender is not parked on the destination, so a full mailbox
    /// does not stop this transition from continuing other work. The message is not
    /// retried: [`TrySend::Full`] means it will never be admitted later.
    ///
    /// * [`TrySend::Queued`] — admitted. The message is in the destination mailbox, or the
    ///   destination is the blackhole and the message is dropped, or the capacity is zero and
    ///   the destination was already waiting to receive.
    /// * [`TrySend::Full`] — not admitted. The mailbox has no free slot, or a blocking
    ///   [`send`](Self::send) is already parked on this destination and owns the next slot.
    /// * [`TrySend::Gone`] — the destination stage does not exist.
    ///
    /// The result is the effect's response ([`StageResponse::TrySend`]). The traced request
    /// is the attempt ([`Effect::TrySend`]) and does not carry that result.
    ///
    /// Capacity zero admits a message only while the destination is waiting to receive, its
    /// mailbox is empty, and no sender is already parked.
    #[expect(clippy::panic)]
    #[track_caller]
    pub fn try_send<Msg: SendData>(&self, target: &StageRef<Msg>, msg: Msg) -> BoxFuture<'static, TrySend> {
        let (name, call, payload) = target.materialize_send(msg);
        if call.is_some() {
            panic!("try_send cannot answer a call ({} -> {})", self.me.name(), name);
        }
        airlock_effect(&self.effect, StageEffect::TrySend(name, payload), |eff| match eff {
            Some(StageResponse::TrySend(outcome)) => Some(outcome),
            _ => None,
        })
    }

    /// Obtain the current simulation time.
    pub fn clock(&self) -> BoxFuture<'static, Instant> {
        airlock_effect(&self.effect, StageEffect::Clock, |eff| match eff {
            Some(StageResponse::ClockResponse(instant)) => Some(instant),
            _ => None,
        })
    }

    /// Wait for the given duration.
    pub fn wait(&self, duration: Duration) -> BoxFuture<'static, Instant> {
        airlock_effect(&self.effect, StageEffect::Wait(duration), |eff| match eff {
            Some(StageResponse::WaitResponse(instant)) => Some(instant),
            _ => None,
        })
    }

    /// Call the given stage, blocking the current stage until the response is received
    /// or the timeout elapses.
    ///
    /// The `msg` closure is called with a reference to the call effect, which can be used
    /// to respond to the call.
    ///
    /// The timeout is one deadline starting when the call is issued. It covers admission into
    /// the callee mailbox and, once the request is admitted, waiting for the reply. It does
    /// not start only after the request is queued.
    ///
    /// * [`CallAdmission::NotAdmitted`] — the deadline fired before admission. The request
    ///   is never delivered, including when a slot later frees or the caller has already
    ///   terminated. [`call`](Self::call) reports `None`.
    /// * [`CallAdmission::TimedOut`] — the request was admitted, then the deadline passed.
    ///   The request stays queued. A late reply is ignored. [`call`](Self::call) reports `None`.
    /// * If the target is already gone, or is a blackhole, the caller still waits out the
    ///   deadline and then observes the not-admitted outcome. Nothing is delivered.
    ///
    /// # Panics
    ///
    /// - If `target` is a call-context StageRef (i.e., carries an `extra()`), which would imply a nested call.
    ///   This restriction may be lifted in the future.
    // TODO(rkuhn): lift nested call restriction if/when needed.
    #[track_caller]
    pub fn call<Req: SendData, Resp: SendData + DeserializeOwned>(
        &self,
        target: &StageRef<Req>,
        timeout: Duration,
        msg: impl FnOnce(StageRef<Resp>) -> Req + Send + 'static,
    ) -> BoxFuture<'static, Option<Resp>> {
        let result = self.call_with_admission(target, timeout, msg);
        Box::pin(async move {
            match result.await {
                CallAdmission::Reply(resp) => Some(resp),
                CallAdmission::NotAdmitted(_) | CallAdmission::TimedOut(_) => None,
            }
        })
    }

    /// [`call`](Self::call), plus [`CallAdmission::NotAdmitted`] versus [`CallAdmission::TimedOut`].
    ///
    /// `NotAdmitted` means the deadline fired before admission: the request is never delivered.
    /// `TimedOut` means the request was admitted, then the deadline passed: it stays queued and
    /// a late reply is ignored. [`call`](Self::call) collapses both to `None`.
    #[expect(clippy::panic)]
    #[track_caller]
    pub fn call_with_admission<Req: SendData, Resp: SendData + DeserializeOwned>(
        &self,
        target: &StageRef<Req>,
        timeout: Duration,
        msg: impl FnOnce(StageRef<Resp>) -> Req + Send + 'static,
    ) -> BoxFuture<'static, CallAdmission<Resp>> {
        let peeled = target.peel();
        if peeled.leftover.is_some() {
            panic!("cannot answer a call with a call ({} -> {})", self.me.name(), peeled.name);
        }
        let inject = peeled.transform;
        let msg = Box::new(move |reply_name: Name, extra: Arc<dyn Any + Send + Sync>| {
            let req = Box::new(msg(StageRef::new(reply_name).with_extra(extra))) as Box<dyn SendData>;
            match inject {
                Some(inject) => inject(req),
                None => req,
            }
        }) as CallFn;
        airlock_effect(
            &self.effect,
            StageEffect::Call(peeled.name, timeout, CallExtra::CallFn(NoDebug::new(msg))),
            |eff| match eff {
                Some(StageResponse::CallResponse(resp)) => Some(call_admission(resp)),
                _ => None,
            },
        )
    }

    /// Schedule a message to be delivered to **this** stage at a specific instant in the future.
    ///
    /// Returns a token that can be used to cancel the scheduled message using
    /// [`cancel_schedule`](Self::cancel_schedule).
    ///
    /// # Delivery guarantees
    ///
    /// Scheduled messages are **control traffic**: they do not compete with the stage's bulk
    /// mailbox for capacity and are preferred over ordinary mailbox messages when both are
    /// available. Unless cancelled or the stage terminates, a due scheduled message is
    /// eventually presented as a normal transition input, even when the bulk mailbox is full.
    ///
    /// A stage may have only a limited number of undelivered scheduled messages outstanding
    /// (armed timers plus due messages not yet received). The limit defaults to
    /// [`PRIORITY_MAILBOX_SIZE`](crate::PRIORITY_MAILBOX_SIZE) and is configured per network via
    /// the stage-graph builder (`with_priority_mailbox_size`). Exceeding that limit panics —
    /// stages should coalesce control wakeups rather than arm many concurrent schedules.
    ///
    /// If `when` is in the past, the message is delivered as soon as the runtime can run this
    /// stage again (still via the priority path, not the bulk mailbox).
    ///
    /// Ordering among due schedules is by [`ScheduleId`](crate::ScheduleId) (time, then sequence).
    /// The schedule effect itself never waits on mailbox space.
    pub fn schedule_at(&self, msg: M, when: Instant) -> BoxFuture<'static, ScheduleId>
    where
        M: SendData,
    {
        let id = self.schedule_ids.next_at(when);
        airlock_effect(&self.effect, StageEffect::Schedule(Box::new(msg), id), move |eff| match eff {
            Some(StageResponse::Unit) => Some(id),
            _ => None,
        })
    }

    /// Schedule a message to be delivered to **this** stage after a delay.
    ///
    /// Equivalent to [`schedule_at`](Self::schedule_at) with `now + delay`. See that method for
    /// delivery guarantees, priority over the bulk mailbox, and the outstanding-schedule cap.
    pub fn schedule_after(&self, msg: M, delay: Duration) -> BoxFuture<'static, ScheduleId>
    where
        M: SendData,
    {
        let now = self.clock.now(self.global_epoch_offset);
        let when = now + delay;
        self.schedule_at(msg, when)
    }

    /// Cancel a previously scheduled message.
    ///
    /// Returns `true` if the scheduled message was found and cancelled, or `false` if it was
    /// not found (e.g., it was already delivered into the stage's receive path or already
    /// cancelled). Cancelling frees a slot under the stage's configured priority-mailbox
    /// outstanding budget (default [`PRIORITY_MAILBOX_SIZE`](crate::PRIORITY_MAILBOX_SIZE)).
    pub fn cancel_schedule(&self, id: ScheduleId) -> BoxFuture<'static, bool> {
        airlock_effect(&self.effect, StageEffect::CancelSchedule(id), |eff| match eff {
            Some(StageResponse::CancelScheduleResponse(cancelled)) => Some(cancelled),
            _ => None,
        })
    }

    /// Arm a protocol timeout on the default slot (0).
    ///
    /// This is the dynamic timeout: the duration is supplied here.
    /// Replaces any timeout previously armed on that slot. The message is delivered to this
    /// stage on the priority path after `delay` unless [`clear_timeout`](Self::clear_timeout)
    /// runs first. The stage does not store a [`ScheduleId`].
    ///
    /// Pipelined instances that share one stage should use [`set_timeout_at`](Self::set_timeout_at)
    /// with a distinct slot per instance.
    pub fn set_timeout(&self, delay: Duration, msg: M) -> BoxFuture<'static, ()>
    where
        M: SendData,
    {
        self.set_timeout_at(0, delay, msg)
    }

    /// Cancel the timeout on the default slot (0), if any.
    ///
    /// No-op if none is armed or it already fired. See [`clear_timeout_at`](Self::clear_timeout_at)
    /// for pipelined slots.
    pub fn clear_timeout(&self) -> BoxFuture<'static, ()> {
        self.clear_timeout_at(0)
    }

    /// Arm a protocol timeout on `slot`, replacing any previous timeout on that slot.
    ///
    /// The runtime keeps a heap of logical timers and arms only the next one, so many
    /// slots do not occupy the priority mailbox. `slot` is a caller-chosen key
    /// (typically a pipeline instance index); it is not a [`ScheduleId`].
    pub fn set_timeout_at(&self, slot: u64, delay: Duration, msg: M) -> BoxFuture<'static, ()>
    where
        M: SendData,
    {
        airlock_effect(&self.effect, StageEffect::SetTimeout { slot, delay, msg: Box::new(msg), name: None }, |eff| {
            match eff {
                Some(StageResponse::Unit) => Some(()),
                _ => None,
            }
        })
    }

    /// Arm the static timeout `N` for [`StateTimeout::TIMEOUT`](crate::typestate::StateTimeout::TIMEOUT).
    ///
    /// The first use of a timeout type on this stage allocates a slot after the unnamed slot 0.
    /// Later uses of the same type reuse that slot. The type, not the caller, owns the slot.
    /// Traces record [`type_name`] of `N`.
    pub fn set_named_timeout<N: StateTimeout>(&self, msg: M) -> BoxFuture<'static, ()>
    where
        M: SendData,
    {
        self.set_named_timeout_after::<N>(N::TIMEOUT, msg)
    }

    /// Arm the dynamic timeout `N` for `delay`, replacing any previous timeout of that type.
    ///
    /// The first use of a timeout type on this stage allocates a slot after the unnamed slot 0.
    /// Later uses of the same type reuse that slot. The type, not the caller, owns the slot.
    /// Traces record [`type_name`] of `N`.
    pub fn set_dynamic_timeout<N: DynamicTimeout>(&self, delay: Duration, msg: M) -> BoxFuture<'static, ()>
    where
        M: SendData,
    {
        self.set_named_timeout_after::<N>(delay, msg)
    }

    fn set_named_timeout_after<N: Any>(&self, delay: Duration, msg: M) -> BoxFuture<'static, ()>
    where
        M: SendData,
    {
        airlock_effect(
            &self.effect,
            StageEffect::SetTimeout { slot: 0, delay, msg: Box::new(msg), name: Some(TimeoutKey::of::<N>()) },
            |eff| match eff {
                Some(StageResponse::Unit) => Some(()),
                _ => None,
            },
        )
    }

    /// Cancel the timeout on `slot`, if any.
    ///
    /// No-op if none is armed or it already fired.
    pub fn clear_timeout_at(&self, slot: u64) -> BoxFuture<'static, ()> {
        airlock_effect(&self.effect, StageEffect::ClearTimeout { slot, name: None }, |eff| match eff {
            Some(StageResponse::Unit) => Some(()),
            _ => None,
        })
    }

    /// Cancel the timeout identified by `N`, if it is armed.
    ///
    /// No-op if that type has never been armed on this stage, or its timeout already fired.
    pub fn clear_named_timeout<N: Any>(&self) -> BoxFuture<'static, ()> {
        airlock_effect(&self.effect, StageEffect::ClearTimeout { slot: 0, name: Some(TimeoutKey::of::<N>()) }, |eff| {
            match eff {
                Some(StageResponse::Unit) => Some(()),
                _ => None,
            }
        })
    }

    /// Run an effect that is not part of the StageGraph, as an asynchronous effect.
    pub fn external<T: ExternalEffectAPI>(&self, effect: T) -> BoxFuture<'static, T::Response> {
        airlock_effect(&self.effect, StageEffect::External(Box::new(effect)), |eff| match eff {
            Some(StageResponse::ExternalResponse(resp)) => {
                Some(resp.cast_deserialize::<T::Response>().expect("internal messaging type error"))
            }
            _ => None,
        })
    }

    /// Start an external effect without occupying the airlock until it completes.
    ///
    /// The current transition is resumed immediately with `()`. When [`ExternalEffect::run`]
    /// finishes, `inject` is applied to the result and the value is enqueued on **this** stage’s
    /// bulk mailbox — the same path as a send from another stage. Typical use is an enum
    /// constructor:
    ///
    /// ```ignore
    /// eff.detach(ResolveEffect::new(name), PeerSelectionMessage::Resolved).await;
    /// ```
    ///
    /// The stage can receive other messages while the effect runs. The follow-up is subject to
    /// bulk-mailbox back-pressure (it waits for a slot; it is not dropped).
    ///
    /// In simulation, [`ExternalEffectAPI::SIMULATED_DURATION`] delays mailbox delivery, not the
    /// `()` ack. [`crate::simulation::running::OverrideResult::handled`] supplies
    /// `T::Response`; `inject` still runs. Tests may also [`crate::simulation::SimulationRunning::enqueue_msg`]
    /// the already-mapped message.
    pub fn detach<T, F>(&self, effect: T, inject: F) -> BoxFuture<'static, ()>
    where
        T: ExternalEffectAPI,
        F: FnOnce(T::Response) -> M + Send + 'static,
        M: SendData,
    {
        let inject: InjectFn = Box::new(move |resp| {
            let typed = resp.cast_deserialize::<T::Response>().expect("internal messaging type error");
            Box::new(inject(typed)) as Box<dyn SendData>
        });
        airlock_effect(&self.effect, StageEffect::Detach(Box::new(effect), NoDebug::new(inject)), |eff| match eff {
            Some(StageResponse::ExternalResponse(resp)) => {
                let (): () = resp.cast_deserialize().expect("internal messaging type error");
                Some(())
            }
            _ => None,
        })
    }

    /// Terminate this stage
    ///
    /// This will terminate this stage graph if done from a stage that was created before running the graph.
    /// This future never resolves, so you can safely return the value to exit the transition function.
    ///
    /// Example:
    ///
    /// ```ignore
    /// async |state, msg, eff| {
    ///     if msg.is_fatal() {
    ///         eff.terminate().await;
    ///     }
    ///     // ...
    ///     state
    /// }
    /// ```
    pub fn terminate(&self) -> BoxFuture<'static, !> {
        airlock_effect(&self.effect, StageEffect::Terminate, |_eff| never())
    }

    #[expect(clippy::future_not_send)]
    pub async fn stage<Msg, St, F, Fut>(
        &self,
        name: impl AsRef<str>,
        f: F,
    ) -> crate::StageBuildRef<Msg, St, (TransitionFactory, CanSupervise)>
    where
        F: FnMut(St, Msg, Effects<Msg>) -> Fut + 'static + Send,
        Fut: Future<Output = St> + 'static + Send,
        Msg: SendData + serde::de::DeserializeOwned,
        St: SendData,
    {
        self.stage_with_mailbox_size(name, f, self.mailbox_size).await
    }

    /// Create a stage whose bulk mailbox holds `mailbox_size` messages.
    ///
    /// The size is fixed before the handle is returned. Stages this one later creates
    /// with [`stage`](Self::stage) still use this effect's mailbox size.
    #[expect(clippy::future_not_send)]
    pub async fn stage_with_mailbox_size<Msg, St, F, Fut>(
        &self,
        name: impl AsRef<str>,
        mut f: F,
        mailbox_size: usize,
    ) -> crate::StageBuildRef<Msg, St, (TransitionFactory, CanSupervise)>
    where
        F: FnMut(St, Msg, Effects<Msg>) -> Fut + 'static + Send,
        Fut: Future<Output = St> + 'static + Send,
        Msg: SendData + serde::de::DeserializeOwned,
        St: SendData,
    {
        let name = Name::from(name.as_ref());

        let name = airlock_effect(&self.effect, StageEffect::AddStage(name), |eff| match eff {
            Some(StageResponse::AddStageResponse(name)) => Some(name),
            _ => None,
        })
        .await;

        let clock = self.clock.clone();
        let global_epoch_offset = self.global_epoch_offset;
        let resources = self.resources.clone();
        let me = StageRef::new(name.clone());
        let trace_buffer = self.trace_buffer.clone();
        let schedule_ids = self.schedule_ids.clone();
        let child_mailbox = self.mailbox_size;

        let transition = move |effect: EffectBox| {
            let eff = Effects::new(
                me,
                effect,
                clock,
                global_epoch_offset,
                resources,
                schedule_ids,
                trace_buffer,
                child_mailbox,
            );
            Box::new(move |state: Box<dyn SendData>, msg: Box<dyn SendData>| {
                let state = state.cast::<St>().expect("internal state type error");
                let msg = msg.cast_deserialize::<Msg>().expect("internal message type error");
                let state = f(*state, msg, eff.clone());
                Box::pin(async move { Box::new(state.await) as Box<dyn SendData> })
                    as BoxFuture<'static, Box<dyn SendData>>
            }) as Transition
        };
        let can_supervise = CanSupervise(name.clone());
        crate::StageBuildRef { name, network: (Box::new(transition), can_supervise), mailbox_size, _ph: PhantomData }
    }

    /// Supervise the given stage by sending the tombstone when it terminates.
    ///
    /// When an unsupervised child stage terminates, this stage will terminate as well.
    pub fn supervise<Msg, St>(
        &self,
        stage: crate::StageBuildRef<Msg, St, (TransitionFactory, CanSupervise)>,
        tombstone: M,
    ) -> crate::StageBuildRef<Msg, St, (TransitionFactory, M)> {
        let StageBuildRef { name, network, mailbox_size, .. } = stage;

        crate::StageBuildRef { name, network: (network.0, tombstone), mailbox_size, _ph: PhantomData }
    }

    #[expect(clippy::future_not_send)]
    pub async fn wire_up<Msg, St, T: SendData>(
        &self,
        stage: crate::StageBuildRef<Msg, St, (TransitionFactory, T)>,
        state: St,
    ) -> StageRef<Msg>
    where
        Msg: SendData + serde::de::DeserializeOwned,
        St: SendData,
    {
        let StageBuildRef { name, network, mailbox_size, _ph } = stage;
        let (transition, tombstone) = network;

        airlock_effect(
            &self.effect,
            StageEffect::WireStage(
                name.clone(),
                NoDebug::new(transition),
                Box::new(state),
                Box::new(tombstone),
                mailbox_size,
            ),
            |eff| match eff {
                Some(StageResponse::Unit) => Some(()),
                _ => None,
            },
        )
        .await;

        StageRef::new(name)
    }

    #[expect(clippy::future_not_send)]
    pub async fn ensure_child<Msg, St, F, Fut>(
        &self,
        child: &mut StageRef<Msg>,
        name: &str,
        stage: F,
        state: impl FnOnce() -> St,
    ) where
        Msg: SendData + serde::de::DeserializeOwned,
        St: SendData,
        F: FnMut(St, Msg, Effects<Msg>) -> Fut + 'static + Send,
        Fut: Future<Output = St> + 'static + Send,
    {
        if child.is_blackhole() {
            let build_ref = self.stage(name, stage).await;
            let child_ref = self.wire_up(build_ref, state()).await;
            *child = child_ref;
        }
    }
}

#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CanSupervise(pub(crate) Name); // private field to prevent instantiation

impl CanSupervise {
    pub fn for_test() -> Self {
        Self(BLACKHOLE_NAME.clone())
    }
}

/// A trait for effects that are not part of the StageGraph.
///
/// The [`run`](ExternalEffect::run) method is used to perform the effect unless a
/// simulator chooses differently. The latter can be done by downcasting to the concrete type.
///
/// Prefer implementing [`ExternalEffectAPI`]: a blanket impl provides [`ExternalEffect`]
/// and wires [`simulated_duration_dist`](Self::simulated_duration_dist) to
/// [`ExternalEffectAPI::SIMULATED_DURATION`].
pub trait ExternalEffect: SendData {
    /// Distribution of simulated time this effect occupies in
    /// [`crate::simulation::SimulationRunning`].
    ///
    /// The Tokio runtime ignores this. Types that implement [`ExternalEffectAPI`] inherit
    /// [`ExternalEffectAPI::SIMULATED_DURATION`]. Direct implementors default to
    /// [`DurationDist::Zero`].
    fn simulated_duration_dist(&self) -> DurationDist {
        DurationDist::ZERO
    }

    /// Run the effect in production mode.
    ///
    /// Implementations typically retrieve shared services via typed lookups
    /// (e.g., `resources.get::<Arc<MyStore>>()?`).
    ///
    /// This can be overridden in simulation using [`SimulationRunning::override_external_effect`](crate::simulation::SimulationRunning::override_external_effect).
    ///
    /// For [`Effects::external`](Effects::external) the returned value is the airlock response.
    /// For [`Effects::detach`](Effects::detach) the same value is mapped into the calling stage’s
    /// mailbox after this future completes; the airlock is resumed with `()` immediately.
    fn run(self: Box<Self>, resources: Resources) -> BoxFuture<'static, Box<dyn SendData>>;
}

impl Display for dyn ExternalEffect {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        let me = (self as &dyn SendData).as_send_data_value();
        write!(f, "{}", me.borrow())
    }
}

/// Separate trait for fixing the response type of an external effect.
///
/// This cannot be included in [`ExternalEffect`] because it would require a type parameter, which
/// in turn would make that trait non-object-safe. Implement this trait only: a blanket impl
/// supplies [`ExternalEffect`].
pub trait ExternalEffectAPI: SendData {
    type Response: SendData + DeserializeOwned;

    /// Type-level declaration of the simulated duration distribution.
    ///
    /// A blanket [`ExternalEffect`] impl reports this as
    /// [`ExternalEffect::simulated_duration_dist`]. Use [`DurationDist::UntilResolved`] when
    /// the simulation (not a sampled `δ`) decides when the effect Future completes. Assign a
    /// [`DurationDist::cdf`] constant for measured local work.
    const SIMULATED_DURATION: DurationDist = DurationDist::ZERO;

    /// Instance view of [`Self::SIMULATED_DURATION`]. Override only if the distribution
    /// depends on the effect value; keep it equal to the const so [`Self::wrap`] stays honest.
    fn simulated_duration_dist(&self) -> DurationDist {
        Self::SIMULATED_DURATION
    }

    /// Run the effect in production mode.
    fn run(self: Box<Self>, resources: Resources) -> BoxFuture<'static, Box<dyn SendData>>;

    /// Helper for implementers of [`ExternalEffect::run`].
    ///
    /// Pass a closure so this method can assert
    /// [`ExternalEffect::simulated_duration_dist`] matches [`Self::SIMULATED_DURATION`]
    /// before `self` is moved into the future.
    fn wrap<F, Fut>(self, f: F) -> BoxFuture<'static, Box<dyn SendData>>
    where
        Self: Sized,
        F: FnOnce(Self) -> Fut + Send + 'static,
        Fut: Future<Output = Self::Response> + Send + 'static,
    {
        assert_simulated_duration(&self);
        Box::pin(async move {
            let response = f(self).await;
            Box::new(response) as Box<dyn SendData>
        })
    }

    /// Helper for implementers of [`ExternalEffect::run`] with a synchronous response.
    fn wrap_sync(&self, response: Self::Response) -> BoxFuture<'static, Box<dyn SendData>>
    where
        Self: Sized,
    {
        assert_simulated_duration(self);
        Box::pin(future::ready(Box::new(response) as Box<dyn SendData>))
    }

    /// Helper for implementers of [`ExternalEffect::run`] with a synchronous response.
    fn wrap_sync_f(&self, response: impl FnOnce() -> Self::Response) -> BoxFuture<'static, Box<dyn SendData>>
    where
        Self: Sized,
    {
        assert_simulated_duration(self);
        Box::pin(future::ready(Box::new(response()) as Box<dyn SendData>))
    }
}

impl<T: ExternalEffectAPI> ExternalEffect for T {
    fn simulated_duration_dist(&self) -> DurationDist {
        ExternalEffectAPI::simulated_duration_dist(self)
    }

    fn run(self: Box<Self>, resources: Resources) -> BoxFuture<'static, Box<dyn SendData>> {
        ExternalEffectAPI::run(self, resources)
    }
}

/// Tracing target for the span around [`ExternalEffect::run`].
///
/// `amaru_pure_stage::effect=debug` selects these spans and does not enable the rest of
/// `amaru_pure_stage`.
pub const EFFECT_SPAN_TARGET: &str = module_path!();

/// Run `effect` on its first poll, entering a debug span when that span is enabled.
///
/// `effect.run` waits until that poll, so a `wrap_sync` body runs inside the span and not
/// before the simulator's sampled deadline. Tokio polls on the next task turn, so a live node
/// still runs the body immediately. The span records wall time only; it does not write the
/// simulation trace or advance simulated time.
pub(crate) fn run_external_effect(
    effect: Box<dyn ExternalEffect>,
    resources: Resources,
    stage: &Name,
) -> BoxFuture<'static, Box<dyn SendData>> {
    if !tracing::span_enabled!(target: EFFECT_SPAN_TARGET, tracing::Level::DEBUG) {
        return Box::pin(async move { effect.run(resources).await });
    }
    let type_name = effect.typetag_name();
    let span = tracing::debug_span!(target: EFFECT_SPAN_TARGET, "effect", type_name, stage = %stage);
    Box::pin(async move { effect.run(resources).await }.instrument(span))
}

fn assert_simulated_duration<E: ExternalEffectAPI>(effect: &E) {
    debug_assert_eq!(
        effect.simulated_duration_dist(),
        E::SIMULATED_DURATION,
        "{}: ExternalEffect::simulated_duration_dist() must return ExternalEffectAPI::SIMULATED_DURATION ({:?}), got {:?}",
        type_name::<E>(),
        E::SIMULATED_DURATION,
        effect.simulated_duration_dist(),
    );
}

impl dyn ExternalEffect {
    pub fn is<T: ExternalEffect>(&self) -> bool {
        (self as &dyn Any).is::<T>()
    }

    pub fn cast_ref<T: ExternalEffect>(&self) -> Option<&T> {
        (self as &dyn Any).downcast_ref::<T>()
    }

    pub fn cast<T: ExternalEffect>(self: Box<Self>) -> anyhow::Result<Box<T>> {
        if (&*self as &dyn Any).is::<T>() {
            #[expect(clippy::expect_used)]
            Ok(Box::new(*(self as Box<dyn Any>).downcast::<T>().expect("checked above")))
        } else {
            anyhow::bail!("external effect type error: expected {}, got {:?}", std::any::type_name::<T>(), self)
        }
    }
}

impl serde::Serialize for dyn ExternalEffect {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        (self as &dyn SendData).serialize(serializer)
    }
}

impl ExternalEffectAPI for () {
    type Response = ();

    fn run(self: Box<Self>, _resources: Resources) -> BoxFuture<'static, Box<dyn SendData>> {
        Box::pin(async { Box::new(()) as Box<dyn SendData> })
    }
}

/// Generic deserialization result of external effects.
///
/// External effects are serialized as part of the trace but can only generically be deserialized.
#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct UnknownExternalEffect {
    value: SendDataValue,
}

impl UnknownExternalEffect {
    pub fn new(value: SendDataValue) -> Self {
        Self { value }
    }

    pub fn value(&self) -> &Value {
        &self.value.value
    }

    pub fn send_data_value(&self) -> &SendDataValue {
        &self.value
    }

    pub fn cast<T: ExternalEffect + DeserializeOwned>(self) -> anyhow::Result<T> {
        anyhow::ensure!(
            self.value.typetag == type_name::<T>(),
            "expected `{}`, got `{}`",
            type_name::<T>(),
            self.value.typetag
        );
        let bytes = to_cbor(&self.value.value);
        Ok(from_slice(&bytes)?)
    }

    pub fn boxed<T: ExternalEffect>(value: &T) -> Box<dyn ExternalEffect> {
        Box::new(Self::new(SendDataValue::new(value)))
    }
}

impl ExternalEffect for UnknownExternalEffect {
    fn run(self: Box<Self>, _resources: Resources) -> BoxFuture<'static, Box<dyn SendData>> {
        Box::pin(async { Box::new(()) as Box<dyn SendData> })
    }
}

#[test]
fn unknown_external_effect() {
    #[derive(serde::Serialize, serde::Deserialize)]
    struct Container(#[serde(with = "crate::serde::serialize_external_effect")] Box<dyn ExternalEffect>);

    let output = crate::OutputEffect::new(Name::from("from"), 3.2, tokio::sync::mpsc::channel(1).0);
    let container = Container(Box::new(output));
    let bytes = to_cbor(&container);
    let container2: Container = from_slice(&bytes).unwrap();
    let output2 = *container2.0.cast::<UnknownExternalEffect>().unwrap();
    let output2 = output2.cast::<crate::OutputEffect<f64>>().unwrap();
    assert_eq!(output2.name, Name::from("from"));
    assert_eq!(output2.msg, 3.2);
}

type CallFn = Box<dyn FnOnce(Name, Arc<dyn Any + Send + Sync>) -> Box<dyn SendData> + Send + 'static>;
#[derive(Debug)]
pub enum CallExtra {
    CallFn(NoDebug<CallFn>),
    Scheduled(ScheduleId),
}

/// Maps an [`ExternalEffectAPI::Response`] into the calling stage’s message type.
///
/// Stored on [`StageEffect::Detach`] and applied by the interpreter when `run()` completes.
pub(crate) type InjectFn = Box<dyn FnOnce(Box<dyn SendData>) -> Box<dyn SendData> + Send>;

/// An effect emitted by a stage (in which case T is `Box<dyn Message>`) or an effect
/// upon whose resumption the stage waits (in which case T is `()`).
#[derive(Debug)]
pub enum StageEffect<T> {
    Receive,
    Send(Name, Option<Arc<dyn Any + Send + Sync>>, T),
    /// Immediate bulk admission. `T` is the message; the waiting marker uses `()`.
    TrySend(Name, T),
    Call(Name, Duration, CallExtra),
    Clock,
    Wait(Duration),
    Schedule(T, ScheduleId),
    CancelSchedule(ScheduleId),
    SetTimeout {
        slot: u64,
        delay: Duration,
        msg: T,
        /// `Some` for a named timeout. The runtime allocates that type's slot.
        name: Option<TimeoutKey>,
    },
    ClearTimeout {
        slot: u64,
        /// `Some` for a named timeout. Clearing an unregistered type is a no-op.
        name: Option<TimeoutKey>,
    },
    External(Box<dyn ExternalEffect>),
    /// Like [`Self::External`], but the airlock is acked with `()` and `run()`’s value is later
    /// injected into the caller’s mailbox.
    Detach(Box<dyn ExternalEffect>, NoDebug<InjectFn>),
    Terminate,
    AddStage(Name),
    /// Name, transition, initial state, tombstone, bulk mailbox capacity.
    WireStage(Name, NoDebug<TransitionFactory>, T, T, usize),
}

pub type TransitionFactory = Box<dyn FnOnce(EffectBox) -> Transition + Send + 'static>;

/// The response a stage receives from the execution of an effect.
#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum StageResponse {
    Unit,
    ClockResponse(Instant),
    WaitResponse(Instant),
    CallResponse(#[serde(with = "crate::serde::serialize_send_data")] Box<dyn SendData>),
    TrySend(TrySend),
    CancelScheduleResponse(bool),
    ExternalResponse(#[serde(with = "crate::serde::serialize_send_data")] Box<dyn SendData>),
    AddStageResponse(Name),
}

impl StageResponse {
    pub fn to_json(&self) -> serde_json::Value {
        match self {
            StageResponse::Unit => serde_json::json!({"type": "unit"}),
            StageResponse::ClockResponse(instant) => serde_json::json!({
                "type": "clock",
                "instant": instant,
            }),
            StageResponse::WaitResponse(instant) => serde_json::json!({
                "type": "wait",
                "instant": instant,
            }),
            StageResponse::CallResponse(msg) => serde_json::json!({
                "type": "call",
                "msg": format!("{msg}"),
            }),
            StageResponse::TrySend(outcome) => serde_json::json!({
                "type": "try_send",
                "outcome": format!("{outcome:?}"),
            }),
            StageResponse::CancelScheduleResponse(cancelled) => serde_json::json!({
                "type": "cancel_schedule",
                "cancelled": cancelled,
            }),
            StageResponse::ExternalResponse(msg) => serde_json::json!({
                "type": "external",
                "msg": format!("{msg}"),
            }),
            StageResponse::AddStageResponse(name) => serde_json::json!({
                "type": "add_stage",
                "name": name,
            }),
        }
    }
}

impl Display for StageResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StageResponse::Unit => write!(f, "()"),
            StageResponse::ClockResponse(instant) => write!(f, "clock-{instant}"),
            StageResponse::WaitResponse(instant) => write!(f, "wait-{instant}"),
            StageResponse::CallResponse(msg) => {
                write!(f, "{}", msg.as_send_data_value().borrow())
            }
            StageResponse::TrySend(outcome) => write!(f, "try_send-{outcome:?}"),
            StageResponse::CancelScheduleResponse(cancelled) => {
                write!(f, "cancel_schedule-{}", cancelled)
            }
            StageResponse::ExternalResponse(msg) => {
                write!(f, "{}", msg.as_send_data_value().borrow())
            }
            StageResponse::AddStageResponse(name) => write!(f, "add_stage {name}"),
        }
    }
}

impl StageEffect<Box<dyn SendData>> {
    /// Split this effect from the stage into two parts:
    /// - the marker we remember in the running simulation
    /// - the effect we emit to the outside world
    pub(crate) fn split(self, at_name: Name, schedule_ids: &ScheduleIds, now: Instant) -> (StageEffect<()>, Effect) {
        #[expect(clippy::panic)]
        match self {
            StageEffect::Receive => (StageEffect::Receive, Effect::Receive { at_stage: at_name }),
            StageEffect::Send(name, call, msg) => {
                (StageEffect::Send(name.clone(), call, ()), Effect::Send { from: at_name, to: name, msg })
            }
            StageEffect::TrySend(name, msg) => {
                (StageEffect::TrySend(name.clone(), ()), Effect::TrySend { from: at_name, to: name, msg })
            }
            StageEffect::Call(name, duration, msg) => {
                let id = schedule_ids.next_at(now + duration);
                let CallExtra::CallFn(msg) = msg else {
                    panic!("expected CallFn, got {:?}", msg);
                };
                let msg = (msg.into_inner())(at_name.clone(), Arc::new(id));
                (
                    StageEffect::Call(name.clone(), duration, CallExtra::Scheduled(id)),
                    Effect::Call { from: at_name, to: name, duration, msg },
                )
            }
            StageEffect::Clock => (StageEffect::Clock, Effect::Clock { at_stage: at_name }),
            StageEffect::Wait(duration) => (StageEffect::Wait(duration), Effect::Wait { at_stage: at_name, duration }),
            StageEffect::Schedule(msg, id) => {
                (StageEffect::Schedule((), id), Effect::Schedule { at_stage: at_name, msg, id })
            }
            StageEffect::CancelSchedule(id) => {
                (StageEffect::CancelSchedule(id), Effect::CancelSchedule { at_stage: at_name, id })
            }
            StageEffect::SetTimeout { slot, delay, msg, name } => (
                StageEffect::SetTimeout { slot, delay, msg: (), name },
                Effect::SetTimeout { at_stage: at_name, slot, delay, msg, name: name.map(|key| key.label.to_string()) },
            ),
            StageEffect::ClearTimeout { slot, name } => (
                StageEffect::ClearTimeout { slot, name },
                Effect::ClearTimeout { at_stage: at_name, slot, name: name.map(|key| key.label.to_string()) },
            ),
            StageEffect::External(effect) => {
                (StageEffect::External(Box::new(())), Effect::External { at_stage: at_name, effect })
            }
            StageEffect::Detach(effect, inject) => {
                (StageEffect::Detach(Box::new(()), inject), Effect::Detach { at_stage: at_name, effect })
            }
            StageEffect::Terminate => (StageEffect::Terminate, Effect::Terminate { at_stage: at_name }),
            StageEffect::AddStage(name) => {
                (StageEffect::AddStage(name.clone()), Effect::AddStage { at_stage: at_name, name })
            }
            StageEffect::WireStage(name, transition, initial_state, tombstone, mailbox_size) => (
                StageEffect::WireStage(name.clone(), transition, (), (), mailbox_size),
                Effect::WireStage { at_stage: at_name, name, initial_state, tombstone, mailbox_size },
            ),
        }
    }
}

/// An effect emitted by a stage.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub enum Effect {
    Receive {
        at_stage: Name,
    },
    Send {
        from: Name,
        to: Name,
        #[serde(with = "crate::serde::serialize_send_data")]
        msg: Box<dyn SendData>,
    },
    TrySend {
        from: Name,
        to: Name,
        #[serde(with = "crate::serde::serialize_send_data")]
        msg: Box<dyn SendData>,
    },
    Call {
        from: Name,
        to: Name,
        duration: Duration,
        #[serde(with = "crate::serde::serialize_send_data")]
        msg: Box<dyn SendData>,
    },
    Clock {
        at_stage: Name,
    },
    Wait {
        at_stage: Name,
        duration: Duration,
    },
    Schedule {
        at_stage: Name,
        #[serde(with = "crate::serde::serialize_send_data")]
        msg: Box<dyn SendData>,
        id: ScheduleId,
    },
    CancelSchedule {
        at_stage: Name,
        id: ScheduleId,
    },
    SetTimeout {
        at_stage: Name,
        slot: u64,
        delay: Duration,
        #[serde(with = "crate::serde::serialize_send_data")]
        msg: Box<dyn SendData>,
        #[serde(default)]
        name: Option<String>,
    },
    ClearTimeout {
        at_stage: Name,
        slot: u64,
        #[serde(default)]
        name: Option<String>,
    },
    External {
        at_stage: Name,
        #[serde(with = "crate::serde::serialize_external_effect")]
        effect: Box<dyn ExternalEffect>,
    },
    Detach {
        at_stage: Name,
        #[serde(with = "crate::serde::serialize_external_effect")]
        effect: Box<dyn ExternalEffect>,
    },
    Terminate {
        at_stage: Name,
    },
    AddStage {
        at_stage: Name,
        name: Name,
    },
    WireStage {
        at_stage: Name,
        name: Name,
        #[serde(with = "crate::serde::serialize_send_data")]
        initial_state: Box<dyn SendData>,
        #[serde(with = "crate::serde::serialize_send_data")]
        tombstone: Box<dyn SendData>,
        mailbox_size: usize,
    },
}

impl Effect {
    pub fn to_json(&self) -> serde_json::Value {
        match self {
            Effect::Receive { at_stage } => serde_json::json!({
                "type": "receive",
                "at_stage": at_stage,
            }),
            Effect::Send { from, to, msg } => {
                serde_json::json!({
                    "type": "send",
                    "from": from,
                    "to": to,
                    "msg": format!("{msg}"),
                })
            }
            Effect::TrySend { from, to, msg } => serde_json::json!({
                "type": "try_send",
                "from": from,
                "to": to,
                "msg": format!("{msg}"),
            }),
            Effect::Call { from, to, duration, msg } => serde_json::json!({
                "type": "call",
                "from": from,
                "to": to,
                "duration": duration.as_millis(),
                "msg": format!("{msg}"),
            }),
            Effect::Clock { at_stage } => serde_json::json!({
                "type": "clock",
                "at_stage": at_stage,
            }),
            Effect::Wait { at_stage, duration } => serde_json::json!({
                "type": "wait",
                "at_stage": at_stage,
                "duration": duration.as_millis(),
            }),
            Effect::Schedule { at_stage, msg, id } => serde_json::json!({
                "type": "schedule",
                "at_stage": at_stage,
                "msg": format!("{msg}"),
                "id": format!("{:?}", id),
            }),
            Effect::CancelSchedule { at_stage, id } => serde_json::json!({
                "type": "cancel_schedule",
                "at_stage": at_stage,
                "id": format!("{:?}", id),
            }),
            Effect::SetTimeout { at_stage, slot, delay, msg, name } => serde_json::json!({
                "type": "set_timeout",
                "at_stage": at_stage,
                "slot": slot,
                "name": name,
                "delay": delay.as_millis(),
                "msg": format!("{msg}"),
            }),
            Effect::ClearTimeout { at_stage, slot, name } => serde_json::json!({
                "type": "clear_timeout",
                "at_stage": at_stage,
                "slot": slot,
                "name": name,
            }),
            Effect::External { at_stage, effect } => {
                let effect_type = effect
                    .cast_ref::<UnknownExternalEffect>()
                    .map(|e| e.send_data_value().typetag.as_str())
                    .unwrap_or_else(|| effect.typetag_name());
                serde_json::json!({
                    "type": "external",
                    "at_stage": at_stage,
                    "effect": effect.to_string(),
                    "effect_type": effect_type,
                })
            }
            Effect::Detach { at_stage, effect } => {
                let effect_type = effect
                    .cast_ref::<UnknownExternalEffect>()
                    .map(|e| e.send_data_value().typetag.as_str())
                    .unwrap_or_else(|| effect.typetag_name());
                serde_json::json!({
                    "type": "detach",
                    "at_stage": at_stage,
                    "effect": effect.to_string(),
                    "effect_type": effect_type,
                })
            }
            Effect::Terminate { at_stage } => serde_json::json!({
                "type": "terminate",
                "at_stage": at_stage,
            }),
            Effect::AddStage { at_stage, name } => serde_json::json!({
                "type": "add_stage",
                "at_stage": at_stage,
                "name": name,
            }),
            Effect::WireStage { at_stage, name, initial_state, tombstone, mailbox_size } => serde_json::json!({
                "type": "wire_stage",
                "at_stage": at_stage,
                "name": name,
                "initial_state": format!("{initial_state}"),
                "tombstone": format!("{tombstone}"),
                "mailbox_size": mailbox_size,
            }),
        }
    }
}

impl Display for Effect {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Effect::Receive { at_stage } => write!(f, "receive {at_stage}"),
            Effect::Send { from, to, msg } => {
                write!(f, "send {from} -> {to}: {msg}",)
            }
            Effect::TrySend { from, to, msg } => {
                write!(f, "try_send {from} -> {to}: {msg}")
            }
            Effect::Call { from, to, duration, msg } => {
                write!(f, "call {from} -> {to}: {duration:?} {msg}")
            }
            Effect::Clock { at_stage } => write!(f, "clock {at_stage}"),
            Effect::Wait { at_stage, duration } => {
                write!(f, "wait {at_stage}: {duration:?}")
            }
            Effect::Schedule { at_stage, msg, id } => write!(f, "schedule {at_stage} {id}: {msg}",),
            Effect::CancelSchedule { at_stage, id } => {
                write!(f, "cancel_schedule {at_stage} {id}")
            }
            Effect::SetTimeout { at_stage, slot, delay, msg, name } => {
                if let Some(name) = name {
                    write!(f, "set_timeout {at_stage} {name} {delay:?}: {msg}")
                } else {
                    write!(f, "set_timeout {at_stage} slot {slot} {delay:?}: {msg}")
                }
            }
            Effect::ClearTimeout { at_stage, slot, name } => {
                if let Some(name) = name {
                    write!(f, "clear_timeout {at_stage} {name}")
                } else {
                    write!(f, "clear_timeout {at_stage} slot {slot}")
                }
            }
            Effect::External { at_stage, effect } => {
                write!(f, "external {at_stage}: {effect}",)
            }
            Effect::Detach { at_stage, effect } => {
                write!(f, "detach {at_stage}: {effect}",)
            }
            Effect::Terminate { at_stage } => write!(f, "terminate {at_stage}"),
            Effect::AddStage { at_stage, name } => write!(f, "add_stage {at_stage} {name}"),
            Effect::WireStage { at_stage, name, initial_state, tombstone, mailbox_size } => {
                write!(f, "wire_stage {at_stage} {name} {initial_state} {tombstone} mailbox={mailbox_size}")
            }
        }
    }
}

impl Effect {
    /// Construct a send effect.
    pub fn send(from: impl AsRef<str>, to: impl AsRef<str>, msg: Box<dyn SendData>) -> Self {
        Self::Send { from: Name::from(from.as_ref()), to: Name::from(to.as_ref()), msg }
    }

    /// Construct a try-send effect. The admission result is the effect response, not this value.
    pub fn try_send(from: impl AsRef<str>, to: impl AsRef<str>, msg: Box<dyn SendData>) -> Self {
        Self::TrySend { from: Name::from(from.as_ref()), to: Name::from(to.as_ref()), msg }
    }

    /// Construct a call effect.
    pub fn call(from: impl AsRef<str>, to: impl AsRef<str>, duration: Duration, msg: Box<dyn SendData>) -> Self {
        Self::Call { from: Name::from(from.as_ref()), to: Name::from(to.as_ref()), duration, msg }
    }

    /// Construct a clock effect.
    pub fn clock(at_stage: impl AsRef<str>) -> Self {
        Self::Clock { at_stage: Name::from(at_stage.as_ref()) }
    }

    /// Construct a wait effect.
    pub fn wait(at_stage: impl AsRef<str>, duration: Duration) -> Self {
        Self::Wait { at_stage: Name::from(at_stage.as_ref()), duration }
    }

    /// Construct a schedule effect.
    pub fn schedule(at_stage: impl AsRef<str>, msg: Box<dyn SendData>, schedule_id: &ScheduleId) -> Self {
        Self::Schedule { at_stage: Name::from(at_stage.as_ref()), msg, id: *schedule_id }
    }

    pub fn cancel(at_stage: impl AsRef<str>, schedule_id: &ScheduleId) -> Self {
        Self::CancelSchedule { at_stage: Name::from(at_stage.as_ref()), id: *schedule_id }
    }

    /// Construct an external effect.
    pub fn external(at_stage: impl AsRef<str>, effect: Box<dyn ExternalEffect>) -> Self {
        Self::External { at_stage: Name::from(at_stage.as_ref()), effect }
    }

    /// Construct a detach effect.
    pub fn detach(at_stage: impl AsRef<str>, effect: Box<dyn ExternalEffect>) -> Self {
        Self::Detach { at_stage: Name::from(at_stage.as_ref()), effect }
    }

    /// Construct a terminate effect.
    pub fn terminate(at_stage: impl AsRef<str>) -> Self {
        Self::Terminate { at_stage: Name::from(at_stage.as_ref()) }
    }

    /// Construct an add stage effect.
    pub fn add_stage(at_stage: impl AsRef<str>, name: impl AsRef<str>) -> Self {
        Self::AddStage { at_stage: Name::from(at_stage.as_ref()), name: Name::from(name.as_ref()) }
    }

    /// Construct a wire stage effect.
    pub fn wire_stage(
        at_stage: impl AsRef<str>,
        name: impl AsRef<str>,
        initial_state: Box<dyn SendData>,
        tombstone: Option<Box<dyn SendData>>,
    ) -> Self {
        Self::WireStage {
            at_stage: Name::from(at_stage.as_ref()),
            name: Name::from(name.as_ref()),
            initial_state,
            tombstone: tombstone.unwrap_or_else(|| SendDataValue::boxed(&CanSupervise(Name::from(name.as_ref())))),
            mailbox_size: crate::DEFAULT_MAILBOX_SIZE,
        }
    }

    /// Get the stage name of this effect.
    pub fn at_stage(&self) -> &Name {
        match self {
            Effect::Receive { at_stage, .. } => at_stage,
            Effect::Send { from, .. } => from,
            Effect::TrySend { from, .. } => from,
            Effect::Call { from, .. } => from,
            Effect::Clock { at_stage, .. } => at_stage,
            Effect::Wait { at_stage, .. } => at_stage,
            Effect::Schedule { at_stage, .. } => at_stage,
            Effect::CancelSchedule { at_stage, .. } => at_stage,
            Effect::SetTimeout { at_stage, .. } => at_stage,
            Effect::ClearTimeout { at_stage, .. } => at_stage,
            Effect::External { at_stage, .. } => at_stage,
            Effect::Detach { at_stage, .. } => at_stage,
            Effect::Terminate { at_stage, .. } => at_stage,
            Effect::AddStage { at_stage, .. } => at_stage,
            Effect::WireStage { at_stage, .. } => at_stage,
        }
    }
}

impl PartialEq for Effect {
    #[expect(clippy::wildcard_enum_match_arm)]
    fn eq(&self, other: &Self) -> bool {
        match self {
            Effect::Receive { at_stage } => match other {
                Effect::Receive { at_stage: other_at_stage } => at_stage == other_at_stage,
                _ => false,
            },
            Effect::Send { from, to, msg } => match other {
                Effect::Send { from: other_from, to: other_to, msg: other_msg } => {
                    from == other_from && to == other_to && msg == other_msg
                }
                _ => false,
            },
            Effect::TrySend { from, to, msg } => match other {
                Effect::TrySend { from: other_from, to: other_to, msg: other_msg } => {
                    from == other_from && to == other_to && msg == other_msg
                }
                _ => false,
            },
            Effect::Call { from, to, duration, msg } => match other {
                Effect::Call { from: other_from, to: other_to, duration: other_duration, msg: other_msg } => {
                    from == other_from && to == other_to && duration == other_duration && msg == other_msg
                }
                _ => false,
            },
            Effect::Clock { at_stage } => match other {
                Effect::Clock { at_stage: other_at_stage } => at_stage == other_at_stage,
                _ => false,
            },
            Effect::Wait { at_stage, duration } => match other {
                Effect::Wait { at_stage: other_at_stage, duration: other_duration } => {
                    at_stage == other_at_stage && duration == other_duration
                }
                _ => false,
            },
            Effect::Schedule { at_stage, msg, id } => match other {
                Effect::Schedule { at_stage: other_at_stage, msg: other_msg, id: other_id } => {
                    at_stage == other_at_stage && msg == other_msg && id == other_id
                }
                _ => false,
            },
            Effect::CancelSchedule { at_stage, id } => match other {
                Effect::CancelSchedule { at_stage: other_at_stage, id: other_id } => {
                    at_stage == other_at_stage && id == other_id
                }
                _ => false,
            },
            Effect::SetTimeout { at_stage, slot, delay, msg, name } => match other {
                Effect::SetTimeout {
                    at_stage: other_at_stage,
                    slot: other_slot,
                    delay: other_delay,
                    msg: other_msg,
                    name: other_name,
                } => {
                    at_stage == other_at_stage
                        && slot == other_slot
                        && delay == other_delay
                        && msg == other_msg
                        && name == other_name
                }
                _ => false,
            },
            Effect::ClearTimeout { at_stage, slot, name } => match other {
                Effect::ClearTimeout { at_stage: other_at_stage, slot: other_slot, name: other_name } => {
                    at_stage == other_at_stage && slot == other_slot && name == other_name
                }
                _ => false,
            },
            Effect::External { at_stage, effect } => match other {
                Effect::External { at_stage: other_at_stage, effect: other_effect } => {
                    at_stage == other_at_stage && &**effect as &dyn SendData == &**other_effect as &dyn SendData
                }
                _ => false,
            },
            Effect::Detach { at_stage, effect } => match other {
                Effect::Detach { at_stage: other_at_stage, effect: other_effect } => {
                    at_stage == other_at_stage && &**effect as &dyn SendData == &**other_effect as &dyn SendData
                }
                _ => false,
            },
            Effect::Terminate { at_stage } => match other {
                Effect::Terminate { at_stage: other_at_stage } => at_stage == other_at_stage,
                _ => false,
            },
            Effect::AddStage { at_stage, name } => match other {
                Effect::AddStage { at_stage: other_at_stage, name: other_name } => {
                    at_stage == other_at_stage && name == other_name
                }
                _ => false,
            },
            Effect::WireStage { at_stage, name, initial_state, tombstone, mailbox_size } => match other {
                Effect::WireStage {
                    at_stage: other_at_stage,
                    name: other_name,
                    initial_state: other_initial_state,
                    tombstone: other_tombstone,
                    mailbox_size: other_mailbox_size,
                } => {
                    at_stage == other_at_stage
                        && name == other_name
                        && initial_state == other_initial_state
                        && tombstone == other_tombstone
                        && mailbox_size == other_mailbox_size
                }
                _ => false,
            },
        }
    }
}
