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

use amaru_kernel::{BytesExt, cbor, cbor::Storage};

pub mod accounts;
pub mod cc_members;
pub mod dreps;
pub mod pools;
pub mod pots;
pub mod proposals;
pub mod recently_pruned_proposals;
pub mod recently_unregistered_accounts;
pub mod slots;
pub mod utxo;
pub mod votes;

#[expect(clippy::panic)]
pub fn unsafe_decode<T: for<'d> cbor::Decode<'d, Storage>>(bytes: &[u8], storage: &Storage) -> T {
    bytes.decode_stored_no_leftovers(storage).unwrap_or_else(|e| {
        panic!("unable to decode {} from CBOR ({}): {e:?}", std::any::type_name::<T>(), hex::encode(bytes))
    })
}

#[cfg(test)]
mod tests {
    mod storage_roundtrip;
}
