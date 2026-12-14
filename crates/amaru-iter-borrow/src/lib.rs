// Copyright 2024 PRAGMA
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

#[cfg(all(not(target_family = "wasm"), not(target_arch = "riscv32")))]
const _: () = amaru_deps::AMARU_DEPS_USED;

use std::{borrow::BorrowMut, cell::RefCell, marker::PhantomData, rc::Rc};

use amaru_minicbor_extra::from_cbor_no_leftovers_with;
use borrowable_proxy::BorrowableProxy;
use minicbor as cbor;

/// An iterator over borrowable items. This allows to define a Rust-idiomatic API for accessing
/// items in read-only or read-write mode. When provided in a callback, it allows the callee to
/// then perform specific operations (e.g. database updates) on items that have been mutably
/// borrowed.
pub type IterBorrow<'a, 'b, K, V> = Box<dyn Iterator<Item = (K, Box<dyn BorrowMut<V> + 'a>)> + 'b>;

pub fn new<'a, const PREFIX: usize, K: Clone, V: Clone>(
    inner: impl Iterator<Item = (Box<[u8]>, Box<[u8]>)> + 'a,
) -> KeyValueIterator<'a, PREFIX, K, V> {
    new_with(inner, ())
}

/// Same as [`new`], decoding keys and values with the given context.
pub fn new_with<'a, const PREFIX: usize, K: Clone, V: Clone, C>(
    inner: impl Iterator<Item = (Box<[u8]>, Box<[u8]>)> + 'a,
    context: C,
) -> KeyValueIterator<'a, PREFIX, K, V, C> {
    KeyValueIterator {
        inner: Box::new(inner),
        updates: Rc::new(RefCell::new(Vec::new())),
        rows_seen: 0,
        phantom_k: PhantomData,
        context,
    }
}

/// A KeyValueIterator defines an abstraction on top of another iterator, that stores updates applied to
/// iterated elements. This allows, for example, to iterate over elements of a key/value store,
/// collect mutations to the underlying value, and persist those mutations without leaking the
/// underlying store implementation to the caller.
pub struct KeyValueIterator<'a, const PREFIX: usize, K, V: Clone, C = ()> {
    updates: SharedVec<Option<V>>,
    inner: RawIterator<'a>,
    rows_seen: u64,
    phantom_k: PhantomData<&'a K>,
    /// The context to decode keys and values with.
    context: C,
}

pub type RawIterator<'a> = Box<dyn Iterator<Item = (Box<[u8]>, Box<[u8]>)> + 'a>;

pub type SharedVec<T> = Rc<RefCell<Vec<(Vec<u8>, T)>>>;

impl<const PREFIX: usize, K: Clone, V: Clone, C> KeyValueIterator<'_, PREFIX, K, V, C> {
    /// Number of rows yielded by this iterator so far.
    pub fn rows_seen(&self) -> u64 {
        self.rows_seen
    }

    /// Obtain an iterator on the updates to be done. This takes ownership of the original
    /// iterator to ensure that it is correctly de-allocated as we now process updates.
    pub fn into_iter_updates(self) -> impl Iterator<Item = (Vec<u8>, Option<V>)> {
        // NOTE: In principle, 'into_iter_updates' is only called once all callbacks on the inner
        // iterator have resolved; so the absolute count of strong references should be 1 and no
        // cloning should occur here. We can prove that with the next assertion.
        assert_eq!(Rc::strong_count(&self.updates), 1);
        Rc::unwrap_or_clone(self.updates).into_inner().into_iter()
    }
}

impl<'a, const PREFIX: usize, K: Clone + for<'d> cbor::Decode<'d, C>, V: Clone + for<'d> cbor::Decode<'d, C>, C: Clone>
    KeyValueIterator<'a, PREFIX, K, V, C>
where
    Self: 'a,
{
    pub fn as_iter_borrow(&mut self) -> IterBorrow<'a, '_, K, Option<V>> {
        Box::new(self.filter_map(Result::ok))
    }
}

impl<'a, const PREFIX: usize, K: Clone + for<'d> cbor::Decode<'d, C>, V: Clone + for<'d> cbor::Decode<'d, C>, C: Clone>
    Iterator for KeyValueIterator<'a, PREFIX, K, V, C>
where
    Self: 'a,
{
    type Item = Result<(K, Box<dyn BorrowMut<Option<V>> + 'a>), cbor::decode::Error>;

    fn next(&mut self) -> Option<Self::Item> {
        self.inner.next().map(|(k, v)| {
            self.rows_seen += 1;
            let bytes = k.get(PREFIX..).ok_or_else(|| cbor::decode::Error::message("missing key prefix"))?;
            let key: K = from_cbor_no_leftovers_with(bytes, &mut self.context.clone())?;
            let original: V = from_cbor_no_leftovers_with(&v, &mut self.context.clone())?;

            // NOTE: .clone() is cheap, because `self.updates` is an Rc
            let updates = self.updates.clone();

            let on_update = move |new: Option<V>| updates.as_ref().borrow_mut().push((k.to_vec(), new));

            Ok((key, Box::new(BorrowableProxy::new(Some(original), on_update)) as Box<dyn BorrowMut<Option<V>> + 'a>))
        })
    }
}

pub mod borrowable_proxy {
    use std::borrow::{Borrow, BorrowMut};

    /// A wrapper around an item that allows to perform a specific action when mutated. This is handy
    /// to provide a clean abstraction to layers upstream (e.g. Iterators) while performing
    /// implementation-specific actions (such as updating a persistent storage) when items are mutated.
    ///
    /// More specifically, the provided hook is called whenever the item is mutably borrowed; from
    /// which it may or may not be mutated. But, why would one mutably borrow the item if not to mutate
    /// it?
    pub struct BorrowableProxy<T, F>
    where
        F: FnOnce(T),
    {
        item: Option<T>,
        hook: Option<F>,
        borrowed: bool,
    }

    impl<T, F> BorrowableProxy<T, F>
    where
        F: FnOnce(T),
    {
        pub fn new(item: T, hook: F) -> Self {
            Self { item: Some(item), hook: Some(hook), borrowed: false }
        }
    }

    // Provide a read-only access, through an immutable borrow.
    impl<T, F> Borrow<T> for BorrowableProxy<T, F>
    where
        F: FnOnce(T),
    {
        #[expect(clippy::unwrap_used)]
        fn borrow(&self) -> &T {
            self.item.as_ref().unwrap()
        }
    }

    // Provide a write access, through a mutable borrow.
    impl<T, F> BorrowMut<T> for BorrowableProxy<T, F>
    where
        F: FnOnce(T),
    {
        #[expect(clippy::unwrap_used)]
        fn borrow_mut(&mut self) -> &mut T {
            self.borrowed = true;
            self.item.as_mut().unwrap()
        }
    }

    // Install a handler for the hook when the object is dropped from memory.
    impl<T, F> Drop for BorrowableProxy<T, F>
    where
        F: FnOnce(T),
    {
        fn drop(&mut self) {
            if self.borrowed
                && let (Some(item), Some(hook)) = (self.item.take(), self.hook.take())
            {
                hook(item);
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn trigger_hook_on_mutation() {
            let mut xs = Vec::new();
            {
                let mut item = BorrowableProxy::new(42, |n| xs.push(n));
                let item_ref: &mut usize = item.borrow_mut();
                *item_ref -= 28;
            }
            assert_eq!(xs, vec![14], "{xs:?}")
        }

        #[test]
        fn ignore_hook_on_simple_borrow() {
            let mut xs: Vec<usize> = Vec::new();
            {
                let item = BorrowableProxy::new(42, |n| xs.push(n));
                let item_ref: &usize = item.borrow();
                assert_eq!(item_ref, &42);
            }
            assert!(xs.is_empty(), "{xs:?}")
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn rejects_trailing_bytes_in_keys_and_values() {
        for (key, value) in [(vec![42, 1, 0], vec![2]), (vec![42, 1], vec![2, 0])] {
            let row = (key.into_boxed_slice(), value.into_boxed_slice());
            let mut rows = super::new::<1, u8, u8>(std::iter::once(row));
            assert!(matches!(rows.next(), Some(Err(_))));
        }
    }
}
