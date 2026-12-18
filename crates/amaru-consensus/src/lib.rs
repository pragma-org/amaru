// Copyright 2024 PRAGMA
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

#![feature(exhaustive_patterns)]
#![deny(clippy::future_not_send)]

#[cfg(all(not(target_family = "wasm"), not(target_arch = "riscv32")))]
const _: () = amaru_deps::AMARU_DEPS_USED;

pub mod block_validator;
pub mod consensus_mode;
pub mod effect_timings;
pub mod effects;
pub mod errors;
pub mod events;
pub mod performance;
pub mod stages;
pub mod store;
pub mod validate_header;

#[cfg(test)]
pub(crate) mod test {
    macro_rules! include_header {
        ($name:ident, $slot:expr) => {
            static $name: std::sync::LazyLock<Header> = std::sync::LazyLock::new(|| {
                use amaru_kernel::{BytesExt, PROTOCOL_VERSION_11};

                let data = include_bytes!(concat!("../tests/data/headers/preprod_", $slot, ".cbor"));
                data.decode_versioned(&PROTOCOL_VERSION_11).expect("invalid header")
            });
        };
    }

    pub(crate) use include_header;
}
