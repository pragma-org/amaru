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

/// Check that a CBOR round trip preserves the original value.
/// The default context is `()`. Pass a protocol version or storage context after a semicolon.
///
/// Requires:
/// - proptest
///
/// Usage:
///
/// # ```
/// # prop_cbor_roundtrip!(MyType, my_strategy())
/// #
/// # // Or with an explicit test title in case a module contains multiple calls to the macro:
/// # prop_cbor_roundtrip!(prop_cbor_roundtrip_MyType, MyType, my_strategy())
/// #
/// # // Or with just the type when it implements `proptest::Arbitrary`:
/// # prop_cbor_roundtrip!(MyType)
/// #
/// # // For a versioned type:
/// # prop_cbor_roundtrip!(MyType; amaru_kernel::protocol_version::DEFAULT)
/// #
/// # // For a stored type:
/// # prop_cbor_roundtrip!(MyType; amaru_kernel::cbor::Storage)
/// # ```
#[macro_export]
macro_rules! prop_cbor_roundtrip {
    ($title:ident, $ty:ty, $strategy:expr; ()) => {
        $crate::prop_cbor_roundtrip!(
            @test $title, $ty, $strategy; ToCbor, encode, decode_no_leftovers
        );
    };

    ($title:ident, $ty:ty, $strategy:expr; $context:expr) => {
        $crate::prop_cbor_roundtrip!(
            @test $title, $ty, $strategy; ToCborWith, encode_with, decode_with_no_leftovers, $context
        );
    };

    (@test $title:ident, $ty:ty, $strategy:expr; $codec:ident, $encode:ident, $decode:ident $(, $context:expr)?) => {
        proptest::proptest! {
            #[test]
            fn $title(val in $strategy) {
                use $crate::BytesExt as _;
                let bytes = $crate::$codec::$encode(&val $(, &mut { $context })?);
                let decoded: ::std::result::Result<$ty, _> =
                    bytes.$decode($(&mut { $context })?).map_err(|e| e.to_string());
                proptest::prop_assert_eq!(Ok(val), decoded, "bytes: {}", hex::encode(&bytes));
            }
        }
    };

    ($title:ident, $ty:ty, $strategy:expr) => {
        $crate::prop_cbor_roundtrip!($title, $ty, $strategy; ());
    };

    ($ty:ty, $strategy:expr; $($context:tt)+) => {
        $crate::prop_cbor_roundtrip!(prop_cbor_roundtrip, $ty, $strategy; $($context)+);
    };

    ($ty:ty, $strategy:expr) => {
        $crate::prop_cbor_roundtrip!(prop_cbor_roundtrip, $ty, $strategy);
    };

    ($ty:ty; $($context:tt)+) => {
        $crate::prop_cbor_roundtrip!(prop_cbor_roundtrip, $ty, proptest::prelude::any::<$ty>(); $($context)+);
    };

    ($ty:ty) => {
        $crate::prop_cbor_roundtrip!(prop_cbor_roundtrip, $ty, proptest::prelude::any::<$ty>());
    };
}

/// Check a storage round trip using a kernel type's default generator or a custom strategy.
#[cfg(any(test, feature = "test-utils"))]
#[macro_export]
macro_rules! storage_roundtrip {
    ($name:ident, $ty:ident) => {
        $crate::storage_roundtrip!($name, $crate::$ty, proptest::prelude::any::<$crate::$ty>());
    };
    ($name:ident, $ty:ty, $strategy:expr) => {
        $crate::prop_cbor_roundtrip!($name, $ty, $strategy; $crate::cbor::Storage);
    };
}

/// Easily create a hash from a hex-encoded literal string. Useful for testing.
///
/// Requires:
/// - hex
///
/// Usage:
///
/// # ```
/// # let my_hash32: Hash<32> = hash!("a7c4477e9fcfd519bf7dcba0d4ffe35a399125534bc8c60fa89ff6b50a060a7a"),
/// # let my_hash28: Hash<28> = hash!("a7c4477e9fcfd519bf7dcba0d4ffe35a399125534bc8c60fa89ff6b5"),
/// # ```
#[macro_export]
macro_rules! hash {
    ($str:literal $(,)?) => {{
        // Raise a compile-time error if the literal string is looking dubious
        const _ASSERT_IS_HEX: () = {
            let bytes = $str.as_bytes();
            let mut i = 0;
            while i < bytes.len() {
                match bytes[i] {
                    b'0'..=b'9' | b'a'..=b'f' | b'A'..=b'F' => {}
                    _ => panic!("not a valid hex literal"),
                }
                i += 1;
            }
            if i != 64 && i != 56 {
                panic!("invalid hash literal length");
            }
        };
        $crate::Hash::try_from(hex::decode($str).unwrap().as_slice()).unwrap()
    }};
}

/// Like 'include_cbor!', but do not panic when failing to decode. Return a Result instead.
#[macro_export]
macro_rules! try_include_cbor {
    ($filepath:expr, $protocol_version:expr) => {
        $crate::BytesExt::decode_versioned_no_leftovers(
            include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/", $filepath,)).as_slice(),
            &$protocol_version,
        )
    };
    ($filepath:expr) => {
        $crate::try_include_cbor!($filepath, $crate::protocol_version::DEFAULT)
    };
}

/// Includes and deserialize a CBOR-encoded test data file. The file must located under the
/// project's tests/data folder, relative to the project's Cargo.toml.
#[macro_export]
macro_rules! include_cbor {
    ($filepath:expr, $protocol_version:expr) => {
        $crate::try_include_cbor!($filepath, $protocol_version).expect(concat!("invalid cbor file: ", $filepath))
    };
    ($filepath:expr) => {
        $crate::try_include_cbor!($filepath).expect(concat!("invalid cbor file: ", $filepath))
    };
}

/// Includes and deserialize a JSON-encoded test data file. The file must located under the
/// project's tests/data folder, relative to the project's Cargo.toml.
#[macro_export]
macro_rules! include_json {
    ($filepath:expr) => {{
        $crate::json::from_str(include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/", $filepath,)))
            .expect(concat!("invalid json file: ", $filepath))
    }};
}
