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

use std::fmt;

use super::{
    Constant,
    list::{List, ListIter},
};
use crate::{
    arena::Arena,
    data::{DataList, DataMap, PlutusData},
    typ::Type,
};

static EMPTY_DATA_LIST: List<'static, &'static PlutusData<'static>> = List::EMPTY;
static EMPTY_DATA_MAP: List<'static, (&'static PlutusData<'static>, &'static PlutusData<'static>)> = List::EMPTY;
static DATA_PAIR_TYPE: Type<'static> = Type::Pair(&Type::Data, &Type::Data);

/// Arena-backed payload for [`Constant::ProtoList`].
///
/// Internally, lists of `Data` and `(Data, Data)` pairs are stored unboxed so `ConstrData`,
/// `ListData`, `MapData`, `UnConstrData`, `UnListData`, and `UnMapData` share the same [`List`]
/// spine with [`PlutusData`] in O(1), while all other UPLC list types store their element [`Type`]
/// alongside a `List<&Constant>` behind a single arena reference. This keeps `ProtoList` at 16
/// bytes so [`Constant`] stays compact (24 bytes).
///
/// The underlying storage variants are intentionally encapsulated and not exposed in the
/// public API: constructing a list through [`ProtoList::from_constants`] (or
/// [`Constant::proto_list`]) guarantees that the storage representation always matches the
/// declared element [`Type`], preventing callers from pairing `Type::Data` or
/// `Type::Pair(Type::Data, Type::Data)` with a generic boxed list.
#[derive(Clone, Copy)]
pub struct ProtoList<'a> {
    repr: ProtoListRepr<'a>,
}

/// Arena-allocated payload for non-`Data` UPLC lists, bundling the element [`Type`] with its
/// inline [`List`] spine behind a single pointer so `ProtoList` remains 16 bytes.
pub(crate) struct GenericList<'a> {
    pub(crate) element_type: &'a Type<'a>,
    pub(crate) items: List<'a, &'a Constant<'a>>,
}

/// Crate-internal storage representation for [`ProtoList`].
///
/// Kept `pub(crate)` solely so Flat encoding can serialize elements without allocating temporary
/// [`Constant`] wrappers.
#[derive(Clone, Copy)]
pub(crate) enum ProtoListRepr<'a> {
    Generic(&'a GenericList<'a>),
    Data(&'a DataList<'a>),
    DataPairs(&'a DataMap<'a>),
}

impl<'a> ProtoList<'a> {
    fn from_generic(arena: &'a Arena, element_type: &'a Type<'a>, items: List<'a, &'a Constant<'a>>) -> Self {
        Self { repr: ProtoListRepr::Generic(arena.alloc(GenericList { element_type, items })) }
    }

    fn empty_data() -> Self {
        Self { repr: ProtoListRepr::Data(&EMPTY_DATA_LIST) }
    }

    fn empty_data_pairs() -> Self {
        Self { repr: ProtoListRepr::DataPairs(&EMPTY_DATA_MAP) }
    }

    pub(crate) fn from_data_list(list: &'a DataList<'a>) -> Self {
        Self { repr: ProtoListRepr::Data(list) }
    }

    pub(crate) fn from_data_slice(arena: &'a Arena, values: &'a [&'a PlutusData<'a>]) -> Self {
        if values.is_empty() { Self::empty_data() } else { Self::from_data_list(arena.alloc(List::from_slice(values))) }
    }

    pub(crate) fn from_data_map(map: &'a DataMap<'a>) -> Self {
        Self { repr: ProtoListRepr::DataPairs(map) }
    }

    pub(crate) fn from_data_pair_slice(
        arena: &'a Arena,
        values: &'a [(&'a PlutusData<'a>, &'a PlutusData<'a>)],
    ) -> Self {
        if values.is_empty() {
            Self::empty_data_pairs()
        } else {
            Self::from_data_map(arena.alloc(List::from_slice(values)))
        }
    }

    pub(crate) fn repr(&self) -> ProtoListRepr<'a> {
        self.repr
    }

    pub fn element_type(&self) -> &'a Type<'a> {
        match self.repr {
            ProtoListRepr::Generic(list) => list.element_type,
            ProtoListRepr::Data(_) => &Type::Data,
            ProtoListRepr::DataPairs(_) => &DATA_PAIR_TYPE,
        }
    }

    /// Builds a `ProtoList` using the canonical storage representation for `inner`.
    ///
    /// If `inner` is `Type::Data` or `Type::Pair(Type::Data, Type::Data)` and all elements match
    /// that type, they are unboxed into `Data` / `DataPairs`. Ill-typed slices fall back to a
    /// generic spine so runtime builtins can reject them with `TypeMismatch` rather than panicking.
    pub fn from_constants(arena: &'a Arena, inner: &'a Type<'a>, values: &'a [&'a Constant<'a>]) -> Self {
        match inner {
            Type::Data => {
                if values.is_empty() {
                    return Self::empty_data();
                }
                let mut data = bumpalo::collections::Vec::with_capacity_in(values.len(), arena.as_bump());
                for &constant in values {
                    let Constant::Data(item) = constant else {
                        debug_assert!(false, "ProtoList::from_constants(Type::Data, ..) received non-Data element");
                        return Self::from_generic(arena, inner, List::from_slice(values));
                    };
                    data.push(*item);
                }
                Self::from_data_list(arena.alloc(List::from_slice(data.into_bump_slice())))
            }
            Type::Pair(Type::Data, Type::Data) => {
                if values.is_empty() {
                    return Self::empty_data_pairs();
                }
                let mut pairs = bumpalo::collections::Vec::with_capacity_in(values.len(), arena.as_bump());
                for &constant in values {
                    let Constant::ProtoPair(Constant::Data(key), Constant::Data(value)) = constant else {
                        debug_assert!(
                            false,
                            "ProtoList::from_constants(Type::Pair(Data, Data), ..) received non-Data pair element"
                        );
                        return Self::from_generic(arena, inner, List::from_slice(values));
                    };
                    pairs.push((*key, *value));
                }
                Self::from_data_map(arena.alloc(List::from_slice(pairs.into_bump_slice())))
            }
            Type::Bool
            | Type::Integer
            | Type::String
            | Type::ByteString
            | Type::Unit
            | Type::List(_)
            | Type::Array(_)
            | Type::Pair(..)
            | Type::Bls12_381G1Element
            | Type::Bls12_381G2Element
            | Type::Bls12_381MlResult
            | Type::Value => Self::from_generic(arena, inner, List::from_slice(values)),
        }
    }

    pub(crate) fn cons(arena: &'a Arena, head: &'a Constant<'a>, tail: Self) -> Self {
        match (tail.repr, head) {
            (ProtoListRepr::Data(list), Constant::Data(item)) => {
                Self::from_data_list(arena.alloc(List::cons(arena, *item, list)))
            }
            (ProtoListRepr::DataPairs(list), Constant::ProtoPair(Constant::Data(key), Constant::Data(value))) => {
                Self::from_data_map(arena.alloc(List::cons(arena, (*key, *value), list)))
            }
            (ProtoListRepr::Generic(list), _) => {
                Self::from_generic(arena, list.element_type, List::cons(arena, head, &list.items))
            }
            // Unreachable for well-typed callers (`MkCons` validates `item.type_of == typ`),
            // handled gracefully by materializing the tail into a generic list.
            (_, _) => {
                debug_assert!(false, "ProtoList::cons called with mismatched head and tail representation");
                let mut items = bumpalo::collections::Vec::with_capacity_in(tail.len(), arena.as_bump());
                items.extend(tail.iter(arena));
                let generic_tail = arena.alloc(List::from_slice(items.into_bump_slice()));
                Self::from_generic(arena, tail.element_type(), List::cons(arena, head, generic_tail))
            }
        }
    }

    /// Extracts a [`DataList`] in O(1) when already unboxed, or validates and unboxes a generic
    /// spine whose elements are all [`Constant::Data`].
    pub(crate) fn try_into_data_list(&self, arena: &'a Arena) -> Option<DataList<'a>> {
        match self.repr {
            ProtoListRepr::Data(list) => Some(*list),
            ProtoListRepr::Generic(list) => {
                if list.items.is_empty() {
                    return Some(List::EMPTY);
                }
                let mut data = bumpalo::collections::Vec::with_capacity_in(list.items.len(), arena.as_bump());
                for constant in list.items.iter() {
                    let Constant::Data(item) = constant else {
                        return None;
                    };
                    data.push(*item);
                }
                Some(List::from_slice(data.into_bump_slice()))
            }
            ProtoListRepr::DataPairs(_) => None,
        }
    }

    /// Extracts a [`DataMap`] in O(1) when already unboxed, or validates and unboxes a generic
    /// spine whose elements are all `(Data, Data)` pairs.
    pub(crate) fn try_into_data_map(&self, arena: &'a Arena) -> Option<DataMap<'a>> {
        match self.repr {
            ProtoListRepr::DataPairs(pairs) => Some(*pairs),
            ProtoListRepr::Generic(list) => {
                if list.items.is_empty() {
                    return Some(List::EMPTY);
                }
                let mut pairs = bumpalo::collections::Vec::with_capacity_in(list.items.len(), arena.as_bump());
                for constant in list.items.iter() {
                    let Constant::ProtoPair(Constant::Data(key), Constant::Data(value)) = constant else {
                        return None;
                    };
                    pairs.push((*key, *value));
                }
                Some(List::from_slice(pairs.into_bump_slice()))
            }
            ProtoListRepr::Data(_) => None,
        }
    }

    pub fn len(&self) -> usize {
        match self.repr {
            ProtoListRepr::Generic(list) => list.items.len(),
            ProtoListRepr::Data(list) => list.len(),
            ProtoListRepr::DataPairs(list) => list.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn first(&self, arena: &'a Arena) -> Option<&'a Constant<'a>> {
        match self.repr {
            ProtoListRepr::Generic(list) => list.items.first(),
            ProtoListRepr::Data(list) => list.first().map(|data| Constant::data(arena, data)),
            ProtoListRepr::DataPairs(list) => list.first().map(|(k, v)| data_pair_constant(arena, k, v)),
        }
    }

    pub fn get(&self, arena: &'a Arena, index: usize) -> Option<&'a Constant<'a>> {
        match self.repr {
            ProtoListRepr::Generic(list) => list.items.get(index),
            ProtoListRepr::Data(list) => list.get(index).map(|data| Constant::data(arena, data)),
            ProtoListRepr::DataPairs(list) => list.get(index).map(|(k, v)| data_pair_constant(arena, k, v)),
        }
    }

    pub fn tail(&self, arena: &'a Arena) -> Option<Self> {
        match self.repr {
            ProtoListRepr::Generic(list) => {
                list.items.tail_owned().map(|items| Self::from_generic(arena, list.element_type, items))
            }
            ProtoListRepr::Data(list) => list.tail(arena).map(Self::from_data_list),
            ProtoListRepr::DataPairs(list) => list.tail(arena).map(Self::from_data_map),
        }
    }

    pub fn drop(&self, arena: &'a Arena, count: usize) -> Self {
        if count == 0 {
            return *self;
        }
        match self.repr {
            ProtoListRepr::Generic(list) => Self::from_generic(arena, list.element_type, list.items.drop_owned(count)),
            ProtoListRepr::Data(list) => Self::from_data_list(list.drop(arena, count)),
            ProtoListRepr::DataPairs(list) => Self::from_data_map(list.drop(arena, count)),
        }
    }

    pub fn iter(&self, arena: &'a Arena) -> ProtoListIter<'a> {
        let repr = match self.repr {
            ProtoListRepr::Generic(list) => ProtoListIterRepr::Generic(list.items.iter()),
            ProtoListRepr::Data(list) => ProtoListIterRepr::Data(list.iter(), arena),
            ProtoListRepr::DataPairs(list) => ProtoListIterRepr::DataPairs(list.iter(), arena),
        };
        ProtoListIter { repr }
    }
}

fn data_pair_constant<'a>(arena: &'a Arena, key: &'a PlutusData<'a>, value: &'a PlutusData<'a>) -> &'a Constant<'a> {
    Constant::proto_pair(arena, Constant::data(arena, key), Constant::data(arena, value))
}

impl fmt::Debug for ProtoList<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.repr {
            ProtoListRepr::Generic(list) => fmt::Debug::fmt(&list.items, formatter),
            ProtoListRepr::Data(list) => formatter.debug_list().entries(list.iter().map(Constant::Data)).finish(),
            ProtoListRepr::DataPairs(list) => {
                let mut debug_list = formatter.debug_list();
                for (key, value) in list.iter() {
                    let first = Constant::Data(key);
                    let second = Constant::Data(value);
                    debug_list.entry(&Constant::ProtoPair(&first, &second));
                }
                debug_list.finish()
            }
        }
    }
}

impl PartialEq for ProtoList<'_> {
    fn eq(&self, other: &Self) -> bool {
        match (self.repr, other.repr) {
            (ProtoListRepr::Generic(left), ProtoListRepr::Generic(right)) => {
                left.element_type == right.element_type && left.items == right.items
            }
            (ProtoListRepr::Data(left), ProtoListRepr::Data(right)) => left == right,
            (ProtoListRepr::DataPairs(left), ProtoListRepr::DataPairs(right)) => left == right,
            (ProtoListRepr::Generic(generic), ProtoListRepr::Data(data))
            | (ProtoListRepr::Data(data), ProtoListRepr::Generic(generic)) => {
                *generic.element_type == Type::Data
                    && generic.items.len() == data.len()
                    && generic
                        .items
                        .iter()
                        .zip(data.iter())
                        .all(|(c, d)| matches!(c, Constant::Data(item) if *item == d))
            }
            (ProtoListRepr::Generic(generic), ProtoListRepr::DataPairs(pairs))
            | (ProtoListRepr::DataPairs(pairs), ProtoListRepr::Generic(generic)) => {
                matches!(generic.element_type, Type::Pair(Type::Data, Type::Data))
                    && generic.items.len() == pairs.len()
                    && generic.items.iter().zip(pairs.iter()).all(|(c, (k, v))| {
                        matches!(c, Constant::ProtoPair(Constant::Data(ck), Constant::Data(cv)) if *ck == k && *cv == v)
                    })
            }
            (ProtoListRepr::Data(_), ProtoListRepr::DataPairs(_))
            | (ProtoListRepr::DataPairs(_), ProtoListRepr::Data(_)) => false,
        }
    }
}

/// Iterator over elements of a [`ProtoList`], materializing [`Constant`] wrappers on demand.
pub struct ProtoListIter<'a> {
    repr: ProtoListIterRepr<'a>,
}

enum ProtoListIterRepr<'a> {
    Generic(ListIter<'a, &'a Constant<'a>>),
    Data(ListIter<'a, &'a PlutusData<'a>>, &'a Arena),
    DataPairs(ListIter<'a, (&'a PlutusData<'a>, &'a PlutusData<'a>)>, &'a Arena),
}

impl<'a> Iterator for ProtoListIter<'a> {
    type Item = &'a Constant<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        match &mut self.repr {
            ProtoListIterRepr::Generic(iter) => iter.next(),
            ProtoListIterRepr::Data(iter, arena) => iter.next().map(|data| Constant::data(arena, data)),
            ProtoListIterRepr::DataPairs(iter, arena) => iter.next().map(|(k, v)| data_pair_constant(arena, k, v)),
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        match &self.repr {
            ProtoListIterRepr::Generic(iter) => iter.size_hint(),
            ProtoListIterRepr::Data(iter, _) => iter.size_hint(),
            ProtoListIterRepr::DataPairs(iter, _) => iter.size_hint(),
        }
    }
}

impl ExactSizeIterator for ProtoListIter<'_> {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::PlutusData;

    #[test]
    fn compact_proto_list_and_constant_layout() {
        assert!(size_of::<ProtoList<'_>>() <= 16);
        assert!(size_of::<Constant<'_>>() <= 24);
    }

    #[test]
    fn data_list_cons_and_slice_preserve_ordering_len_get_tail_drop_and_eq() {
        let arena = Arena::new();
        let d0 = PlutusData::integer_from(&arena, 10);
        let d1 = PlutusData::integer_from(&arena, 20);
        let d2 = PlutusData::integer_from(&arena, 30);
        let d3 = PlutusData::integer_from(&arena, 40);

        let tail = arena.alloc(List::from_slice(arena.alloc([d1, d2, d3]).as_slice()));
        let consed = ProtoList::cons(&arena, Constant::data(&arena, d0), ProtoList::from_data_list(tail));

        let flat_items = arena.alloc([
            Constant::data(&arena, d0),
            Constant::data(&arena, d1),
            Constant::data(&arena, d2),
            Constant::data(&arena, d3),
        ]);
        let flat = ProtoList::from_constants(&arena, &Type::Data, flat_items.as_slice());

        assert_eq!(consed.len(), 4);
        assert!(!consed.is_empty());
        assert_eq!(consed, flat);
        assert_eq!(format!("{consed:?}"), format!("{flat:?}"));

        for i in 0..4 {
            assert_eq!(consed.get(&arena, i), flat.get(&arena, i));
        }
        assert_eq!(consed.get(&arena, 4), None);

        let after_tail = consed.tail(&arena).unwrap();
        assert_eq!(after_tail.len(), 3);
        assert_eq!(after_tail.first(&arena), Some(Constant::data(&arena, d1)));

        let after_drop = consed.drop(&arena, 2);
        assert_eq!(after_drop.len(), 2);
        assert_eq!(after_drop.first(&arena), Some(Constant::data(&arena, d2)));
        assert_eq!(
            after_drop.iter(&arena).collect::<Vec<_>>(),
            vec![Constant::data(&arena, d2), Constant::data(&arena, d3)]
        );
        assert!(consed.drop(&arena, 99).is_empty());
    }

    #[test]
    fn data_pairs_list_preserves_ordering_and_eq() {
        let arena = Arena::new();
        let k0 = PlutusData::integer_from(&arena, 1);
        let v0 = PlutusData::integer_from(&arena, 100);
        let k1 = PlutusData::integer_from(&arena, 2);
        let v1 = PlutusData::integer_from(&arena, 200);

        let pairs = arena.alloc([(k0, v0), (k1, v1)]);
        let lazy = ProtoList::from_data_map(arena.alloc(List::from_slice(pairs.as_slice())));

        let flat_pairs = arena.alloc([data_pair_constant(&arena, k0, v0), data_pair_constant(&arena, k1, v1)]);
        let flat = ProtoList::from_constants(&arena, &DATA_PAIR_TYPE, flat_pairs.as_slice());

        assert_eq!(lazy.len(), 2);
        assert_eq!(lazy, flat);
        assert_eq!(format!("{lazy:?}"), format!("{flat:?}"));
        assert_eq!(lazy.get(&arena, 1), flat.get(&arena, 1));

        let dropped = lazy.drop(&arena, 1);
        assert_eq!(dropped.len(), 1);
        assert_eq!(dropped.first(&arena), flat.get(&arena, 1));
    }

    #[test]
    fn empty_lists_with_different_element_types_are_not_equal() {
        let arena = Arena::new();
        let empty_int = ProtoList::from_constants(&arena, &Type::Integer, &[]);
        let empty_bool = ProtoList::from_constants(&arena, &Type::Bool, &[]);
        let empty_data = ProtoList::from_constants(&arena, &Type::Data, &[]);
        let empty_pairs = ProtoList::from_constants(&arena, &DATA_PAIR_TYPE, &[]);

        assert_ne!(empty_int, empty_bool);
        assert_ne!(empty_int, empty_data);
        assert_ne!(empty_data, empty_pairs);
        assert_eq!(empty_int, ProtoList::from_constants(&arena, &Type::Integer, &[]));
    }

    #[test]
    fn generic_list_holding_valid_data_converts_and_compares_equal() {
        let arena = Arena::new();
        let d0 = PlutusData::integer_from(&arena, 1);
        let d1 = PlutusData::integer_from(&arena, 2);

        let data_items = arena.alloc([Constant::data(&arena, d0), Constant::data(&arena, d1)]);
        let generic_data = ProtoList::from_generic(&arena, &Type::Data, List::from_slice(data_items));
        let unboxed_data = ProtoList::from_constants(&arena, &Type::Data, data_items);

        assert_eq!(generic_data, unboxed_data);
        assert_eq!(generic_data.try_into_data_list(&arena).unwrap(), unboxed_data.try_into_data_list(&arena).unwrap());

        let pair_items = arena.alloc([data_pair_constant(&arena, d0, d1)]);
        let generic_pairs = ProtoList::from_generic(&arena, &DATA_PAIR_TYPE, List::from_slice(pair_items));
        let unboxed_pairs = ProtoList::from_constants(&arena, &DATA_PAIR_TYPE, pair_items);

        assert_eq!(generic_pairs, unboxed_pairs);
        assert_eq!(generic_pairs.try_into_data_map(&arena).unwrap(), unboxed_pairs.try_into_data_map(&arena).unwrap());

        let ill_typed = arena.alloc([Constant::integer_from(&arena, 42)]);
        let generic_bad = ProtoList::from_generic(&arena, &Type::Data, List::from_slice(ill_typed));
        assert!(generic_bad.try_into_data_list(&arena).is_none());
        assert!(generic_bad.try_into_data_map(&arena).is_none());
    }
}
