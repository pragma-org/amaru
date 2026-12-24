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
pub use contexts::{
    BytesExt, CodecContext, DecoderExt, EncoderExt, HasDecodingContext, HasEncodingContext, Storage, ToCbor,
    ToCborWith, ToStoredCbor, ToVersionedCbor, decode_bytes_v12, decode_string_v12, heterogeneous_array_v12,
};
pub use serialised_as_array::SerialisedAsArray;
pub use serialised_as_cbor::SerialisedAsCbor;
pub use serialised_as_pico::SerialisedAsPico;
#[cfg(any(test, feature = "test-utils"))]
pub use skip::Skip;

mod contexts;
mod serialised_as_array;
mod serialised_as_cbor;
mod serialised_as_pico;
#[cfg(any(test, feature = "test-utils"))]
mod skip;

#[cfg(any(test, feature = "test-utils"))]
mod cbor_array;
#[cfg(any(test, feature = "test-utils"))]
mod cbor_map;
