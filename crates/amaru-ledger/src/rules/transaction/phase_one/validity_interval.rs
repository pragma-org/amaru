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

use amaru_kernel::{Slot, ValidityInterval};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum InvalidValidityInterval {
    #[error("current slot {slot} not within transaction validity interval {validity_interval}")]
    OutsideValidityInterval { slot: Slot, validity_interval: ValidityInterval },
}

pub fn execute(validity_interval: ValidityInterval, current_slot: Slot) -> Result<(), InvalidValidityInterval> {
    if !validity_interval.includes(current_slot) {
        return Err(InvalidValidityInterval::OutsideValidityInterval { slot: current_slot, validity_interval });
    }

    Ok(())
}
