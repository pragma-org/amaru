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

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::{DataList, DataMap, PlutusData};
    use crate::arena::Arena;

    #[derive(Debug, Clone, PartialEq)]
    enum RefData {
        Constr(u64, Vec<RefData>),
        Map(Vec<(RefData, RefData)>),
        Integer(i128),
        ByteString(Vec<u8>),
        List(Vec<RefData>),
    }

    impl RefData {
        fn to_plutus_data<'a>(&self, arena: &'a Arena, cons_spine: bool) -> &'a PlutusData<'a> {
            match self {
                Self::Integer(n) => PlutusData::integer_from(arena, *n),
                Self::ByteString(bytes) => PlutusData::byte_string(arena, arena.as_bump().alloc_slice_copy(bytes)),
                Self::Constr(tag, fields) => {
                    let list = build_data_list(arena, fields, cons_spine);
                    PlutusData::constr_from_list(arena, *tag, list)
                }
                Self::List(items) => {
                    let list = build_data_list(arena, items, cons_spine);
                    PlutusData::list_from_list(arena, list)
                }
                Self::Map(entries) => {
                    let map = build_data_map(arena, entries, cons_spine);
                    PlutusData::map_from_list(arena, map)
                }
            }
        }

        /// Produce a structurally close variant that differs at a single leaf, tag, or length.
        fn mutate(&self) -> Self {
            match self {
                Self::Integer(n) => Self::Integer(n.wrapping_add(1)),
                Self::ByteString(bytes) => {
                    let mut out = bytes.clone();
                    out.push(0xFF);
                    Self::ByteString(out)
                }
                Self::Constr(tag, fields) => {
                    if let Some((last, prefix)) = fields.split_last() {
                        let mut next = prefix.to_vec();
                        next.push(last.mutate());
                        Self::Constr(*tag, next)
                    } else {
                        Self::Constr(tag.wrapping_add(1), Vec::new())
                    }
                }
                Self::List(items) => {
                    if let Some((last, prefix)) = items.split_last() {
                        let mut next = prefix.to_vec();
                        next.push(last.mutate());
                        Self::List(next)
                    } else {
                        Self::List(vec![Self::Integer(0)])
                    }
                }
                Self::Map(entries) => {
                    if let Some(((k, v), prefix)) = entries.split_last() {
                        let mut next = prefix.to_vec();
                        next.push((k.clone(), v.mutate()));
                        Self::Map(next)
                    } else {
                        Self::Map(vec![(Self::Integer(0), Self::Integer(0))])
                    }
                }
            }
        }
    }

    fn build_data_list<'a>(arena: &'a Arena, items: &[RefData], cons_spine: bool) -> DataList<'a> {
        let converted: Vec<_> = items.iter().map(|item| item.to_plutus_data(arena, cons_spine)).collect();
        if !cons_spine {
            return DataList::from_slice(arena.as_bump().alloc_slice_copy(&converted));
        }
        // Build a mixed Cons + Flat tail so both spine forms are exercised.
        let split = converted.len() / 2;
        let mut list = DataList::from_slice(arena.as_bump().alloc_slice_copy(&converted[split..]));
        for &item in converted[..split].iter().rev() {
            list = DataList::cons(arena, item, arena.alloc(list));
        }
        list
    }

    fn build_data_map<'a>(arena: &'a Arena, entries: &[(RefData, RefData)], cons_spine: bool) -> DataMap<'a> {
        let converted: Vec<_> = entries
            .iter()
            .map(|(k, v)| (k.to_plutus_data(arena, cons_spine), v.to_plutus_data(arena, cons_spine)))
            .collect();
        if !cons_spine {
            return DataMap::from_slice(arena.as_bump().alloc_slice_copy(&converted));
        }
        let split = converted.len() / 2;
        let mut map = DataMap::from_slice(arena.as_bump().alloc_slice_copy(&converted[split..]));
        for &entry in converted[..split].iter().rev() {
            map = DataMap::cons(arena, entry, arena.alloc(map));
        }
        map
    }

    fn any_ref_data() -> impl Strategy<Value = RefData> {
        let leaf = prop_oneof![
            any::<i64>().prop_map(|n| RefData::Integer(n as i128)),
            prop::collection::vec(any::<u8>(), 0..16).prop_map(RefData::ByteString),
        ];
        leaf.prop_recursive(4, 64, 4, |inner| {
            prop_oneof![
                (0u64..8, prop::collection::vec(inner.clone(), 0..4)).prop_map(|(tag, fs)| RefData::Constr(tag, fs)),
                prop::collection::vec(inner.clone(), 0..4).prop_map(RefData::List),
                prop::collection::vec((inner.clone(), inner), 0..4).prop_map(RefData::Map),
            ]
        })
    }

    proptest! {
        #[test]
        fn iterative_eq_matches_derived_eq_oracle(left in any_ref_data(), right in any_ref_data()) {
            let arena = Arena::new();
            let expected = left == right;
            let left_flat = left.to_plutus_data(&arena, false);
            let left_cons = left.to_plutus_data(&arena, true);
            let right_flat = right.to_plutus_data(&arena, false);
            let right_cons = right.to_plutus_data(&arena, true);

            prop_assert_eq!(left_flat == right_flat, expected);
            prop_assert_eq!(left_cons == right_flat, expected);
            prop_assert_eq!(left_flat == right_cons, expected);
            prop_assert_eq!(left_cons == right_cons, expected);

            // Reflexivity across representations and sensitivity to deep single-node mutations.
            prop_assert_eq!(left_flat, left_cons);
            let mutated = left.mutate();
            let mutated_flat = mutated.to_plutus_data(&arena, false);
            let mutated_cons = mutated.to_plutus_data(&arena, true);
            prop_assert_eq!(left_flat == mutated_flat, left == mutated);
            prop_assert_eq!(left_cons == mutated_cons, left == mutated);
        }
    }
}
