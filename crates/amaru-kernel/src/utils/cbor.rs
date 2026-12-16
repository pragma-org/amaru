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

#[cfg(any(test, feature = "test-utils"))]
pub use cbor_array::CborArray;
#[cfg(any(test, feature = "test-utils"))]
pub use cbor_map::CborMap;
pub use serialised_as_array::SerialisedAsArray;
pub use serialised_as_cbor::SerialisedAsCbor;
pub use serialised_as_millis::SerialisedAsMillis;
pub use serialised_as_pico::SerialisedAsPico;
pub use skip::Skip;
pub use versioned::{
    DecoderExt, EncoderExt, HasProtocolVersion, decode_bytes_v12, decode_string_v12, from_cbor, from_cbor_no_leftovers,
    from_versioned_cbor, from_versioned_cbor_no_leftovers, heterogeneous_array_v12, to_cbor, to_versioned_cbor,
};

mod serialised_as_array;
mod serialised_as_cbor;
mod serialised_as_millis;
mod serialised_as_pico;
mod skip;
mod versioned;

#[cfg(any(test, feature = "test-utils"))]
mod cbor_array;
#[cfg(any(test, feature = "test-utils"))]
mod cbor_map;
