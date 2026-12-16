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

use std::convert::Infallible;

use bumpalo::collections::Vec as BumpVec;

use crate::{
    arena::Arena,
    binder::Eval,
    constant::{Constant, Integer, List, ListIter, integer_from},
    flat::SimpleCtx,
    machine::MachineError,
};

/// Persistent arena-backed sequence of [`PlutusData`] elements.
pub type DataList<'a> = List<'a, &'a PlutusData<'a>>;

/// Iterator over [`DataList`] elements.
pub type DataListIter<'a> = ListIter<'a, &'a PlutusData<'a>>;

/// Persistent arena-backed sequence of `(PlutusData, PlutusData)` map entries.
pub type DataMap<'a> = List<'a, (&'a PlutusData<'a>, &'a PlutusData<'a>)>;

/// Iterator over [`DataMap`] entries.
pub type DataMapIter<'a> = ListIter<'a, (&'a PlutusData<'a>, &'a PlutusData<'a>)>;

#[derive(Debug)]
pub enum PlutusData<'a> {
    Constr { tag: u64, fields: DataList<'a> },
    Map(DataMap<'a>),
    Integer(&'a Integer),
    ByteString(&'a [u8]),
    List(DataList<'a>),
}

impl PartialEq for PlutusData<'_> {
    fn eq(&self, other: &Self) -> bool {
        enum EqFrame<'a> {
            Pair(&'a PlutusData<'a>, &'a PlutusData<'a>),
            List(DataListIter<'a>, DataListIter<'a>),
            Map(DataMapIter<'a>, DataMapIter<'a>),
        }

        let mut stack: Vec<EqFrame<'_>> = Vec::new();
        let mut current = Some((self, other));

        loop {
            let (left, right) = match current.take() {
                Some(pair) => pair,
                None => match stack.last_mut() {
                    None => return true,
                    Some(EqFrame::Pair(..)) => {
                        let Some(EqFrame::Pair(l, r)) = stack.pop() else {
                            continue;
                        };
                        (l, r)
                    }
                    Some(EqFrame::List(left_iter, right_iter)) => match (left_iter.next(), right_iter.next()) {
                        (Some(l), Some(r)) => (l, r),
                        (None, None) => {
                            stack.pop();
                            continue;
                        }
                        _ => return false,
                    },
                    Some(EqFrame::Map(left_iter, right_iter)) => match (left_iter.next(), right_iter.next()) {
                        (Some((lk, lv)), Some((rk, rv))) => {
                            stack.push(EqFrame::Pair(lv, rv));
                            (lk, rk)
                        }
                        (None, None) => {
                            stack.pop();
                            continue;
                        }
                        _ => return false,
                    },
                },
            };

            match (left, right) {
                (
                    PlutusData::Constr { tag: l_tag, fields: l_fields },
                    PlutusData::Constr { tag: r_tag, fields: r_fields },
                ) => {
                    if l_tag != r_tag || l_fields.len() != r_fields.len() {
                        return false;
                    }
                    if !l_fields.is_empty() {
                        stack.push(EqFrame::List(l_fields.iter(), r_fields.iter()));
                    }
                }
                (PlutusData::List(l_items), PlutusData::List(r_items)) => {
                    if l_items.len() != r_items.len() {
                        return false;
                    }
                    if !l_items.is_empty() {
                        stack.push(EqFrame::List(l_items.iter(), r_items.iter()));
                    }
                }
                (PlutusData::Map(l_map), PlutusData::Map(r_map)) => {
                    if l_map.len() != r_map.len() {
                        return false;
                    }
                    if !l_map.is_empty() {
                        stack.push(EqFrame::Map(l_map.iter(), r_map.iter()));
                    }
                }
                (PlutusData::Integer(l), PlutusData::Integer(r)) => {
                    if l != r {
                        return false;
                    }
                }
                (PlutusData::ByteString(l), PlutusData::ByteString(r)) => {
                    if l != r {
                        return false;
                    }
                }
                _ => return false,
            }
        }
    }
}

struct BumpWriter<'a>(BumpVec<'a, u8>);

impl minicbor::encode::Write for BumpWriter<'_> {
    type Error = Infallible;

    fn write_all(&mut self, buf: &[u8]) -> Result<(), Self::Error> {
        self.0.extend_from_slice(buf);
        Ok(())
    }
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
        let mut writer = BumpWriter(BumpVec::new_in(arena.as_bump()));
        minicbor::encode(self, &mut writer)
            .map(|()| writer.0.into_bump_slice() as &'a [u8])
            .map_err(|_| MachineError::serialization_error(self))
    }
}
