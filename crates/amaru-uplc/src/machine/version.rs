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

use crate::{arena::Arena, constant::Integer};

/// The UPLC language version a program declares.
///
/// A serialised program may declare any three naturals, however large. Only the named versions
/// can be evaluated; every other one is kept as [`MachineVersion::Unknown`] so the program
/// still deserialises and re-encodes to the same bytes.
#[derive(Debug, PartialEq, Copy, Clone)]
pub enum MachineVersion<'a> {
    V1_0_0,
    V1_1_0,
    Unknown(UnknownMachineVersion<'a>),
}

/// A version other than the named ones. Only [`MachineVersion::new`] builds it, which is what
/// keeps a named version from also being representable as [`MachineVersion::Unknown`].
#[derive(Debug, PartialEq, Copy, Clone)]
pub struct UnknownMachineVersion<'a> {
    major: &'a Integer,
    minor: &'a Integer,
    patch: &'a Integer,
}

impl<'a> MachineVersion<'a> {
    pub fn new(arena: &'a Arena, major: Integer, minor: Integer, patch: Integer) -> Self {
        let one = Integer::from(1_u8);

        if major == one && patch.is_zero() {
            if minor.is_zero() {
                return Self::V1_0_0;
            }

            if minor == one {
                return Self::V1_1_0;
            }
        }

        Self::Unknown(UnknownMachineVersion {
            major: arena.alloc_integer(major),
            minor: arena.alloc_integer(minor),
            patch: arena.alloc_integer(patch),
        })
    }

    /// The major, minor and patch numbers, in that order.
    pub fn components(&self) -> [Integer; 3] {
        match self {
            Self::V1_0_0 => [Integer::from(1_u8), Integer::from(0_u8), Integer::from(0_u8)],
            Self::V1_1_0 => [Integer::from(1_u8), Integer::from(1_u8), Integer::from(0_u8)],
            Self::Unknown(version) => [version.major.clone(), version.minor.clone(), version.patch.clone()],
        }
    }

    pub fn is_constr_case_available(&self) -> bool {
        match self {
            Self::V1_0_0 => false,
            Self::V1_1_0 => true,
            Self::Unknown(version) => {
                let one = Integer::from(1_u8);
                (version.major, version.minor) >= (&one, &one)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use test_case::test_case;

    use super::*;

    fn version(arena: &Arena, major: u128, minor: u128, patch: u128) -> MachineVersion<'_> {
        MachineVersion::new(arena, Integer::from(major), Integer::from(minor), Integer::from(patch))
    }

    #[test_case(1, 0, 0 => true; "1.0.0")]
    #[test_case(1, 1, 0 => true; "1.1.0")]
    #[test_case(1, 0, 1 => false; "1.0.1")]
    #[test_case(1, 2, 0 => false; "1.2.0")]
    #[test_case(1 << 64, 0, 0 => false; "2^64.0.0")]
    fn only_named_versions_avoid_unknown(major: u128, minor: u128, patch: u128) -> bool {
        let arena = Arena::new();
        !matches!(version(&arena, major, minor, patch), MachineVersion::Unknown(_))
    }

    #[test_case(0, 9, 0 => false; "0.9.0")]
    #[test_case(1, 0, 0 => false; "1.0.0")]
    #[test_case(1, 0, 1 => false; "1.0.1")]
    #[test_case(1, 1, 0 => true; "1.1.0")]
    #[test_case(1, 2, 0 => true; "1.2.0")]
    #[test_case(2, 0, 0 => true; "2.0.0")]
    #[test_case(1 << 64, 0, 0 => true; "2^64.0.0")]
    fn constr_case_needs_at_least_1_1(major: u128, minor: u128, patch: u128) -> bool {
        let arena = Arena::new();
        version(&arena, major, minor, patch).is_constr_case_available()
    }

    #[test_case(1, 0, 0; "1.0.0")]
    #[test_case(1, 1, 0; "1.1.0")]
    #[test_case(3, 2, 1; "3.2.1")]
    #[test_case(1 << 64, 1 << 100, 7; "oversized components")]
    fn components_round_trip(major: u128, minor: u128, patch: u128) {
        let arena = Arena::new();
        let components = version(&arena, major, minor, patch).components();
        assert_eq!(components, [Integer::from(major), Integer::from(minor), Integer::from(patch)]);
    }
}
