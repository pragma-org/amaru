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

use std::{
    collections::VecDeque,
    mem::ManuallyDrop,
    sync::{Arc, Condvar, Mutex},
};

use crate::arena::Arena;

pub type BumpPool = Mutex<VecDeque<Arena>>;

/// A bounded pool of Bumpalo arenas
///
/// All arenas are pre-allocated at creation time.
/// When all arenas are in use, `acquire()` will block until one becomes available.
///
/// The pool can be cheaply cloned for use across threads
#[derive(Clone)]
pub struct ArenaPool {
    inner: Arc<Inner>,
}

struct Inner {
    arenas: BumpPool,
    condvar: Condvar,
}

impl Default for ArenaPool {
    fn default() -> Self {
        Self::new(1, 0)
    }
}

impl ArenaPool {
    /// Create a new arena pool with a fixed number of pre-allocated arenas.
    ///
    /// All `size` arenas are created immediately with `initial_capacity` bytes each.
    /// If all arenas are in use, `acquire()` will block.
    pub fn new(size: usize, initial_capacity: usize) -> Self {
        let mut arenas = VecDeque::with_capacity(size);
        for _ in 0..size {
            arenas.push_back(Arena::with_capacity(initial_capacity));
        }

        Self { inner: Arc::new(Inner { arenas: Mutex::new(arenas), condvar: Condvar::new() }) }
    }

    /// Acquire an arena from the pool
    ///
    /// Blocks if all arenas are in use, waiting for one to be returned.
    pub fn acquire(&self) -> PooledArena {
        let arena = loop {
            let mut guard = self.inner.arenas.lock().unwrap_or_else(|p| p.into_inner());

            if let Some(arena) = guard.pop_front() {
                break arena;
            }

            guard = self.inner.condvar.wait(guard).unwrap_or_else(|p| p.into_inner());
        };

        PooledArena { arena: ManuallyDrop::new(arena), pool: self.inner.clone() }
    }
}

/// RAII Guard for the PooledArena (<https://rust-unofficial.github.io/patterns/patterns/behavioural/RAII.html>)
///
/// Returns arenas to the pool when dropped
pub struct PooledArena {
    arena: ManuallyDrop<Arena>,
    pool: Arc<Inner>,
}

impl AsRef<Arena> for PooledArena {
    fn as_ref(&self) -> &Arena {
        &self.arena
    }
}

impl Drop for PooledArena {
    fn drop(&mut self) {
        // SAFETY NOTE: It's important we only take the arena once, here in the drop implementation
        let mut arena = unsafe { ManuallyDrop::take(&mut self.arena) };
        arena.reset();

        let mut pool = self.pool.arenas.lock().unwrap_or_else(|p| p.into_inner());
        pool.push_back(arena);
        self.pool.condvar.notify_one();
    }
}

impl std::ops::Deref for PooledArena {
    type Target = Arena;

    fn deref(&self) -> &Self::Target {
        self.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use test_case::test_case;

    use super::*;

    const KIB: usize = 1024;

    fn fill(arena: &Arena, bytes: usize) {
        for _ in 0..bytes.div_ceil(KIB) {
            arena.alloc([0u8; KIB]);
        }
    }

    fn current_chunk_end(arena: &Arena) -> Option<usize> {
        // SAFETY: only the chunk's address and length are read, its contents never are.
        unsafe { arena.as_bump().iter_allocated_chunks_raw().next().map(|(start, length)| start as usize + length) }
    }

    #[test]
    fn returning_an_arena_releases_capacity_grown_beyond_the_initial_one() {
        let pool = ArenaPool::new(1, 64 * KIB);
        let initial = pool.acquire().allocated_bytes();

        fill(&pool.acquire(), 256 * KIB);

        assert_eq!(pool.acquire().allocated_bytes(), initial);
    }

    #[test_case(64 * KIB, 32 * KIB; "within the initial capacity")]
    #[test_case(0, KIB; "without an initial capacity")]
    fn returning_an_arena_keeps_its_chunk(initial_capacity: usize, used: usize) {
        let pool = ArenaPool::new(1, initial_capacity);

        let arena = pool.acquire();
        fill(&arena, used);
        let chunk = current_chunk_end(&arena);
        drop(arena);

        assert!(chunk.is_some());
        assert_eq!(current_chunk_end(&pool.acquire()), chunk);
    }
}
