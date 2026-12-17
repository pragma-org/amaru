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

use crate::arena::Arena;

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
        (!self.is_empty()).then(|| self.drop(arena, 1))
    }

    pub(crate) fn tail_owned(&self) -> Option<Self> {
        (!self.is_empty()).then(|| self.drop_owned(1))
    }

    pub fn drop(&'a self, arena: &'a Arena, count: usize) -> &'a Self {
        match self.drop_inner(count) {
            Ok(existing) => existing,
            Err(sliced) => arena.alloc(sliced),
        }
    }

    pub(crate) fn drop_owned(&self, count: usize) -> Self {
        match self.drop_inner(count) {
            Ok(existing) => *existing,
            Err(sliced) => sliced,
        }
    }

    fn drop_inner(&self, mut count: usize) -> Result<&Self, Self> {
        let mut current = self;

        while count > 0 {
            match current.representation {
                ListRepr::Flat(values) => {
                    let offset = count.min(values.len());
                    return Err(Self::from_slice(&values[offset..]));
                }
                ListRepr::Cons(node) => {
                    current = node.tail;
                    count -= 1;
                }
            }
        }

        Ok(current)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{constant::Constant, data::PlutusData};

    #[test]
    fn compact_list_layout() {
        assert!(size_of::<List<'_, &Constant<'_>>>() <= 24);
        assert!(size_of::<List<'_, &PlutusData<'_>>>() <= 24);
    }
}
