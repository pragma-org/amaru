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

use super::Constant;
use crate::{arena::Arena, data::PlutusData, typ::Type};

/// Persistent arena-backed list of uniform `Copy` elements.
///
/// Elements live in either a flat slice or a persistent `Cons` spine built by prepending nodes.
/// Because the element type `T` is fixed at the type level, heterogeneous element representations
/// cannot be mixed within the same list.
#[derive(Clone, Copy)]
pub struct List<'a, T> {
    representation: ListRepr<'a, T>,
}

#[derive(Clone, Copy)]
enum ListRepr<'a, T> {
    Flat(&'a [T]),
    Cons(&'a ConsNode<'a, T>),
}

#[derive(Clone, Copy)]
struct ConsNode<'a, T> {
    head: T,
    tail: &'a List<'a, T>,
    len: usize,
}

impl<'a, T: Copy> List<'a, T> {
    pub const EMPTY: Self = Self { representation: ListRepr::Flat(&[]) };

    pub const fn from_slice(values: &'a [T]) -> Self {
        Self { representation: ListRepr::Flat(values) }
    }

    pub fn cons(arena: &'a Arena, head: T, tail: &'a Self) -> Self {
        let node = arena.alloc(ConsNode { head, tail, len: tail.len() + 1 });
        Self { representation: ListRepr::Cons(node) }
    }

    pub fn as_slice(&self) -> Option<&'a [T]> {
        match self.representation {
            ListRepr::Flat(values) => Some(values),
            ListRepr::Cons(_) => None,
        }
    }

    pub fn len(&self) -> usize {
        match self.representation {
            ListRepr::Flat(values) => values.len(),
            ListRepr::Cons(node) => node.len,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn first(&self) -> Option<T> {
        match self.representation {
            ListRepr::Flat(values) => values.first().copied(),
            ListRepr::Cons(node) => Some(node.head),
        }
    }

    pub fn get(&self, index: usize) -> Option<T> {
        if index >= self.len() {
            return None;
        }

        let mut current = self;
        let mut index = index;

        loop {
            match current.representation {
                ListRepr::Flat(values) => return values.get(index).copied(),
                ListRepr::Cons(node) => {
                    if index == 0 {
                        return Some(node.head);
                    }
                    index -= 1;
                    current = node.tail;
                }
            }
        }
    }

    pub fn tail(&'a self, arena: &'a Arena) -> Option<&'a Self> {
        match self.representation {
            ListRepr::Flat(values) => values.get(1..).map(|tail| &*arena.alloc(Self::from_slice(tail))),
            ListRepr::Cons(node) => Some(node.tail),
        }
    }

    pub fn drop(&'a self, arena: &'a Arena, count: usize) -> &'a Self {
        let mut current = self;
        let mut count = count;

        while count > 0 {
            match current.representation {
                ListRepr::Flat(values) => {
                    let offset = count.min(values.len());
                    return arena.alloc(Self::from_slice(&values[offset..]));
                }
                ListRepr::Cons(node) => {
                    current = node.tail;
                    count -= 1;
                }
            }
        }

        current
    }

    pub fn iter(&'a self) -> ListIter<'a, T> {
        ListIter { current: Some(self), flat: None, remaining: self.len() }
    }
}

impl<T: Copy + fmt::Debug> fmt::Debug for List<'_, T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_list().entries(self.iter()).finish()
    }
}

impl<T: Copy + PartialEq> PartialEq for List<'_, T> {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len() && self.iter().eq(other.iter())
    }
}

impl<'a, T: Copy> IntoIterator for &'a List<'a, T> {
    type Item = T;
    type IntoIter = ListIter<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

pub struct ListIter<'a, T> {
    current: Option<&'a List<'a, T>>,
    flat: Option<std::slice::Iter<'a, T>>,
    remaining: usize,
}

impl<'a, T: Copy> Iterator for ListIter<'a, T> {
    type Item = T;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(flat) = self.flat.as_mut() {
                if let Some(&item) = flat.next() {
                    self.remaining -= 1;
                    return Some(item);
                }
                self.flat = None;
            }

            let current = self.current.take()?;
            match current.representation {
                ListRepr::Flat(values) => self.flat = Some(values.iter()),
                ListRepr::Cons(node) => {
                    self.current = Some(node.tail);
                    self.remaining -= 1;
                    return Some(node.head);
                }
            }
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.remaining, Some(self.remaining))
    }
}

impl<T: Copy> ExactSizeIterator for ListIter<'_, T> {}

static EMPTY_GENERIC_LIST: List<'static, &'static Constant<'static>> = List::EMPTY;
static EMPTY_DATA_LIST: List<'static, &'static PlutusData<'static>> = List::EMPTY;
static EMPTY_DATA_MAP: List<'static, (&'static PlutusData<'static>, &'static PlutusData<'static>)> = List::EMPTY;

/// Typed payload for `Constant::ProtoList`, keeping `list<data>` and `list<pair<data, data>>`
/// unboxed so `ConstrData`/`ListData`/`MapData` and `UnConstrData`/`UnListData`/`UnMapData` share
/// the exact same [`List`] spine in O(1) without mixing representations.
#[derive(Clone, Copy)]
pub enum ProtoList<'a> {
    Generic(&'a List<'a, &'a Constant<'a>>),
    Data(&'a List<'a, &'a PlutusData<'a>>),
    DataPairs(&'a List<'a, (&'a PlutusData<'a>, &'a PlutusData<'a>)>),
}

impl<'a> ProtoList<'a> {
    pub fn empty_generic() -> Self {
        Self::Generic(&EMPTY_GENERIC_LIST)
    }

    pub fn empty_data() -> Self {
        Self::Data(&EMPTY_DATA_LIST)
    }

    pub fn empty_data_pairs() -> Self {
        Self::DataPairs(&EMPTY_DATA_MAP)
    }

    pub fn from_constants(arena: &'a Arena, inner: &Type<'a>, values: &'a [&'a Constant<'a>]) -> Self {
        match inner {
            Type::Data => {
                if values.is_empty() {
                    return Self::empty_data();
                }
                let mut data = bumpalo::collections::Vec::with_capacity_in(values.len(), arena.as_bump());
                for &constant in values {
                    let Constant::Data(item) = constant else {
                        return Self::Generic(arena.alloc(List::from_slice(values)));
                    };
                    data.push(*item);
                }
                Self::Data(arena.alloc(List::from_slice(data.into_bump_slice())))
            }
            Type::Pair(Type::Data, Type::Data) => {
                if values.is_empty() {
                    return Self::empty_data_pairs();
                }
                let mut pairs = bumpalo::collections::Vec::with_capacity_in(values.len(), arena.as_bump());
                for &constant in values {
                    let Constant::ProtoPair(Type::Data, Type::Data, Constant::Data(key), Constant::Data(value)) =
                        constant
                    else {
                        return Self::Generic(arena.alloc(List::from_slice(values)));
                    };
                    pairs.push((*key, *value));
                }
                Self::DataPairs(arena.alloc(List::from_slice(pairs.into_bump_slice())))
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
            | Type::Value => {
                if values.is_empty() {
                    Self::empty_generic()
                } else {
                    Self::Generic(arena.alloc(List::from_slice(values)))
                }
            }
        }
    }

    pub fn cons(arena: &'a Arena, head: &'a Constant<'a>, tail: Self) -> Self {
        match (tail, head) {
            (Self::Data(list), Constant::Data(item)) => Self::Data(arena.alloc(List::cons(arena, *item, list))),
            (
                Self::DataPairs(list),
                Constant::ProtoPair(Type::Data, Type::Data, Constant::Data(key), Constant::Data(value)),
            ) => Self::DataPairs(arena.alloc(List::cons(arena, (*key, *value), list))),
            (Self::Generic(list), _) => Self::Generic(arena.alloc(List::cons(arena, head, list))),
            // Unreachable for well-typed callers (`MkCons` validates `item.type_of == typ`),
            // handled gracefully by materializing the tail into a generic list.
            (other, _) => {
                let mut items = bumpalo::collections::Vec::with_capacity_in(other.len(), arena.as_bump());
                items.extend(other.iter(arena));
                let generic_tail = arena.alloc(List::from_slice(items.into_bump_slice()));
                Self::Generic(arena.alloc(List::cons(arena, head, generic_tail)))
            }
        }
    }

    pub fn len(&self) -> usize {
        match *self {
            Self::Generic(list) => list.len(),
            Self::Data(list) => list.len(),
            Self::DataPairs(list) => list.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn first(&self, arena: &'a Arena) -> Option<&'a Constant<'a>> {
        match *self {
            Self::Generic(list) => list.first(),
            Self::Data(list) => list.first().map(|data| Constant::data(arena, data)),
            Self::DataPairs(list) => list.first().map(|(k, v)| data_pair_constant(arena, k, v)),
        }
    }

    pub fn get(&self, arena: &'a Arena, index: usize) -> Option<&'a Constant<'a>> {
        match *self {
            Self::Generic(list) => list.get(index),
            Self::Data(list) => list.get(index).map(|data| Constant::data(arena, data)),
            Self::DataPairs(list) => list.get(index).map(|(k, v)| data_pair_constant(arena, k, v)),
        }
    }

    pub fn tail(&self, arena: &'a Arena) -> Option<Self> {
        match *self {
            Self::Generic(list) => list.tail(arena).map(Self::Generic),
            Self::Data(list) => list.tail(arena).map(Self::Data),
            Self::DataPairs(list) => list.tail(arena).map(Self::DataPairs),
        }
    }

    pub fn drop(&self, arena: &'a Arena, count: usize) -> Self {
        match *self {
            Self::Generic(list) => Self::Generic(list.drop(arena, count)),
            Self::Data(list) => Self::Data(list.drop(arena, count)),
            Self::DataPairs(list) => Self::DataPairs(list.drop(arena, count)),
        }
    }

    pub fn iter(&self, arena: &'a Arena) -> ProtoListIter<'a> {
        match *self {
            Self::Generic(list) => ProtoListIter::Generic(list.iter()),
            Self::Data(list) => ProtoListIter::Data(list.iter(), arena),
            Self::DataPairs(list) => ProtoListIter::DataPairs(list.iter(), arena),
        }
    }
}

fn data_pair_constant<'a>(arena: &'a Arena, key: &'a PlutusData<'a>, value: &'a PlutusData<'a>) -> &'a Constant<'a> {
    Constant::proto_pair(arena, &Type::Data, &Type::Data, Constant::data(arena, key), Constant::data(arena, value))
}

impl fmt::Debug for ProtoList<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Generic(list) => fmt::Debug::fmt(list, formatter),
            Self::Data(list) => formatter.debug_list().entries(list.iter().map(Constant::Data)).finish(),
            Self::DataPairs(list) => {
                let mut debug_list = formatter.debug_list();
                for (key, value) in list.iter() {
                    let first = Constant::Data(key);
                    let second = Constant::Data(value);
                    debug_list.entry(&Constant::ProtoPair(&Type::Data, &Type::Data, &first, &second));
                }
                debug_list.finish()
            }
        }
    }
}

impl PartialEq for ProtoList<'_> {
    fn eq(&self, other: &Self) -> bool {
        match (*self, *other) {
            (Self::Generic(left), Self::Generic(right)) => left == right,
            (Self::Data(left), Self::Data(right)) => left == right,
            (Self::DataPairs(left), Self::DataPairs(right)) => left == right,
            (Self::Generic(_), _) | (Self::Data(_), _) | (Self::DataPairs(_), _) => false,
        }
    }
}

pub enum ProtoListIter<'a> {
    Generic(ListIter<'a, &'a Constant<'a>>),
    Data(ListIter<'a, &'a PlutusData<'a>>, &'a Arena),
    DataPairs(ListIter<'a, (&'a PlutusData<'a>, &'a PlutusData<'a>)>, &'a Arena),
}

impl<'a> Iterator for ProtoListIter<'a> {
    type Item = &'a Constant<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Generic(iter) => iter.next(),
            Self::Data(iter, arena) => iter.next().map(|data| Constant::data(arena, data)),
            Self::DataPairs(iter, arena) => iter.next().map(|(k, v)| data_pair_constant(arena, k, v)),
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        match self {
            Self::Generic(iter) => iter.size_hint(),
            Self::Data(iter, _) => iter.size_hint(),
            Self::DataPairs(iter, _) => iter.size_hint(),
        }
    }
}

impl ExactSizeIterator for ProtoListIter<'_> {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::PlutusData;

    #[test]
    fn compact_list_and_constant_layout() {
        assert!(size_of::<List<'_, &Constant<'_>>>() <= 24);
        assert!(size_of::<List<'_, &PlutusData<'_>>>() <= 24);
        assert!(size_of::<ProtoList<'_>>() <= 16);
        assert!(size_of::<Constant<'_>>() <= 40);
    }

    #[test]
    fn data_list_cons_and_slice_preserve_ordering_len_get_tail_drop_and_eq() {
        let arena = Arena::new();
        let d0 = PlutusData::integer_from(&arena, 10);
        let d1 = PlutusData::integer_from(&arena, 20);
        let d2 = PlutusData::integer_from(&arena, 30);
        let d3 = PlutusData::integer_from(&arena, 40);

        let tail = arena.alloc(List::from_slice(arena.alloc([d1, d2, d3]).as_slice()));
        let consed = ProtoList::cons(&arena, Constant::data(&arena, d0), ProtoList::Data(tail));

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
        let lazy = ProtoList::DataPairs(arena.alloc(List::from_slice(pairs.as_slice())));

        let flat_pairs = arena.alloc([data_pair_constant(&arena, k0, v0), data_pair_constant(&arena, k1, v1)]);
        let flat = ProtoList::from_constants(&arena, &Type::Pair(&Type::Data, &Type::Data), flat_pairs.as_slice());

        assert_eq!(lazy.len(), 2);
        assert_eq!(lazy, flat);
        assert_eq!(format!("{lazy:?}"), format!("{flat:?}"));
        assert_eq!(lazy.get(&arena, 1), flat.get(&arena, 1));

        let dropped = lazy.drop(&arena, 1);
        assert_eq!(dropped.len(), 1);
        assert_eq!(dropped.first(&arena), flat.get(&arena, 1));
    }
}
