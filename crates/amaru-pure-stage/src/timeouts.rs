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

//! Coalesced protocol timers: many logical slots, at most one armed schedule.
//!
//! A due timeout is parked until the stage receives it. The next slot is armed
//! only after that receive, so many timers that share a deadline cannot flood
//! the priority mailbox.

use std::{
    any::{Any, TypeId, type_name},
    collections::BTreeMap,
};

use crate::{Instant, ScheduleId, SendData};

/// Runtime identity of a named timeout.
///
/// [`Self::id`] is the timeout type's [`TypeId`]. [`Self::label`] is only for traces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimeoutKey {
    pub id: TypeId,
    pub label: &'static str,
}

impl TimeoutKey {
    pub fn of<T: Any>() -> Self {
        Self { id: TypeId::of::<T>(), label: type_name::<T>() }
    }
}

/// Logical protocol timers for one stage.
pub(crate) struct TimeoutHeap {
    entries: BTreeMap<u64, (Instant, Box<dyn SendData>)>,
    /// Currently sleeping for this slot, if any.
    pub armed: Option<(ScheduleId, u64)>,
    /// Fired timeout not yet consumed by receive.
    due: Option<Box<dyn SendData>>,
    /// Named timeouts registered on this stage. Slot 0 stays the unnamed timeout.
    named_slots: BTreeMap<TypeId, u64>,
    next_named_slot: u64,
}

impl Default for TimeoutHeap {
    fn default() -> Self {
        Self { entries: BTreeMap::new(), armed: None, due: None, named_slots: BTreeMap::new(), next_named_slot: 1 }
    }
}

impl TimeoutHeap {
    pub fn set(&mut self, slot: u64, when: Instant, msg: Box<dyn SendData>) {
        self.entries.insert(slot, (when, msg));
    }

    /// Slot for `id`, allocating the next free slot on first use.
    pub fn named_slot(&mut self, id: TypeId) -> u64 {
        if let Some(slot) = self.lookup_named_slot(id) {
            return slot;
        }
        let slot = self.next_named_slot;
        self.next_named_slot += 1;
        self.named_slots.insert(id, slot);
        slot
    }

    /// Slot previously allocated for `id`, if any.
    pub fn lookup_named_slot(&self, id: TypeId) -> Option<u64> {
        self.named_slots.get(&id).copied()
    }

    pub fn clear(&mut self, slot: u64) -> bool {
        self.entries.remove(&slot).is_some()
    }

    pub fn min_slot(&self) -> Option<(u64, Instant)> {
        self.entries.iter().min_by_key(|(_, (when, _))| *when).map(|(slot, (when, _))| (*slot, *when))
    }

    pub fn has_due(&self) -> bool {
        self.due.is_some()
    }

    pub fn armed_is_current_min(&self) -> bool {
        match (self.armed, self.min_slot()) {
            (Some((id, slot)), Some((min_slot, when))) => slot == min_slot && id.time() == when,
            (None, None) => true,
            _ => false,
        }
    }

    /// Park a fired timeout for receive. Returns false if this generation is no longer armed.
    ///
    /// The tokio runtime cannot cancel an already-sleeping future when a slot is re-armed
    /// with a later deadline, so [`fire`](Self::fire) must match both slot and [`ScheduleId`].
    pub fn fire(&mut self, slot: u64, id: ScheduleId) -> bool {
        match self.armed {
            Some((armed_id, armed_slot)) if armed_slot == slot && armed_id == id => {}
            _ => return false,
        }
        self.armed = None;
        let Some((_, msg)) = self.entries.remove(&slot) else {
            return false;
        };
        debug_assert!(self.due.is_none());
        self.due = Some(msg);
        true
    }

    pub fn take_due(&mut self) -> Option<Box<dyn SendData>> {
        self.due.take()
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::Instant;

    #[test]
    fn fire_ignores_a_stale_generation() {
        let mut heap = TimeoutHeap::default();
        let t0 = Instant::at_offset(Duration::from_secs(1), Duration::ZERO);
        let t1 = Instant::at_offset(Duration::from_secs(5), Duration::ZERO);
        let old = ScheduleId::new(1, t0);
        let new = ScheduleId::new(2, t1);
        heap.set(0, t1, Box::new(7u32));
        heap.armed = Some((new, 0));
        assert!(!heap.fire(0, old));
        assert!(heap.armed.is_some());
        assert!(heap.fire(0, new));
        assert_eq!(heap.take_due().unwrap().cast_deserialize::<u32>().unwrap(), 7);
    }

    #[test]
    fn named_slots_start_after_the_unnamed_slot() {
        let mut heap = TimeoutHeap::default();
        let stop = TypeId::of::<Stop>();
        let idle = TypeId::of::<Idle>();
        assert_eq!(heap.named_slot(stop), 1);
        assert_eq!(heap.named_slot(idle), 2);
        assert_eq!(heap.named_slot(stop), 1);
        assert_eq!(heap.lookup_named_slot(TypeId::of::<Missing>()), None);
    }

    #[test]
    fn same_last_segment_types_get_distinct_slots() {
        let mut heap = TimeoutHeap::default();
        let left = heap.named_slot(TypeId::of::<left::Timeout>());
        let right = heap.named_slot(TypeId::of::<right::Timeout>());
        assert_ne!(left, right);
        assert_eq!(heap.named_slot(TypeId::of::<left::Timeout>()), left);
    }

    struct Stop;
    struct Idle;
    struct Missing;
    mod left {
        pub struct Timeout;
    }
    mod right {
        pub struct Timeout;
    }
}
