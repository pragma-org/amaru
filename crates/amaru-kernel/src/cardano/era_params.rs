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

use std::time::Duration;

#[cfg(any(test, feature = "test-utils"))]
use proptest::prelude::{Arbitrary, BoxedStrategy, Strategy, any};

use crate::{EraBound, EraName};

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct EraParams {
    pub epoch_size_slots: u64,
    #[serde(with = "crate::utils::serde::millis")]
    pub slot_length: Duration,
    pub era_name: EraName,
}

impl EraParams {
    pub fn new(epoch_size_slots: u64, slot_length: Duration, era_name: EraName) -> Option<Self> {
        if epoch_size_slots == 0 {
            return None;
        }
        if slot_length.is_zero() {
            return None;
        }
        Some(EraParams { epoch_size_slots, slot_length, era_name })
    }

    pub fn from_bounds(start: &EraBound, end: &EraBound, era_name: EraName) -> Option<Self> {
        if end.slot <= start.slot || end.epoch <= start.epoch {
            if end.slot == start.slot && end.epoch == start.epoch {
                return Some(Self { epoch_size_slots: 0, slot_length: Duration::from_secs(1), era_name });
            }

            return None;
        }

        let slots_elapsed = end.slot.as_u64() - start.slot.as_u64();
        let epochs_elapsed = end.epoch - start.epoch;
        let time_elapsed = end.time.saturating_sub(start.time);

        let epoch_size_slots = slots_elapsed / epochs_elapsed.as_u64();
        let slot_length = Duration::from_millis(time_elapsed.as_millis() as u64 / slots_elapsed);

        Some(Self { epoch_size_slots, slot_length, era_name })
    }
}

#[cfg(any(test, feature = "test-utils"))]
impl Arbitrary for EraParams {
    type Parameters = ();
    type Strategy = BoxedStrategy<Self>;

    fn arbitrary_with(_: Self::Parameters) -> Self::Strategy {
        (1u64..65535, 1u64..65535, any::<EraName>())
            .prop_map(|(epoch_size_slots, slot_length, era_name)| EraParams {
                epoch_size_slots,
                slot_length: Duration::from_secs(slot_length),
                era_name,
            })
            .boxed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_length_is_serialized_in_milliseconds() {
        let params = EraParams::new(100, Duration::from_millis(250), EraName::Conway).unwrap();
        let json = serde_json::to_value(&params).unwrap();
        assert_eq!(json["slot_length"], 250);
        assert_eq!(serde_json::from_value::<EraParams>(json).unwrap(), params);
    }
}
