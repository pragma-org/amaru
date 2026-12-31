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

use std::{cmp::Reverse, collections::VecDeque, iter::successors, sync::Arc};

use amaru_kernel::{
    Block, BlockHeight, EraName, Header, HeaderContent, HeaderHash, IsHeader, NetworkPoint, NonEmptyVec, ORIGIN_HASH,
    Point, PoolId, RawBlock,
};

use crate::{
    BaseReadChainStore, ChildTipsMode, FindAncestorOnBestChainResult, FindCommonAncestorResult, MissingBlocks,
    MissingBlocksResult,
    MissingBlocksResult::{BoundaryNotFound, Found, StartHeaderNotFound},
    NextBestChainHeader, Nonces, SampleAncestorPointsResult, StoreError,
};

/// Read interface for the ChainStore. It uses a snapshot when iterating over data for consistency.
pub trait ReadChainStore: BaseReadChainStore {
    /// Return a consistent point-in-time view of the ChainStore which can be used to safely iterate
    /// over chain data.
    fn snapshot(&self) -> Box<dyn BaseReadChainStore + '_>;

    /// Decode a block for the ledger, checking both header and body hashes even for archive-only blocks.
    fn load_decoded_block(&self, hash: &HeaderHash) -> Result<Option<Block>, StoreError>;

    /// Return the next header in the imported history or best chain using a single snapshot.
    fn next_best_chain_header(&self, pointer: &Point) -> Result<NextBestChainHeader, StoreError> {
        let snapshot = self.snapshot();
        if *pointer == Point::Origin || !snapshot.is_on_best_chain(pointer.to_network_point()) {
            if let Some((point, header)) = snapshot.next_historical_header(*pointer)? {
                return Ok(NextBestChainHeader::RollForward { point, header });
            }
            if *pointer != Point::Origin {
                return Ok(NextBestChainHeader::NeedRollback);
            }
        }
        let Some(point) = snapshot.next_best_chain(pointer) else {
            return Ok(NextBestChainHeader::AtTip);
        };
        let Some(header) = snapshot.load_header(&point.hash()) else {
            return Ok(NextBestChainHeader::MissingHeader { point });
        };
        Ok(NextBestChainHeader::RollForward { point, header: HeaderContent::new(&header, EraName::Conway) })
    }

    /// Return the hashes of the ancestors of the header (inclusive of the start hash and in parent -> child order),
    /// until the first validated ancestor (exclusive) and return a bool denoting
    /// if that ancestor's block is valid or invalid.
    ///
    /// Example:
    ///
    ///   O--A--B--C
    ///            ^
    ///          start
    ///
    /// Returns `([A, B, C], true)`.
    ///
    /// If the first validated ancestor is invalid instead:
    ///   O--A--B--C
    ///            ^
    ///          start
    ///
    /// Returns `([A, B, C], false)`.
    ///
    /// Note that the anchor hash will not be returned since it is always valid.
    fn unvalidated_ancestor_hashes(&self, start: HeaderHash) -> (Vec<HeaderHash>, bool) {
        let snapshot = self.snapshot();
        let mut hashes = Vec::new();
        let mut valid = true;
        for (header, v) in ancestors_with_validity_on_snapshot(start, &*snapshot) {
            match v {
                Some(is_valid) => {
                    valid = is_valid;
                    break;
                }
                None => {
                    hashes.push(header.hash());
                }
            }
        }
        hashes.reverse();
        (hashes, valid)
    }

    /// Return the tips of the headers leading from `from` (exclusive) to `to` (inclusive), in
    /// parent -> child order, walking a single snapshot.
    ///
    /// Example:
    ///
    ///   O--A--B--C--D
    ///         ^     ^
    ///        from   to
    ///
    /// Returns `Some([C, D])`, and `Some([])` when `to` is `from` itself.
    ///
    /// Unlike [`Self::unvalidated_ancestor_hashes`] the walk is bounded by `from` rather than by the
    /// recorded validity of the blocks, so the caller gets a path anchored exactly where it asked.
    ///
    /// Returns `None` when a header along the way is missing from the store, or when `to` is not a
    /// descendant of `from`.
    fn ancestors_between(&self, from: &Point, to: HeaderHash) -> Option<Vec<Point>> {
        let snapshot = self.snapshot();
        let from_slot = from.slot_or_default();
        let from_hash = from.hash();
        let mut tips = Vec::new();
        let mut current = to;

        while current != from_hash {
            let header = snapshot.load_header(&current)?;

            // Slots strictly increase along a chain, so a header at or below `from`'s slot that is
            // not `from` itself proves `to` hangs off a branch that never passes through it. Giving
            // up here keeps a mismatched pair from reading every header down to the genesis block.
            if header.slot() <= from_slot {
                return None;
            }

            tips.push(header.point());
            current = header.parent()?;
        }

        tips.reverse();
        Some(tips)
    }

    /// The points of the blocks from `from` to `to`, both inclusive, in parent -> child order, together with the
    /// anchor that was used to read them.
    ///
    /// The anchor is taken from the same snapshot as the points. Give it to
    /// [`Self::get_block_points_in_range_with_anchor`] to read the rest of the range later on, see that method
    /// for how the range is read.
    fn get_block_points_in_range_and_anchor<'a>(
        &'a self,
        from: NetworkPoint,
        to: NetworkPoint,
    ) -> (Point, Box<dyn Iterator<Item = Result<Point, StoreError>> + 'a>) {
        let snapshot = self.snapshot();
        let anchor = snapshot.get_anchor_point();
        (anchor, block_points_in_range_on(snapshot, from, to, &anchor))
    }

    /// The points of the blocks from `from` to `to`, both inclusive, in parent -> child order.
    ///
    /// The chain is read in two parts, split at the given `anchor` point:
    ///  - The points up to the anchor follow imported history and the best chain forward from `from`.
    ///  - The points after the anchor are found by walking back, by parent, from `to` to `from`.
    ///
    /// The points after the anchor are held in memory, so they are bounded by the size of the volatile chain.
    /// The points up to the anchor are read lazily, so a long range does not use more memory.
    ///
    /// The anchor is a parameter so that a range read page after page is always split at the same point,
    /// even if the anchor of the store moves in the meantime. Headers and blocks are never removed while the
    /// node runs, so a range that was valid for an anchor stays valid for that anchor.
    ///
    /// The anchor must come from a read of the store that happened before this call, never after it.
    /// The anchor only moves forward, so the snapshot taken here has at least the points up to that anchor.
    /// An anchor read after the snapshot could be ahead of the snapshot and truncate the points read along the best chain.
    ///
    /// The iterator is empty when:
    ///  - An endpoint is absent, or a header or block after the anchor is missing from the store.
    ///  - `from` is not an ancestor of `to`.
    ///  - The points after the anchor do not lead back to the anchor, because they follow a fork that bypasses it.
    ///
    /// A gap or read error during the forward walk is returned by the iterator.
    fn get_block_points_in_range_with_anchor<'a>(
        &'a self,
        from: NetworkPoint,
        to: NetworkPoint,
        anchor: &Point,
    ) -> Box<dyn Iterator<Item = Result<Point, StoreError>> + 'a> {
        block_points_in_range_on(self.snapshot(), from, to, anchor)
    }

    /// Return the fork point with the best chain (if it exists) and the list of points from
    /// that point to the new best tip (in that order, ending with `start`)
    ///
    /// Example:
    ///            D--E  current best chain
    ///           /
    /// O--A--B--C
    ///          \
    ///           F--G
    ///              ^
    ///            start = new best tip
    ///
    /// Returns `(C, [F, G])`.
    ///
    /// Returns None if the start point is already on the best chain.
    fn find_ancestor_on_best_chain(&self, start: HeaderHash) -> Result<FindAncestorOnBestChainResult, StoreError> {
        let snapshot = self.snapshot();
        let Some(header) = snapshot.load_header(&start) else {
            return Ok(FindAncestorOnBestChainResult::StartHeaderNotFound);
        };
        let mut forward_points = Vec::new();
        for ancestor in ancestors_on_snapshot(header, &*snapshot) {
            let point = ancestor.point();
            if snapshot.is_on_best_chain(point.into()) {
                forward_points.reverse();
                if let Ok(forward_points) = NonEmptyVec::try_from(forward_points) {
                    return Ok(FindAncestorOnBestChainResult::Found { fork_point: point, forward_points });
                } else {
                    break;
                }
            }
            forward_points.push(point);
        }
        Ok(FindAncestorOnBestChainResult::NotFound)
    }

    /// Return the most recent point shared by both chains if it exists.
    ///
    /// Example:
    /// O--A--B--C--D
    ///       \
    ///        E--F--G
    ///
    /// `find_common_ancestor(D, G)` returns `Some(B)`.
    fn find_common_ancestor(
        &self,
        hash1: HeaderHash,
        hash2: HeaderHash,
    ) -> Result<FindCommonAncestorResult, StoreError> {
        let snapshot = self.snapshot();
        let Some(header1) = snapshot.load_header(&hash1) else {
            return Ok(FindCommonAncestorResult::HeaderNotFound(hash1));
        };
        let Some(header2) = snapshot.load_header(&hash2) else {
            return Ok(FindCommonAncestorResult::HeaderNotFound(hash2));
        };
        let mut chain1 = ancestors_on_snapshot(header1, &*snapshot).map(|h| h.point()).peekable();
        'outer: for point in ancestors_on_snapshot(header2, &*snapshot).map(|h| h.point()) {
            while let Some(a_point) = chain1.peek() {
                if *a_point > point {
                    chain1.next();
                } else if *a_point == point {
                    return Ok(FindCommonAncestorResult::Found(point));
                } else {
                    continue 'outer;
                }
            }
            break;
        }
        Ok(FindCommonAncestorResult::NotFound)
    }

    /// Find the latest intersection with the best chain or imported history, including origin.
    /// A failed historical lookup stops the search and returns the store error.
    fn find_intersect_point(&self, mut points: Vec<NetworkPoint>) -> Result<Option<Point>, StoreError> {
        let snapshot = self.snapshot();
        points.sort_unstable_by_key(|p| Reverse(*p));
        points.dedup();
        points.iter().find_map(|&point| resolve_point(&*snapshot, point, &points, None).transpose()).transpose()
    }

    /// Return a sparse sample of points from the best chain, starting at the tip, with
    /// exponentially increasing spacing, always ending with the oldest reachable point.
    ///
    /// Example:
    /// O--A--B--C--D--E--F--G  tip
    ///
    /// Returns `[G, F, D, O]`.
    fn sample_ancestor_points(&self) -> Result<SampleAncestorPointsResult, StoreError> {
        let snapshot = self.snapshot();
        let best_point = snapshot.get_best_chain_tip();
        if best_point == Point::Origin {
            return Ok(SampleAncestorPointsResult::Found(vec![Point::Origin]));
        }
        let Some(best) = snapshot.load_header(&best_point.hash()) else {
            return Ok(SampleAncestorPointsResult::BestChainTipNotFound);
        };
        let mut points = vec![best_point];
        let mut spacing = 1;
        let mut last = best_point;
        for (index, header) in ancestors_on_snapshot(best, &*snapshot).skip(1).enumerate() {
            last = header.point();
            if index + 1 == spacing {
                points.push(last);
                spacing *= 2;
            }
        }
        if points.last() != Some(&last) {
            points.push(last);
        }
        Ok(SampleAncestorPointsResult::Found(points))
    }

    /// Walk forward on the best chain from the current anchor and return the hash of the first
    /// header whose block height is `>= target_height`. Returns `None` if the current anchor is
    /// already at or past that height, or if the best chain does not reach it.
    ///
    /// The entire walk runs against a single snapshot, so callers see a consistent view of the
    /// best chain even if other writers mutate it concurrently.
    fn find_anchor_at_height(&self, target_height: BlockHeight) -> Option<Point> {
        let snapshot = self.snapshot();
        let mut point = snapshot.get_anchor_point();
        if target_height <= point.block_height() {
            return None;
        }
        while let Some(next_point) = snapshot.next_best_chain(&point) {
            if next_point.block_height() >= target_height {
                return Some(next_point);
            }
            point = next_point;
        }
        None
    }

    /// Return the range of missing blocks on the path from the nearest available block (or anchor)
    /// up to `start_hash`, in ancestor -> descendant order, truncated to the `limit` oldest entries.
    ///
    /// Example:
    /// O---A---B---C---D---E
    ///         *           ^
    ///       block     start_hash
    ///       present
    ///
    /// If blocks for `C`, `D`, and `E` are missing, returns
    /// `Some(Found(MissingBlocks { boundary: B, missing: [C, D, E] }))`.
    ///
    /// Return `StartHeaderNotFound` if the start_hash header does not exist in the database.
    /// Return `BoundaryNotFound` if we could not find an ancestor with a valid block
    ///
    /// Note: the anchor point is not returned because that will confuse block validation.
    ///
    fn find_missing_blocks(&self, start_hash: HeaderHash, limit: usize) -> Result<MissingBlocksResult, StoreError> {
        let snapshot = self.snapshot();
        let Some(start) = snapshot.load_header(&start_hash) else {
            return Ok(StartHeaderNotFound);
        };
        let anchor = snapshot.get_anchor_hash();
        let mut missing = Vec::new();
        for header in ancestors_on_snapshot(start, &*snapshot) {
            if snapshot.has_block(&header.hash())? || header.hash() == anchor {
                missing.reverse();
                missing.truncate(limit);
                return Ok(Found(MissingBlocks::new(header.point(), missing)));
            } else {
                missing.push(header.point());
            }
        }
        Ok(BoundaryNotFound)
    }

    /// Return the tips of a tree of headers starting from a root hash.
    /// All the branches of the tree are explored if mode == ChildTipsMode::All,
    /// otherwise only branches having non-invalid blocks are explored if mode == ChildTipsMode::SkipInvalid
    ///
    /// For example:
    ///
    /// O--A(ok)--B(ok)--C(ok)--D
    ///       \
    ///        E(ok)--F(ko)--G
    ///
    /// child_tips(A, ChildTipsMode::All) returns D and G.
    /// child_tips(A, ChildTipsMode::SkipInvalid) returns D only.
    ///
    fn child_tips(&self, hash: &HeaderHash, mode: ChildTipsMode) -> Vec<Point> {
        let snapshot = self.snapshot();
        let mut result = vec![];
        let mut to_visit: VecDeque<HeaderHash> =
            if hash == &ORIGIN_HASH { snapshot.get_children(hash).into() } else { vec![*hash].into() };
        loop {
            if let Some(hash) = to_visit.pop_front() {
                #[expect(clippy::panic)]
                let Some((header, validity)) = snapshot.load_header_with_validity(&hash) else {
                    panic!("child header not found: {}", hash);
                };
                if mode == ChildTipsMode::SkipInvalid && validity == Some(false) {
                    continue;
                }
                let children = snapshot.get_children(&hash);
                if children.is_empty() {
                    result.push(header.point());
                } else {
                    to_visit.extend(children);
                }
            } else {
                return result;
            }
        }
    }
}

/// Walk ancestors of `start` on a snapshot view, stopping past the anchor.
/// Mirrors `ReadChainStore::ancestors` but takes the snapshot explicitly so it
/// can be reused inside default impls that already hold one.
fn ancestors_on_snapshot<'a>(
    start: Header,
    snapshot: &'a (dyn BaseReadChainStore + 'a),
) -> Box<dyn Iterator<Item = Header> + 'a> {
    let anchor_point = snapshot.get_anchor_point();

    Box::new(successors(Some(start), move |h| {
        if h.slot() <= anchor_point.slot_or_default() {
            None
        } else {
            h.parent().and_then(|p| snapshot.load_header(&p))
        }
    }))
}

fn ancestors_with_validity_on_snapshot<'a>(
    start: HeaderHash,
    snapshot: &'a (dyn BaseReadChainStore + 'a),
) -> Box<dyn Iterator<Item = (Header, Option<bool>)> + 'a> {
    let anchor_point = snapshot.get_anchor_point();

    let header_opt = snapshot.load_header_with_validity(&start);

    Box::new(successors(header_opt, move |(h, _valid)| {
        if h.slot() <= anchor_point.slot_or_default() {
            None
        } else {
            h.parent().and_then(|p| snapshot.load_header_with_validity(&p))
        }
    }))
}

/// Return the points between `from` and `to` (both inclusive) in a parent -> child order, split at `anchor`,
/// reading the chain from a single snapshot.
fn block_points_in_range_on<'a>(
    snapshot: Box<dyn BaseReadChainStore + 'a>,
    from: NetworkPoint,
    to: NetworkPoint,
    anchor: &Point,
) -> Box<dyn Iterator<Item = Result<Point, StoreError>> + 'a> {
    let (from, to) = match resolve_block_range(snapshot.as_ref(), from, to, anchor) {
        Ok(Some(bounds)) => bounds,
        Ok(None) => return Box::new(std::iter::empty()),
        Err(error) => return Box::new(std::iter::once(Err(error))),
    };
    let Some(parents) = parent_points_in_range(snapshot.as_ref(), &from, &to, anchor) else {
        return Box::new(std::iter::empty());
    };
    Box::new(best_chain_points_in_range(snapshot, &from, &to, *anchor).chain(parents.map(Ok)))
}

/// ChainSync intersects only the adopted chain and history. BlockFetch can also follow
/// a volatile fork after the anchor used for the first page.
fn resolve_point(
    snapshot: &dyn BaseReadChainStore,
    point: NetworkPoint,
    candidates: &[NetworkPoint],
    allow_forks_after: Option<&Point>,
) -> Result<Option<Point>, StoreError> {
    if allow_forks_after.is_some_and(|anchor| point > anchor.to_network_point()) || snapshot.is_on_best_chain(point) {
        Ok(snapshot.load_point(&point.hash()).filter(|stored| stored.to_network_point() == point))
    } else {
        snapshot.find_historical_intersect(point, candidates)
    }
}

fn resolve_block_range(
    snapshot: &dyn BaseReadChainStore,
    from: NetworkPoint,
    to: NetworkPoint,
    anchor: &Point,
) -> Result<Option<(Point, Point)>, StoreError> {
    if from == NetworkPoint::Origin || to == NetworkPoint::Origin || from.slot_or_default() > to.slot_or_default() {
        return Ok(None);
    }

    let Some(start) = resolve_point(snapshot, from, &[], Some(anchor))? else { return Ok(None) };
    let end = if from == to {
        Some(start)
    } else if start.slot() == to.slot_or_default() {
        // Only a Byron boundary block and its immediate successor can share a slot.
        snapshot.next_historical_header(start)?.map(|(point, _)| point).filter(|point| point.to_network_point() == to)
    } else {
        resolve_point(snapshot, to, &[], Some(anchor))?
    };
    Ok(end.map(|end| (start, end)))
}

/// Return the points between `from` and `to` (both inclusive) up to the anchor point, following imported history
/// and the best chain forward from `from`.
fn best_chain_points_in_range<'a>(
    snapshot: Box<dyn BaseReadChainStore + 'a>,
    from: &Point,
    to: &Point,
    anchor: Point,
) -> Box<dyn Iterator<Item = Result<Point, StoreError>> + 'a> {
    if from.gt(&anchor) {
        return Box::new(std::iter::empty());
    }
    let end = (*to).min(anchor);
    // points up to the anchor necessarily have a corresponding block, so
    // we don't need to check that here.
    let mut historical = true;
    Box::new(successors(Some(Ok(*from)), move |result| {
        let point = result.as_ref().ok()?;
        if *point == end {
            return None;
        }
        historical = historical && !snapshot.is_on_best_chain(point.into());
        let next = if historical {
            snapshot.next_historical_header(*point).map(|header| header.map(|(point, _)| point))
        } else {
            Ok(snapshot.next_best_chain(point))
        };
        Some(next.and_then(|next| {
            next.filter(|next| next.slot() <= end.slot()).ok_or_else(|| StoreError::ReadError {
                error: format!("missing block after {point} in range ending at {end}"),
            })
        }))
    }))
}

/// Return the points after the anchor between `from` and `to` inclusive in a parent -> child order, found by walking
/// back by parent from `to`.
/// If `from` is less than equal to the anchor return all the points strictly after the anchor up to `to`.
/// Otherwise return exactly the points between `from` and `to` (both inclusive).
///
/// Return None if the points follow a chain whose fork is strictly before the anchor point.
/// Since this walk accumulates points in memory, this makes sure that this amount is bounded.
fn parent_points_in_range(
    snapshot: &(dyn BaseReadChainStore + '_),
    from: &Point,
    to: &Point,
    anchor: &Point,
) -> Option<Box<dyn Iterator<Item = Point>>> {
    let mut result = vec![];
    let anchor = *anchor;

    // If the end point is not after the anchor there are no points to find by walking back.
    // We might still be able to collect points along the best chain
    if *to <= anchor {
        return Some(Box::new(std::iter::empty()));
    }
    let mut current = snapshot.load_header(&to.hash())?;

    while current.point() > anchor {
        if current.point() >= *from {
            // Make sure that the block exists for the current hash
            if !snapshot.has_block(&current.hash()).is_ok_and(|t| t) {
                return None;
            }
            result.push(current.point());
        } else if snapshot.is_on_best_chain(current.point().into()) {
            // if we are past the from point and the current point is on the best chain, we can
            // stop iterating because we know that the branch we are following eventually arrives
            // at the anchor, so it's either the best chain, or a valid fork.
            break;
        }

        let parent_hash = current.parent_hash()?;
        current = snapshot.load_header(&parent_hash)?;
    }

    // If the walk reached past the anchor but the current point is not the anchor, this
    // means that we were following an abandonned fork, so we fail the iterator.
    if current.point() <= anchor && current.hash() != anchor.hash() {
        return None;
    }

    // Return None if we were supposed to find the from point but we didn't find it before
    // reaching the anchor.
    result.reverse();
    if from > &anchor && result.first() != Some(from) {
        return None;
    }
    Some(Box::new(result.into_iter()))
}

impl<T: BaseReadChainStore + ?Sized> BaseReadChainStore for Arc<T> {
    fn load_header(&self, hash: &HeaderHash) -> Option<Header> {
        self.as_ref().load_header(hash)
    }

    fn find_historical_intersect(
        &self,
        point: NetworkPoint,
        candidates: &[NetworkPoint],
    ) -> Result<Option<Point>, StoreError> {
        self.as_ref().find_historical_intersect(point, candidates)
    }

    fn next_historical_header(&self, pointer: Point) -> Result<Option<(Point, HeaderContent)>, StoreError> {
        self.as_ref().next_historical_header(pointer)
    }

    fn load_header_with_validity(&self, hash: &HeaderHash) -> Option<(Header, Option<bool>)> {
        self.as_ref().load_header_with_validity(hash)
    }

    fn get_children(&self, hash: &HeaderHash) -> Vec<HeaderHash> {
        self.as_ref().get_children(hash)
    }

    fn get_anchor_point(&self) -> Point {
        self.as_ref().get_anchor_point()
    }

    fn get_best_chain_tip(&self) -> Point {
        self.as_ref().get_best_chain_tip()
    }

    fn is_on_best_chain(&self, point: NetworkPoint) -> bool {
        self.as_ref().is_on_best_chain(point)
    }

    fn next_best_chain(&self, point: &Point) -> Option<Point> {
        self.as_ref().next_best_chain(point)
    }

    fn load_block(&self, hash: &HeaderHash) -> Result<Option<RawBlock>, StoreError> {
        self.as_ref().load_block(hash)
    }

    fn has_block(&self, hash: &HeaderHash) -> Result<bool, StoreError> {
        self.as_ref().has_block(hash)
    }

    fn get_nonces(&self, header: &HeaderHash) -> Option<Nonces> {
        self.as_ref().get_nonces(header)
    }

    fn get_latest_opcert_sequence_number(&self, pool_id: &PoolId, header: &Header) -> Result<Option<u64>, StoreError> {
        self.as_ref().get_latest_opcert_sequence_number(pool_id, header)
    }

    fn has_header(&self, hash: &HeaderHash) -> bool {
        self.as_ref().has_header(hash)
    }
}

impl<T: ReadChainStore + ?Sized> ReadChainStore for Arc<T> {
    fn load_decoded_block(&self, hash: &HeaderHash) -> Result<Option<Block>, StoreError> {
        self.as_ref().load_decoded_block(hash)
    }

    fn snapshot(&self) -> Box<dyn BaseReadChainStore + '_> {
        self.as_ref().snapshot()
    }
}
