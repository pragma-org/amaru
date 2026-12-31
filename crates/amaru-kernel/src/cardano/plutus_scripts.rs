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

use indexmap::{IndexMap, map::Entry};

use crate::{HasScriptHash, Hash, PlutusScript, cbor, size::SCRIPT};

/// A non-empty set of Plutus scripts, kept in the order they arrived.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "Vec<PlutusScript<VERSION>>", into = "Vec<PlutusScript<VERSION>>")]
pub struct PlutusScripts<const VERSION: usize>(IndexMap<Hash<SCRIPT>, PlutusScript<VERSION>>);

impl<const VERSION: usize> PlutusScripts<VERSION> {
    pub fn iter(&self) -> impl ExactSizeIterator<Item = (&Hash<SCRIPT>, &PlutusScript<VERSION>)> {
        self.0.iter()
    }

    fn insert(&mut self, script: PlutusScript<VERSION>) -> Result<(), PlutusScriptsError> {
        match self.0.entry(script.script_hash()) {
            Entry::Occupied(entry) => Err(PlutusScriptsError::Duplicate(*entry.key())),
            Entry::Vacant(entry) => {
                entry.insert(script);
                Ok(())
            }
        }
    }

    fn non_empty(self) -> Result<Self, PlutusScriptsError> {
        if self.0.is_empty() { Err(PlutusScriptsError::Empty) } else { Ok(self) }
    }
}

/// `IndexMap` ignores order when comparing.
impl<const VERSION: usize> PartialEq for PlutusScripts<VERSION> {
    fn eq(&self, other: &Self) -> bool {
        self.0.iter().eq(other.0.iter())
    }
}

impl<const VERSION: usize> Eq for PlutusScripts<VERSION> {}

impl<const VERSION: usize> TryFrom<Vec<PlutusScript<VERSION>>> for PlutusScripts<VERSION> {
    type Error = PlutusScriptsError;

    fn try_from(scripts: Vec<PlutusScript<VERSION>>) -> Result<Self, Self::Error> {
        let mut unique = Self(IndexMap::with_capacity(scripts.len()));
        for script in scripts {
            unique.insert(script)?;
        }
        unique.non_empty()
    }
}

impl<const VERSION: usize> From<PlutusScripts<VERSION>> for Vec<PlutusScript<VERSION>> {
    fn from(scripts: PlutusScripts<VERSION>) -> Self {
        scripts.0.into_values().collect()
    }
}

impl<C, const VERSION: usize> cbor::Encode<C> for PlutusScripts<VERSION>
where
    C: cbor::HasProtocolVersion,
{
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        if ctx.protocol_version() >= crate::protocol_version::PROTOCOL_VERSION_12 {
            e.tag(cbor::TAG_SET_258)?;
        }
        cbor::encode_variable_length_array(e, self.0.values(), ctx)?;
        Ok(())
    }
}

impl<'b, C, const VERSION: usize> cbor::Decode<'b, C> for PlutusScripts<VERSION>
where
    C: cbor::HasProtocolVersion,
{
    fn decode(d: &mut cbor::Decoder<'b>, ctx: &mut C) -> Result<Self, cbor::decode::Error> {
        if d.datatype()? == cbor::Type::Tag {
            let expected_tag = cbor::TAG_SET_258;
            if d.tag()? != expected_tag {
                return Err(cbor::decode::Error::tag_mismatch(expected_tag));
            }
        }

        let position = d.position();
        let mut scripts = Self(IndexMap::new());
        for script in d.array_iter_with(ctx)? {
            scripts.insert(script?).map_err(|e| cbor::decode::Error::message(e).at(position))?;
        }
        scripts.non_empty().map_err(|e| cbor::decode::Error::message(e).at(position))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PlutusScriptsError {
    #[error("empty set of scripts when expecting at least one")]
    Empty,
    #[error("found the script {0} more than once")]
    Duplicate(Hash<SCRIPT>),
}

#[cfg(test)]
mod tests {
    use test_case::test_case;

    use super::PlutusScripts;
    use crate::{HasScriptHash, from_cbor_no_leftovers, to_cbor};

    fn decode(s: &str) -> Result<PlutusScripts<3>, crate::cbor::decode::Error> {
        from_cbor_no_leftovers(hex::decode(s).unwrap().as_slice())
    }

    #[test_case("8341CC41AA41BB"; "definite array")]
    #[test_case("9F41CC41AA41BBFF"; "indefinite array")]
    #[test_case("D901028341CC41AA41BB"; "tagged set")]
    fn scripts_are_encoded_in_the_order_they_arrived(s: &str) {
        assert_eq!(hex::encode_upper(to_cbor(&decode(s).unwrap())), "8341CC41AA41BB");
    }

    #[test]
    fn scripts_are_paired_with_their_hash() {
        let scripts = decode("8341CC41AA41BB").unwrap();
        assert!(scripts.iter().all(|(hash, script)| *hash == script.script_hash()));
    }

    #[test_case("80"; "empty")]
    #[test_case("8241AA5801AA"; "same script in two byte string encodings")]
    #[test_case("D81B8141AA"; "unknown tag")]
    fn from_cbor_failures(s: &str) {
        assert!(decode(s).is_err());
    }
}
