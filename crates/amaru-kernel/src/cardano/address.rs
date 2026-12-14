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

use std::{fmt, str::FromStr};

use minicbor::{Decode, Encode};

use crate::{AsShelley, Credential, HasOwnership, Network, cbor, hash, size};

pub mod byron;
pub use byron::ByronAddress;

pub mod shelley;
pub use shelley::ShelleyAddress;

pub mod pointer;
pub use pointer::AddressPointer;

mod stake_reference;
pub use stake_reference::StakeReference;

mod address_type;
pub use address_type::AddressType;

use crate::cbor::HasDecodingContext;

#[derive(Debug, Clone, PartialEq, Eq, std::hash::Hash)]
pub enum Address {
    Byron(ByronAddress),
    Shelley(ShelleyAddress),
}

/// This data type requires a [DecodingContext](crate::cbor::HasDecodingContext):
/// - To decode data given a protocol version: as the recipient address in a transaction output.
/// - To decode data stored in the database: as the address in a UTxO entry.
impl<'b, C: HasDecodingContext> Decode<'b, C> for Address {
    fn decode(d: &mut minicbor::Decoder<'_>, ctx: &mut C) -> Result<Self, minicbor::decode::Error> {
        let bytes = cbor::decode_bytes_v12(d, ctx)?;
        let address = Self::from_bytes(&bytes).ok_or(minicbor::decode::Error::message("Invalid address"))?;

        // Conformance: from protocol version 9, the Haskell node reads the pointer of an address with `decodePtr`
        // and rejects any byte after it. Before, it accepted both, so `from_bytes` stays lenient for older data.
        if ctx.requires_strict_address_pointer()
            && address.has_pointer()
            && AddressPointer::parse_strict(&bytes[1 + size::CREDENTIAL..]).is_none()
        {
            return Err(minicbor::decode::Error::message("Invalid pointer address"));
        }

        Ok(address)
    }
}

/// This data type requires an [EncodingContext](crate::cbor::HasEncodingContext):
/// - To encode data given a protocol version: as the address when measuring an output rebuilt from a snapshot.
/// - To encode data stored in the database: as the address in a UTxO entry.
impl<C: cbor::HasEncodingContext> Encode<C> for Address {
    fn encode<W: minicbor::encode::Write>(
        &self,
        e: &mut minicbor::Encoder<W>,
        _ctx: &mut C,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        e.bytes(&self.to_vec())?;
        Ok(())
    }
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Byron(x) => f.write_str(&x.to_base58()),
            Self::Shelley(x) => f.write_str(&x.to_bech32()),
        }
    }
}

impl FromStr for Address {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, ()> {
        if let Some(addr) = Address::from_bech32(s) {
            return Ok(addr);
        }

        if let Some(addr) = ByronAddress::from_base58(s) {
            return Ok(Address::Byron(addr));
        }

        if let Some(addr) = Address::from_hex(s) {
            return Ok(addr);
        }

        Err(())
    }
}

impl Address {
    pub fn is_locked_by_script(&self) -> bool {
        matches!(self.as_shelley().map(|addr| addr.owner()), Some(Credential::ScriptHash(_)))
    }

    /// Tries to encode an Address into a bech32 string
    pub fn to_bech32(&self) -> Option<String> {
        match self {
            Address::Byron(_) => None,
            Address::Shelley(x) => Some(x.to_bech32()),
        }
    }

    /// Tries to parse a bech32 value into an Address
    pub fn from_bech32(s: &str) -> Option<Self> {
        let (_hrp, bytes) = bech32::decode(s).ok()?;
        Self::from_bytes(&bytes)
    }

    // Tries to decode the raw bytes of an address
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let header = *bytes.first()?;

        let payload = &bytes[1..];

        match AddressType::try_from_header_byte(header)? {
            AddressType::Type0 => parse_type_0(header, payload),
            AddressType::Type1 => parse_type_1(header, payload),
            AddressType::Type2 => parse_type_2(header, payload),
            AddressType::Type3 => parse_type_3(header, payload),
            AddressType::Type4 => parse_type_4(header, payload),
            AddressType::Type5 => parse_type_5(header, payload),
            AddressType::Type6 => parse_type_6(header, payload),
            AddressType::Type7 => parse_type_7(header, payload),
            AddressType::Type8 => parse_type_8(header, payload),
            AddressType::Type14 | AddressType::Type15 => None,
        }
    }

    // Tries to parse a hex value into an Address
    pub fn from_hex(bytes: &str) -> Option<Self> {
        let bytes = hex::decode(bytes).ok()?;
        Self::from_bytes(&bytes)
    }

    /// Gets the network assoaciated with this address
    pub fn network(&self) -> Network {
        match self {
            Address::Byron(x) => x.network(),
            Address::Shelley(x) => x.network(),
        }
    }

    /// Indicates if this address delegates through a pointer to a stake registration certificate
    pub fn has_pointer(&self) -> bool {
        matches!(self, Address::Shelley(x) if matches!(x.delegation(), Some(StakeReference::Pointer(..))))
    }

    /// Indicates if this is address includes a script hash
    pub fn has_script(&self) -> bool {
        match self {
            Address::Byron(_) => false,
            Address::Shelley(x) => x.has_script(),
        }
    }

    pub fn to_vec(&self) -> Vec<u8> {
        match self {
            Address::Byron(x) => x.to_vec(),
            Address::Shelley(x) => x.to_vec(),
        }
    }

    pub fn to_hex(&self) -> String {
        match self {
            Address::Byron(x) => x.to_hex(),
            Address::Shelley(x) => x.to_hex(),
        }
    }
}

fn parse_network(header: u8) -> Option<Network> {
    Network::try_from(header & 0b0000_1111).ok()
}

macro_rules! parse_shelley_fn {
    ($name:tt, $payment:tt, pointer) => {
        fn $name(header: u8, payload: &[u8]) -> Option<Address> {
            if payload.len() < size::CREDENTIAL + 1 {
                return None;
            }

            let net = parse_network(header)?;

            let h1 = hash::try_from_slice::<{ size::CREDENTIAL }>(&payload[0..size::CREDENTIAL])?;
            let p1 = Credential::$payment(h1);
            let p2 = StakeReference::try_from_pointer(&payload[size::CREDENTIAL..])?;

            let addr = ShelleyAddress::new(net, p1, Some(p2));

            Some(Address::Shelley(addr))
        }
    };
    ($name:tt, $payment:tt, $delegation:tt) => {
        fn $name(header: u8, payload: &[u8]) -> Option<Address> {
            if payload.len() != 2 * size::CREDENTIAL {
                return None;
            }

            let net = parse_network(header)?;

            let h1 = hash::try_from_slice::<{ size::CREDENTIAL }>(&payload[0..size::CREDENTIAL])?;
            let p1 = Credential::$payment(h1);

            let h2 = hash::try_from_slice::<{ size::CREDENTIAL }>(&payload[size::CREDENTIAL..])?;
            let p2 = StakeReference::Credential(Credential::$delegation(h2));

            let addr = ShelleyAddress::new(net, p1, Some(p2));

            Some(Address::Shelley(addr))
        }
    };
    ($name:tt, $payment:tt) => {
        fn $name(header: u8, payload: &[u8]) -> Option<Address> {
            if payload.len() != size::CREDENTIAL {
                return None;
            }

            let net = parse_network(header)?;
            let h1 = hash::try_from_slice::<{ size::CREDENTIAL }>(&payload[0..size::CREDENTIAL])?;
            let p1 = Credential::$payment(h1);

            let addr = ShelleyAddress::new(net, p1, None);

            Some(Address::Shelley(addr))
        }
    };
}

// types 0-7 are Shelley addresses
parse_shelley_fn!(parse_type_0, KeyHash, KeyHash);
parse_shelley_fn!(parse_type_1, ScriptHash, KeyHash);
parse_shelley_fn!(parse_type_2, KeyHash, ScriptHash);
parse_shelley_fn!(parse_type_3, ScriptHash, ScriptHash);
parse_shelley_fn!(parse_type_4, KeyHash, pointer);
parse_shelley_fn!(parse_type_5, ScriptHash, pointer);
parse_shelley_fn!(parse_type_6, KeyHash);
parse_shelley_fn!(parse_type_7, ScriptHash);

// type 8 (1000) are Byron addresses
fn parse_type_8(header: u8, payload: &[u8]) -> Option<Address> {
    let vec = [&[header], payload].concat();
    ByronAddress::from_bytes(&vec).map(Address::Byron)
}

#[cfg(test)]
mod tests {
    use test_case::test_case;

    use super::{
        byron::fixtures::{TEST_VECTORS, address_with_indefinite_payload},
        *,
    };
    use crate::{BytesExt, PROTOCOL_VERSION_8, PROTOCOL_VERSION_10, ProtocolVersion, ToStoredCbor, protocol_version};

    #[test]
    fn roundtrip_byron_address() {
        for vector in TEST_VECTORS {
            let bytes = base58::FromBase58::from_base58(vector).unwrap();
            let address = Address::Byron(ByronAddress::from_bytes(&bytes).unwrap());
            let wrapped = <&cbor::bytes::ByteSlice>::from(bytes.as_slice()).encode_stored_default();
            assert_eq!(address.encode_stored_default(), wrapped);
            assert_eq!(wrapped.decode_stored_default_no_leftovers::<Address>().unwrap(), address);
            assert_eq!(wrapped.decode_versioned_no_leftovers::<Address>(&protocol_version::DEFAULT).unwrap(), address);
        }
    }

    #[test]
    fn reject_byron_address_with_indefinite_payload() {
        let lenient = address_with_indefinite_payload();
        let wrapped = <&cbor::bytes::ByteSlice>::from(lenient.as_slice()).encode_stored_default();
        assert!(wrapped.decode_versioned_no_leftovers::<Address>(&protocol_version::DEFAULT).is_err());
        assert!(wrapped.decode_stored_default_no_leftovers::<Address>().is_err());
    }

    /// A testnet pointer address, as the CBOR byte string of a transaction output.
    fn pointer_address(pointer: &[u8]) -> Vec<u8> {
        let address = [&[0x41][..], &[0x22; 28], pointer].concat();
        let mut bytes = Vec::new();
        cbor::Encoder::new(&mut bytes).bytes(&address).unwrap_or_else(|_| unreachable!());
        bytes
    }

    /// The Haskell node normalises a bad pointer and drops trailing bytes before protocol version 9,
    /// and rejects both from protocol version 9.
    #[test_case(PROTOCOL_VERSION_8, &[0x01, 0x02, 0x03] => true                     ; "valid pointer before v9")]
    #[test_case(PROTOCOL_VERSION_10, &[0x01, 0x02, 0x03] => true                    ; "valid pointer from v9")]
    #[test_case(PROTOCOL_VERSION_8, &[0x01, 0x02, 0x03, 0x00] => true               ; "byte after the pointer before v9")]
    #[test_case(PROTOCOL_VERSION_10, &[0x01, 0x02, 0x03, 0x00] => false             ; "byte after the pointer from v9")]
    #[test_case(PROTOCOL_VERSION_8, &[0x90, 0x80, 0x80, 0x80, 0x00, 0x02, 0x03] => true  ; "slot above 32 bits before v9")]
    #[test_case(PROTOCOL_VERSION_10, &[0x90, 0x80, 0x80, 0x80, 0x00, 0x02, 0x03] => false ; "slot above 32 bits from v9")]
    #[test_case(PROTOCOL_VERSION_10, &[0x01, 0x84, 0x80, 0x00, 0x03] => false       ; "transaction index above 16 bits from v9")]
    #[test_case(PROTOCOL_VERSION_10, &[0x01, 0x02, 0x84, 0x80, 0x00] => false       ; "certificate index above 16 bits from v9")]
    fn decode_pointer_address(version: ProtocolVersion, pointer: &[u8]) -> bool {
        pointer_address(pointer).decode_versioned_no_leftovers::<Address>(&version).is_ok()
    }
}
