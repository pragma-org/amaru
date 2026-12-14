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

//! Consensus storage round trips and chain DB v6 fixtures verified against Amaru 6dd47348fd60.

use amaru_kernel::{Epoch, HeaderHash, Nonce, storage_roundtrip};
use amaru_ouroboros_traits::Nonces;
use proptest::prelude::*;

storage_roundtrip!(header, Header);
storage_roundtrip!(network_tip, NetworkTip);
storage_roundtrip!(nonces, Nonces, any_nonces());

prop_compose! {
    fn any_nonces()(
        active in any::<Nonce>(),
        evolving in any::<Nonce>(),
        candidate in any::<Nonce>(),
        tail in any::<HeaderHash>(),
        epoch in any::<Epoch>(),
    ) -> Nonces {
        Nonces { active, evolving, candidate, tail, epoch }
    }
}

mod non_regression {
    use amaru_kernel::{
        BlockHeight, BytesExt, Epoch, Header, IsHeader, NetworkTip, Nonce, Point, Slot, ToStoredCbor, hash,
    };
    use amaru_ouroboros_traits::Nonces;

    /// Generated at 6dd47348fd60 by decoding the preprod header at slot 70070331 and
    /// calling `to_cbor(&header)`, as RocksDB's `put_header` did for chain DB v6.
    #[test]
    fn reads_chain_db_v6_header() {
        let bytes = include_bytes!("../../../tests/data/storage/v6/header_preprod_70070331.cbor");
        let header: Header = bytes.decode_stored_default_no_leftovers().unwrap();
        assert_eq!(header.point(), preprod_point());
        assert_eq!(header.encode_stored_default().as_slice(), bytes);
    }

    #[test]
    fn reads_chain_db_v6_network_tip() {
        let bytes =
            hex::decode("82821a042d303b5820076218aa483344e34620d3277542ecc9e7b382ae2407a60e177bc3700548364c1a0028b474")
                .unwrap();
        assert_eq!(
            bytes.decode_stored_default_no_leftovers::<NetworkTip>().unwrap(),
            NetworkTip::from(preprod_point())
        );
    }

    #[test]
    fn reads_chain_db_v6_nonces() {
        let bytes = hex::decode(concat!(
            "9f",
            "58201111111111111111111111111111111111111111111111111111111111111111",
            "58202222222222222222222222222222222222222222222222222222222222222222",
            "58203333333333333333333333333333333333333333333333333333333333333333",
            "5820076218aa483344e34620d3277542ecc9e7b382ae2407a60e177bc3700548364c",
            "18a5ff",
        ))
        .unwrap();
        let expected = Nonces {
            active: Nonce::from([0x11; 32]),
            evolving: Nonce::from([0x22; 32]),
            candidate: Nonce::from([0x33; 32]),
            tail: preprod_point().hash(),
            epoch: Epoch::from(165),
        };
        assert_eq!(bytes.decode_stored_default_no_leftovers::<Nonces>().unwrap(), expected);
    }

    fn preprod_point() -> Point {
        Point::Specific(
            Slot::from(70_070_331u64),
            hash!("076218aa483344e34620d3277542ecc9e7b382ae2407a60e177bc3700548364c"),
            BlockHeight::from(2_667_636),
        )
    }
}
