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

use std::{fmt, iter::successors};

use super::value::Value;
use crate::{arena::Arena, binder::Eval};

/// The values bound by the lambdas enclosing a term, most recent first.
///
/// This is a skew-binary random-access list: a chain of perfect binary trees whose sizes are
/// strictly increasing, except that the first two may be equal. `push` allocates one node and
/// `lookup` visits a number of nodes logarithmic in the number of bindings.
pub struct Env<'a, V>(Option<&'a Node<'a, V>>)
where
    V: Eval<'a>;

/// The root of a perfect binary tree in preorder: `data` is the most recent binding, then come the
/// left subtree and the right one, both of the same size.
///
/// `previous` is the tree holding the bindings that come right after this tree's own, in order of age.
/// For a left subtree, that is its right sibling, so only the left one is stored.
///
/// With six bindings, numbered from the most recent, the environment is a chain of two trees:
///
/// ```text
///     1 --previous--> 4
///    / \             / \
///   2   3           5   6
/// ```
///
/// where `2.previous` is 3, `3.previous` is 4 and `5.previous` is 6.
struct Node<'a, V>
where
    V: Eval<'a>,
{
    size: usize,
    data: &'a Value<'a, V>,
    left: Option<&'a Node<'a, V>>,
    previous: Option<&'a Node<'a, V>>,
}

impl<'a, V> Clone for Env<'a, V>
where
    V: Eval<'a>,
{
    fn clone(&self) -> Self {
        *self
    }
}

impl<'a, V> Copy for Env<'a, V> where V: Eval<'a> {}

// NOTE: Only prints the number of bindings
//
// Subtrees and closures share their bindings,
// so printing the values themselves could take exponential time.
impl<'a, V> fmt::Debug for Env<'a, V>
where
    V: Eval<'a>,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let size: usize = successors(self.0, |tree| tree.previous).map(|tree| tree.size).sum();

        write!(f, "Env({size} bindings)")
    }
}

impl<'a, V> Env<'a, V>
where
    V: Eval<'a>,
{
    pub fn empty() -> Self {
        Self(None)
    }

    pub fn push(&self, arena: &'a Arena, arg: &'a Value<'a, V>) -> Self {
        if let Some(first) = self.0
            && let Some(second) = first.previous
            && first.size == second.size
        {
            return Self(Some(arena.alloc(Node {
                size: 2 * first.size + 1,
                data: arg,
                left: Some(first),
                previous: second.previous,
            })));
        }

        Self(Some(arena.alloc(Node { size: 1, data: arg, left: None, previous: self.0 })))
    }

    /// De Bruijn indices are 1-based: index 1 is the most recent binding.
    pub fn lookup(&self, index: usize) -> Option<&'a Value<'a, V>> {
        let mut offset = index.checked_sub(1)?;
        let mut tree = self.0?;

        while offset >= tree.size {
            offset -= tree.size;
            tree = tree.previous?;
        }

        Some(tree.lookup(offset))
    }
}

impl<'a, V> Node<'a, V>
where
    V: Eval<'a>,
{
    fn right(&self) -> Option<&'a Node<'a, V>> {
        self.left?.previous
    }

    /// `offset` must be below `self.size`.
    fn lookup(&self, offset: usize) -> &'a Value<'a, V> {
        let mut tree = self;
        let mut offset = offset;

        while offset > 0 {
            let Some(left) = tree.left else {
                unreachable!("offset {offset} outside a tree of {} bindings", tree.size);
            };

            offset -= 1;

            if offset < left.size {
                tree = left;
            } else {
                let Some(right) = tree.right() else {
                    unreachable!("a tree with a left subtree always has a right one");
                };

                offset -= left.size;
                tree = right;
            }
        }

        tree.data
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::binder::DeBruijn;

    proptest! {
        #[test]
        fn lookup_matches_array_lookup(tags in prop::collection::vec(any::<usize>(), 0..2000)) {
            let arena = Arena::new();

            let env = tags.iter().fold(Env::<DeBruijn>::empty(), |env, tag| {
                env.push(&arena, Value::constr_empty(&arena, *tag))
            });

            for index in 0..=tags.len() + 1 {
                let from_env = env.lookup(index).map(|value| {
                    let Value::Constr(tag, _) = value else { unreachable!("only constrs are pushed") };
                    tag
                });
                let from_array = tags.len().checked_sub(index).and_then(|position| tags.get(position));

                prop_assert_eq!(from_env, from_array);
            }
        }

        #[test]
        fn chain_of_trees_stays_short_as_bindings_grow(size in 0usize..100_000) {
            let arena = Arena::new();

            let env = (0..size).fold(Env::<DeBruijn>::empty(), |env, tag| {
                env.push(&arena, Value::constr_empty(&arena, tag))
            });

            let trees = successors(env.0, |tree| tree.previous).count();

            prop_assert!(trees <= (size + 1).ilog2() as usize + 1);
        }
    }
}
