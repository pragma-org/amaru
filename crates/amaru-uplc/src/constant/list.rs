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

/// Persistent arena-backed list backing `Constant::ProtoList` and `PlutusData` child sequences.
///
/// Elements may live in a flat slice of constants, a shared `Cons` spine built by `MkCons`,
/// or a lazy view over a flat `PlutusData` slice (for `UnConstrData`/`UnListData`/`UnMapData`).
#[derive(Clone, Copy)]
pub struct List<'a> {
    representation: ListRepresentation<'a>,
}

#[derive(Clone, Copy)]
enum ListRepresentation<'a> {
    Flat(&'a [&'a Constant<'a>]),
    Cons(&'a ConsNode<'a>),
    Data(&'a [&'a PlutusData<'a>]),
    DataPairs(&'a [(&'a PlutusData<'a>, &'a PlutusData<'a>)]),
}

#[derive(Clone, Copy)]
struct ConsNode<'a> {
    head: &'a Constant<'a>,
    tail: &'a List<'a>,
    len: usize,
}

/// Zero-allocation element view yielded when inspecting a [`List`] without materializing wrappers.
#[derive(Clone, Copy)]
pub(crate) enum ListItem<'a> {
    Constant(&'a Constant<'a>),
    Data(&'a PlutusData<'a>),
    DataPair(&'a PlutusData<'a>, &'a PlutusData<'a>),
}

impl<'a> ListItem<'a> {
    /// Materialize this element as an arena-allocated [`Constant`], reusing existing constants directly.
    pub(crate) fn into_constant(self, arena: &'a Arena) -> &'a Constant<'a> {
        match self {
            Self::Constant(constant) => constant,
            Self::Data(data) => Constant::data(arena, data),
            Self::DataPair(key, value) => Constant::proto_pair(
                arena,
                &Type::Data,
                &Type::Data,
                Constant::data(arena, key),
                Constant::data(arena, value),
            ),
        }
    }
}

impl fmt::Debug for ListItem<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Constant(constant) => fmt::Debug::fmt(constant, formatter),
            Self::Data(data) => fmt::Debug::fmt(&Constant::Data(data), formatter),
            Self::DataPair(key, value) => {
                let first = Constant::Data(key);
                let second = Constant::Data(value);
                fmt::Debug::fmt(&Constant::ProtoPair(&Type::Data, &Type::Data, &first, &second), formatter)
            }
        }
    }
}

impl PartialEq for ListItem<'_> {
    fn eq(&self, other: &Self) -> bool {
        match (*self, *other) {
            (Self::Constant(left), Self::Constant(right)) => left == right,
            (Self::Data(left), Self::Data(right)) => left == right,
            (Self::Constant(Constant::Data(left)), Self::Data(right)) => *left == right,
            (Self::Data(left), Self::Constant(Constant::Data(right))) => left == *right,
            (Self::DataPair(lk, lv), Self::DataPair(rk, rv)) => lk == rk && lv == rv,
            (
                Self::Constant(Constant::ProtoPair(Type::Data, Type::Data, Constant::Data(lk), Constant::Data(lv))),
                Self::DataPair(rk, rv),
            ) => *lk == rk && *lv == rv,
            (
                Self::DataPair(lk, lv),
                Self::Constant(Constant::ProtoPair(Type::Data, Type::Data, Constant::Data(rk), Constant::Data(rv))),
            ) => lk == *rk && lv == *rv,
            _ => false,
        }
    }
}

impl fmt::Debug for List<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_list().entries(self.items()).finish()
    }
}

impl PartialEq for List<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len() && self.items().eq(other.items())
    }
}

impl<'a> List<'a> {
    pub(super) fn flat(values: &'a [&'a Constant<'a>]) -> Self {
        Self { representation: ListRepresentation::Flat(values) }
    }

    pub(super) fn cons(arena: &'a Arena, head: &'a Constant<'a>, tail: &'a Self) -> Self {
        let node = arena.alloc(ConsNode { head, tail, len: tail.len() + 1 });
        Self { representation: ListRepresentation::Cons(node) }
    }

    pub(crate) fn from_data_slice(values: &'a [&'a PlutusData<'a>]) -> Self {
        Self { representation: ListRepresentation::Data(values) }
    }

    pub(crate) fn from_data_pairs(pairs: &'a [(&'a PlutusData<'a>, &'a PlutusData<'a>)]) -> Self {
        Self { representation: ListRepresentation::DataPairs(pairs) }
    }

    pub(crate) fn as_data_slice(&self) -> Option<&'a [&'a PlutusData<'a>]> {
        match self.representation {
            ListRepresentation::Data(values) => Some(values),
            ListRepresentation::Flat(_) | ListRepresentation::Cons(_) | ListRepresentation::DataPairs(_) => None,
        }
    }

    pub(crate) fn as_data_pairs_slice(&self) -> Option<&'a [(&'a PlutusData<'a>, &'a PlutusData<'a>)]> {
        match self.representation {
            ListRepresentation::DataPairs(pairs) => Some(pairs),
            ListRepresentation::Flat(_) | ListRepresentation::Cons(_) | ListRepresentation::Data(_) => None,
        }
    }

    pub fn len(&self) -> usize {
        match self.representation {
            ListRepresentation::Flat(values) => values.len(),
            ListRepresentation::Cons(node) => node.len,
            ListRepresentation::Data(values) => values.len(),
            ListRepresentation::DataPairs(pairs) => pairs.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub(crate) fn first_item(&self) -> Option<ListItem<'a>> {
        match self.representation {
            ListRepresentation::Flat(values) => values.first().copied().map(ListItem::Constant),
            ListRepresentation::Cons(node) => Some(ListItem::Constant(node.head)),
            ListRepresentation::Data(values) => values.first().copied().map(ListItem::Data),
            ListRepresentation::DataPairs(pairs) => pairs.first().copied().map(|(k, v)| ListItem::DataPair(k, v)),
        }
    }

    pub(crate) fn get_item(&self, index: usize) -> Option<ListItem<'a>> {
        if index >= self.len() {
            return None;
        }

        let mut current = self;
        let mut index = index;

        loop {
            match current.representation {
                ListRepresentation::Flat(values) => return values.get(index).copied().map(ListItem::Constant),
                ListRepresentation::Data(values) => return values.get(index).copied().map(ListItem::Data),
                ListRepresentation::DataPairs(pairs) => {
                    return pairs.get(index).copied().map(|(k, v)| ListItem::DataPair(k, v));
                }
                ListRepresentation::Cons(node) => {
                    if index == 0 {
                        return Some(ListItem::Constant(node.head));
                    }

                    index -= 1;
                    current = node.tail;
                }
            }
        }
    }

    pub fn first(&self, arena: &'a Arena) -> Option<&'a Constant<'a>> {
        self.first_item().map(|item| item.into_constant(arena))
    }

    pub fn get(&self, arena: &'a Arena, index: usize) -> Option<&'a Constant<'a>> {
        self.get_item(index).map(|item| item.into_constant(arena))
    }

    pub fn tail(&'a self, arena: &'a Arena) -> Option<&'a Self> {
        match self.representation {
            ListRepresentation::Flat(values) => values.get(1..).map(|tail| &*arena.alloc(Self::flat(tail))),
            ListRepresentation::Cons(node) => Some(node.tail),
            ListRepresentation::Data(values) => values.get(1..).map(|tail| &*arena.alloc(Self::from_data_slice(tail))),
            ListRepresentation::DataPairs(pairs) => {
                pairs.get(1..).map(|tail| &*arena.alloc(Self::from_data_pairs(tail)))
            }
        }
    }

    pub fn drop(&'a self, arena: &'a Arena, count: usize) -> &'a Self {
        let mut current = self;
        let mut count = count;

        while count > 0 {
            match current.representation {
                ListRepresentation::Flat(values) => {
                    let offset = count.min(values.len());
                    return arena.alloc(Self::flat(&values[offset..]));
                }
                ListRepresentation::Data(values) => {
                    let offset = count.min(values.len());
                    return arena.alloc(Self::from_data_slice(&values[offset..]));
                }
                ListRepresentation::DataPairs(pairs) => {
                    let offset = count.min(pairs.len());
                    return arena.alloc(Self::from_data_pairs(&pairs[offset..]));
                }
                ListRepresentation::Cons(node) => {
                    current = node.tail;
                    count -= 1;
                }
            }
        }

        current
    }

    pub(crate) fn items(&'a self) -> ListItems<'a> {
        ListItems { current: Some(self), flat: None, remaining: self.len() }
    }

    pub fn iter(&'a self, arena: &'a Arena) -> ListIter<'a> {
        ListIter { items: self.items(), arena }
    }
}

enum FlatItems<'a> {
    Constants(std::slice::Iter<'a, &'a Constant<'a>>),
    Data(std::slice::Iter<'a, &'a PlutusData<'a>>),
    DataPairs(std::slice::Iter<'a, (&'a PlutusData<'a>, &'a PlutusData<'a>)>),
}

pub(crate) struct ListItems<'a> {
    current: Option<&'a List<'a>>,
    flat: Option<FlatItems<'a>>,
    remaining: usize,
}

impl<'a> Iterator for ListItems<'a> {
    type Item = ListItem<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(flat) = self.flat.as_mut() {
                let next = match flat {
                    FlatItems::Constants(iter) => iter.next().copied().map(ListItem::Constant),
                    FlatItems::Data(iter) => iter.next().copied().map(ListItem::Data),
                    FlatItems::DataPairs(iter) => iter.next().copied().map(|(k, v)| ListItem::DataPair(k, v)),
                };

                if let Some(item) = next {
                    self.remaining -= 1;
                    return Some(item);
                }

                self.flat = None;
            }

            let current = self.current.take()?;
            match current.representation {
                ListRepresentation::Flat(values) => self.flat = Some(FlatItems::Constants(values.iter())),
                ListRepresentation::Data(values) => self.flat = Some(FlatItems::Data(values.iter())),
                ListRepresentation::DataPairs(pairs) => self.flat = Some(FlatItems::DataPairs(pairs.iter())),
                ListRepresentation::Cons(node) => {
                    self.current = Some(node.tail);
                    self.remaining -= 1;
                    return Some(ListItem::Constant(node.head));
                }
            }
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.remaining, Some(self.remaining))
    }
}

impl ExactSizeIterator for ListItems<'_> {}

pub struct ListIter<'a> {
    items: ListItems<'a>,
    arena: &'a Arena,
}

impl<'a> Iterator for ListIter<'a> {
    type Item = &'a Constant<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        self.items.next().map(|item| item.into_constant(self.arena))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.items.size_hint()
    }
}

impl ExactSizeIterator for ListIter<'_> {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::PlutusData;

    #[test]
    fn compact_list_and_constant_layout() {
        assert!(size_of::<List<'_>>() <= 24);
        assert!(size_of::<Constant<'_>>() <= 40);
    }

    #[test]
    fn lazy_data_view_preserves_ordering_len_get_tail_drop_and_eq() {
        let arena = Arena::new();
        let d0 = PlutusData::integer_from(&arena, 10);
        let d1 = PlutusData::integer_from(&arena, 20);
        let d2 = PlutusData::integer_from(&arena, 30);
        let d3 = PlutusData::integer_from(&arena, 40);

        let data_slice = arena.alloc([d1, d2, d3]);
        let lazy_tail = arena.alloc(List::from_data_slice(data_slice.as_slice()));
        let consed = List::cons(&arena, Constant::data(&arena, d0), lazy_tail);

        let flat_items = arena.alloc([
            Constant::data(&arena, d0),
            Constant::data(&arena, d1),
            Constant::data(&arena, d2),
            Constant::data(&arena, d3),
        ]);
        let flat = List::flat(flat_items.as_slice());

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
    fn lazy_data_pairs_view_preserves_ordering_and_eq() {
        let arena = Arena::new();
        let k0 = PlutusData::integer_from(&arena, 1);
        let v0 = PlutusData::integer_from(&arena, 100);
        let k1 = PlutusData::integer_from(&arena, 2);
        let v1 = PlutusData::integer_from(&arena, 200);

        let pairs = arena.alloc([(k0, v0), (k1, v1)]);
        let lazy = List::from_data_pairs(pairs.as_slice());

        let flat_pairs = arena.alloc([
            Constant::proto_pair(
                &arena,
                &Type::Data,
                &Type::Data,
                Constant::data(&arena, k0),
                Constant::data(&arena, v0),
            ),
            Constant::proto_pair(
                &arena,
                &Type::Data,
                &Type::Data,
                Constant::data(&arena, k1),
                Constant::data(&arena, v1),
            ),
        ]);
        let flat = List::flat(flat_pairs.as_slice());

        assert_eq!(lazy.len(), 2);
        assert_eq!(lazy, flat);
        assert_eq!(format!("{lazy:?}"), format!("{flat:?}"));
        assert_eq!(lazy.get(&arena, 1), flat.get(&arena, 1));

        let dropped = lazy.drop(&arena, 1);
        assert_eq!(dropped.len(), 1);
        assert_eq!(dropped.first(&arena), flat.get(&arena, 1));
    }
}
