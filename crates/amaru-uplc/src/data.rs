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

use std::fmt;

use crate::{
    arena::Arena,
    binder::Eval,
    constant::{Constant, Integer, List, ListItem, ListItems, integer_from},
    flat::SimpleCtx,
    machine::MachineError,
};

/// Persistent arena-backed sequence of [`PlutusData`] elements, sharing the [`List`] representation.
#[derive(Clone, Copy)]
pub struct DataList<'a>(List<'a>);

impl<'a> DataList<'a> {
    pub fn from_slice(items: &'a [&'a PlutusData<'a>]) -> Self {
        Self(List::from_data_slice(items))
    }

    pub(crate) fn from_list(list: List<'a>) -> Self {
        Self(list)
    }

    #[allow(dead_code)]
    pub(crate) fn as_list(&self) -> List<'a> {
        self.0
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn get(&self, index: usize) -> Option<&'a PlutusData<'a>> {
        self.0.get_item(index).map(extract_data_item)
    }

    pub fn iter(&'a self) -> DataListIter<'a> {
        DataListIter { items: self.0.items() }
    }
}

#[expect(clippy::unreachable, clippy::wildcard_enum_match_arm)]
fn extract_data_item<'a>(item: ListItem<'a>) -> &'a PlutusData<'a> {
    match item {
        ListItem::Data(data) => data,
        ListItem::Constant(Constant::Data(data)) => data,
        _ => unreachable!("DataList only contains PlutusData elements"),
    }
}

pub struct DataListIter<'a> {
    items: ListItems<'a>,
}

impl<'a> Iterator for DataListIter<'a> {
    type Item = &'a PlutusData<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        self.items.next().map(extract_data_item)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.items.size_hint()
    }
}

impl ExactSizeIterator for DataListIter<'_> {}

impl<'a> IntoIterator for &'a DataList<'a> {
    type Item = &'a PlutusData<'a>;
    type IntoIter = DataListIter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl fmt::Debug for DataList<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_list().entries(self.iter()).finish()
    }
}

impl PartialEq for DataList<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len() && self.iter().eq(other.iter())
    }
}

/// Persistent arena-backed sequence of `(PlutusData, PlutusData)` map entries, sharing [`List`].
#[derive(Clone, Copy)]
pub struct DataMap<'a>(List<'a>);

impl<'a> DataMap<'a> {
    pub fn from_slice(items: &'a [(&'a PlutusData<'a>, &'a PlutusData<'a>)]) -> Self {
        Self(List::from_data_pairs(items))
    }

    pub(crate) fn from_list(list: List<'a>) -> Self {
        Self(list)
    }

    #[allow(dead_code)]
    pub(crate) fn as_list(&self) -> List<'a> {
        self.0
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn get(&self, index: usize) -> Option<(&'a PlutusData<'a>, &'a PlutusData<'a>)> {
        self.0.get_item(index).map(extract_data_pair)
    }

    pub fn iter(&'a self) -> DataMapIter<'a> {
        DataMapIter { items: self.0.items() }
    }
}

#[expect(clippy::unreachable, clippy::wildcard_enum_match_arm)]
fn extract_data_pair<'a>(item: ListItem<'a>) -> (&'a PlutusData<'a>, &'a PlutusData<'a>) {
    match item {
        ListItem::DataPair(key, value) => (key, value),
        ListItem::Constant(Constant::ProtoPair(_, _, Constant::Data(key), Constant::Data(value))) => (key, value),
        _ => unreachable!("DataMap only contains (PlutusData, PlutusData) entries"),
    }
}

pub struct DataMapIter<'a> {
    items: ListItems<'a>,
}

impl<'a> Iterator for DataMapIter<'a> {
    type Item = (&'a PlutusData<'a>, &'a PlutusData<'a>);

    fn next(&mut self) -> Option<Self::Item> {
        self.items.next().map(extract_data_pair)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.items.size_hint()
    }
}

impl ExactSizeIterator for DataMapIter<'_> {}

impl<'a> IntoIterator for &'a DataMap<'a> {
    type Item = (&'a PlutusData<'a>, &'a PlutusData<'a>);
    type IntoIter = DataMapIter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl fmt::Debug for DataMap<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_list().entries(self.iter()).finish()
    }
}

impl PartialEq for DataMap<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len() && self.iter().eq(other.iter())
    }
}

#[derive(Debug, PartialEq)]
pub enum PlutusData<'a> {
    Constr { tag: u64, fields: DataList<'a> },
    Map(DataMap<'a>),
    Integer(&'a Integer),
    ByteString(&'a [u8]),
    List(DataList<'a>),
}

impl<'a> PlutusData<'a> {
    pub fn constr(arena: &'a Arena, tag: u64, fields: &'a [&'a PlutusData<'a>]) -> &'a PlutusData<'a> {
        arena.alloc(PlutusData::Constr { tag, fields: DataList::from_slice(fields) })
    }

    pub(crate) fn constr_from_list(arena: &'a Arena, tag: u64, fields: DataList<'a>) -> &'a PlutusData<'a> {
        arena.alloc(PlutusData::Constr { tag, fields })
    }

    pub fn list(arena: &'a Arena, items: &'a [&'a PlutusData<'a>]) -> &'a PlutusData<'a> {
        arena.alloc(PlutusData::List(DataList::from_slice(items)))
    }

    pub(crate) fn list_from_list(arena: &'a Arena, items: DataList<'a>) -> &'a PlutusData<'a> {
        arena.alloc(PlutusData::List(items))
    }

    pub fn map(arena: &'a Arena, items: &'a [(&'a PlutusData<'a>, &'a PlutusData<'a>)]) -> &'a PlutusData<'a> {
        arena.alloc(PlutusData::Map(DataMap::from_slice(items)))
    }

    pub(crate) fn map_from_list(arena: &'a Arena, items: DataMap<'a>) -> &'a PlutusData<'a> {
        arena.alloc(PlutusData::Map(items))
    }

    pub fn integer(arena: &'a Arena, i: &'a Integer) -> &'a PlutusData<'a> {
        arena.alloc(PlutusData::Integer(i))
    }

    pub fn integer_from(arena: &'a Arena, i: i128) -> &'a PlutusData<'a> {
        arena.alloc(PlutusData::Integer(integer_from(arena, i)))
    }

    pub fn byte_string(arena: &'a Arena, bytes: &'a [u8]) -> &'a PlutusData<'a> {
        arena.alloc(PlutusData::ByteString(bytes))
    }

    pub fn from_cbor(arena: &'a Arena, cbor: &'_ [u8]) -> Result<&'a PlutusData<'a>, minicbor::decode::Error> {
        minicbor::decode_with(cbor, &mut SimpleCtx { arena })
    }

    pub fn unwrap_constr<V>(&'a self) -> Result<(&'a u64, &'a DataList<'a>), MachineError<'a, V>>
    where
        V: Eval<'a>,
    {
        #[expect(clippy::wildcard_enum_match_arm)]
        match self {
            PlutusData::Constr { tag, fields } => Ok((tag, fields)),
            _ => Err(MachineError::malformed_data(self)),
        }
    }

    pub fn unwrap_map<V>(&'a self) -> Result<&'a DataMap<'a>, MachineError<'a, V>>
    where
        V: Eval<'a>,
    {
        #[expect(clippy::wildcard_enum_match_arm)]
        match self {
            PlutusData::Map(fields) => Ok(fields),
            _ => Err(MachineError::malformed_data(self)),
        }
    }

    pub fn unwrap_integer<V>(&'a self) -> Result<&'a Integer, MachineError<'a, V>>
    where
        V: Eval<'a>,
    {
        #[expect(clippy::wildcard_enum_match_arm)]
        match self {
            PlutusData::Integer(i) => Ok(i),
            _ => Err(MachineError::malformed_data(self)),
        }
    }

    pub fn unwrap_byte_string<V>(&'a self) -> Result<&'a [u8], MachineError<'a, V>>
    where
        V: Eval<'a>,
    {
        #[expect(clippy::wildcard_enum_match_arm)]
        match self {
            PlutusData::ByteString(bytes) => Ok(bytes),
            _ => Err(MachineError::malformed_data(self)),
        }
    }

    pub fn unwrap_list<V>(&'a self) -> Result<&'a DataList<'a>, MachineError<'a, V>>
    where
        V: Eval<'a>,
    {
        #[expect(clippy::wildcard_enum_match_arm)]
        match self {
            PlutusData::List(items) => Ok(items),
            _ => Err(MachineError::malformed_data(self)),
        }
    }

    pub fn constant(&'a self, arena: &'a Arena) -> &'a Constant<'a> {
        Constant::data(arena, self)
    }

    pub fn to_bytes<V>(&'a self, arena: &'a Arena) -> Result<&'a [u8], MachineError<'a, V>>
    where
        V: Eval<'a>,
    {
        minicbor::to_vec(self)
            .map(|vec| arena.alloc(vec) as &'a [u8])
            .map_err(|_| MachineError::serialization_error(self))
    }
}
