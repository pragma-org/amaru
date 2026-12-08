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

use std::{
    collections::BTreeMap,
    fmt::{Display, Formatter},
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
};

use amaru_kernel::{
    BlockHeight, EraHistory, EraName, Hash, Header, HeaderContent, HeaderHash, HeaderParams, IsHeader, NetworkPoint,
    NonEmptyVec, Nonce, ORIGIN_HASH, Point, PoolId, RawBlock, Slot, any_headers_chain,
    cardano::network_block::{EncodedTestBlock, make_encoded_chain},
    make_header, make_header_with_op_cert_seq,
    size::HEADER,
    to_cbor,
    utils::tests::{random_bytes, run_strategy},
};
use amaru_ouroboros_traits::{
    BaseReadChainStore, ChainStore, ChildTipsMode, DiagnosticChainStore, FindAncestorOnBestChainResult,
    FindCommonAncestorResult, FullChainStore, MissingBlocks, MissingBlocksResult, NextBestChainHeader, Nonces,
    OpcertSequenceNumbers, ReadChainStore, SampleAncestorPointsResult, StoreError, WriteChainStore,
    in_memory_chain_store::InMemoryChainStore,
};
use proptest::prelude::{any, any_with};
use rocksdb::{DB, Direction, IteratorMode, ReadOptions};

use super::*;
use crate::rocksdb::{
    RocksDbConfig,
    consensus::{base_read_chain_store::opcert_key, migration::migrate_db_path, util::CHAIN_DB_VERSION},
};

#[test]
fn both_rw_and_ro_can_be_open_on_same_dir() {
    let tempdir = tempfile::tempdir().unwrap();
    let path = tempdir.path();
    let _rw_store = initialise_test_rw_store(path);
    if let Err(e) = initialise_test_ro_store(path) {
        panic!("failed to re-open DB in read-only mode: {}", e);
    }
}

#[test]
fn rocksdb_chain_store_can_get_header_it_puts() {
    with_db(|db| {
        let header = make_header(1, 0, None);
        db.store_header(&header).unwrap();
        let header2 = db.load_header(&header.hash()).unwrap();
        assert_eq!(header, header2);
    })
}

#[test]
fn rocksdb_chain_store_can_get_block_it_puts() {
    with_db(|db| {
        let block = encoded(&make_header(1, 0, None));

        db.store_block(&block.header.hash(), &block.raw).unwrap();
        let block2 = db.load_block(&block.header.hash()).unwrap();
        assert_eq!(Some(block.raw), block2);
    })
}

#[test]
fn rocksdb_chain_store_can_check_if_block_exists() {
    with_db(|db| {
        let block = encoded(&make_header(1, 0, None));

        assert!(!db.has_block(&block.header.hash()).unwrap());
        db.store_block(&block.header.hash(), &block.raw).unwrap();
        assert!(db.has_block(&block.header.hash()).unwrap());
    })
}

#[test]
#[should_panic(expected = "chain-store integrity failure")]
fn load_header_with_validity_rejects_blob_under_wrong_hash() {
    let tempdir = tempfile::tempdir().unwrap();
    let store = initialise_test_rw_store(tempdir.path());
    let stored = make_header(1, 0, None);
    let requested = make_header(2, 1, None).hash();

    store.db.put([&HEADER_PREFIX[..], &requested[..]].concat(), to_cbor(&stored)).unwrap();

    let _ = store.load_header_with_validity(&requested);
}

#[test]
fn rocksdb_chain_store_returns_not_found_for_nonexistent_block() {
    with_db(|db| {
        let nonexistent_hash: HeaderHash = random_bytes(HEADER).as_slice().try_into().unwrap();
        let result = db.load_block(&nonexistent_hash).unwrap();

        assert_eq!(result, None);
    });
}

#[test]
#[should_panic(expected = "chain-store integrity failure")]
fn load_header_panics_when_blob_is_stored_under_the_wrong_hash() {
    let tempdir = tempfile::tempdir().unwrap();
    let store = initialise_test_rw_store(tempdir.path());
    let stored = make_header(1, 0, None);
    let requested = make_header(2, 1, None).hash();

    store.db.put([&HEADER_PREFIX[..], &requested[..]].concat(), to_cbor(&stored)).unwrap();

    let _ = store.load_header(&requested);
}

#[test]
fn load_block_returns_bytes_without_checking_the_hash() {
    let tempdir = tempfile::tempdir().unwrap();
    let store = initialise_test_rw_store(tempdir.path());
    let stored = encoded(&make_header(1, 0, None));
    let requested = encoded(&make_header(2, 1, None)).header.hash();

    store.store_block(&requested, &stored.raw).unwrap();
    assert_eq!(store.load_block(&requested).unwrap(), Some(stored.raw.clone()));
    assert_eq!(store.snapshot().load_block(&requested).unwrap(), Some(stored.raw));
}

#[test]
fn load_block_returns_bytes_without_checking_the_body() {
    with_db(|db| {
        let block = encoded(&make_header(1, 0, None));
        let mut bytes = block.raw.to_vec();
        *bytes.last_mut().unwrap() ^= 0xff;
        let raw = RawBlock::from(bytes.as_slice());
        db.store_block(&block.header.hash(), &raw).unwrap();
        assert_eq!(db.load_block(&block.header.hash()).unwrap(), Some(raw));
    })
}

#[test]
#[should_panic(expected = "chain-store integrity failure")]
fn load_headers_panics_when_a_key_does_not_match_the_header() {
    let tempdir = tempfile::tempdir().unwrap();
    let store = initialise_test_rw_store(tempdir.path());
    let stored = make_header(1, 0, None);
    let requested = make_header(2, 1, None).hash();

    store.db.put([&HEADER_PREFIX[..], &requested[..]].concat(), to_cbor(&stored)).unwrap();

    let _ = store.load_headers().count();
}

#[test]
fn load_blocks_returns_bytes_without_checking_the_hash() {
    let tempdir = tempfile::tempdir().unwrap();
    let store = initialise_test_rw_store(tempdir.path());
    let stored = encoded(&make_header(1, 0, None));
    let requested = encoded(&make_header(2, 1, None)).header.hash();

    store.db.put([&BLOCK_PREFIX[..], &requested[..]].concat(), stored.raw.as_ref()).unwrap();

    assert_eq!(store.load_blocks().collect::<Vec<_>>(), vec![(requested, stored.raw)]);
}

#[test]
fn best_chain_hash_when_store_is_empty() {
    with_db(|db| assert_eq!(db.get_best_chain_hash(), ORIGIN_HASH))
}

#[test]
fn store_best_chain_tip() {
    with_db(|db| {
        let tip = run_strategy(any::<Header>()).point();
        db.set_best_chain_tip(&tip).unwrap();
        assert_eq!(db.get_best_chain_tip(), tip);
    })
}

#[test]
fn anchor_hash_when_store_is_empty() {
    with_db(|db| {
        assert_eq!(db.get_anchor_hash(), ORIGIN_HASH);
    })
}

#[test]
fn store_anchor_point() {
    with_db(|db| {
        let anchor = run_strategy(any::<Header>()).point();
        db.set_anchor_point(&anchor).unwrap();
        assert_eq!(db.get_anchor_point(), anchor);
    })
}

#[test]
fn anchor_tip_when_store_is_empty() {
    with_db(|db| {
        assert_eq!(db.get_anchor_point(), Point::Origin);
    })
}

#[test]
fn anchor_tip_returns_stored_point_without_loading_header() {
    with_db(|db| {
        let anchor = run_strategy(any::<Header>()).point();
        db.set_anchor_point(&anchor).unwrap();
        assert_eq!(db.get_anchor_point(), anchor);
    })
}

#[test]
fn anchor_tip_returns_tip_of_stored_anchor_header() {
    with_db(|db| {
        let header = make_header(1, 0, None);
        db.store_header(&header).unwrap();
        db.set_anchor_point(&header.point()).unwrap();
        assert_eq!(db.get_anchor_point(), header.point());
    })
}

#[test]
fn store_parent_children_relationship_for_header() {
    with_db(|db| {
        // h0 -> h1 -> h2
        //      \
        //       -> h3
        let mut chain = run_strategy(any_headers_chain(3));
        let h3 = run_strategy(any_with::<Header>(HeaderParams::WithParent(chain[1].hash())));
        chain.push(h3.clone());

        for header in &chain {
            db.store_header(header).unwrap();
        }

        let mut children = db.get_children(&chain[1].hash());
        children.sort();
        let mut expected = vec![chain[2].hash(), h3.hash()];
        expected.sort();
        assert_eq!(children, expected);
    })
}

#[test]
fn store_parent_children_relationship_for_first_header() {
    with_db(|db| {
        // ORIGIN_HASH -> h0
        let chain = run_strategy(any_headers_chain(1));
        db.store_header(&chain[0]).unwrap();

        let children = db.get_children(&ORIGIN_HASH);
        let expected = vec![chain[0].hash()];
        assert_eq!(children, expected);
    })
}

#[test]
fn load_all_headers() {
    with_db_path(|(db, path)| {
        let mut headers: Vec<Header> = vec![];
        for i in 0..10usize {
            let parent = if i == 0 { None } else { Some(headers[i - 1].hash()) };
            let header = make_header(i as u64, i as u64 * 10, parent);
            db.store_header(&header).unwrap();
            headers.push(header);
        }
        headers.sort();

        let db = initialise_test_ro_store(path).unwrap();

        let mut result: Vec<Header> = db.load_headers().collect();
        result.sort();
        assert_eq!(result, headers);
    })
}

#[test]
fn load_parents_children() {
    with_db_path(|(db, path)| {
        // h0 -> h1 -> h2
        //      \
        //       -> h3 -> h4
        let mut chain = run_strategy(any_headers_chain(3));
        let h3 = run_strategy(any_with::<Header>(HeaderParams::WithParent(chain[1].hash())));
        chain.push(h3.clone());
        let h4 = run_strategy(any_with::<Header>(HeaderParams::WithParent(h3.hash())));
        chain.push(h4);

        let mut expected = BTreeMap::new();

        for header in &chain {
            if let Some(parent) = header.parent() {
                expected.entry(parent).or_insert_with(Vec::new).push(header.hash());
            }
            db.store_header(header).unwrap();
        }

        let db = initialise_test_ro_store(path).unwrap();

        let result = sort_entries(db.load_parents_children().collect::<Vec<_>>());
        let expected = sort_entries(expected.into_iter().collect::<Vec<_>>());
        assert_eq!(result, expected);
    })
}

#[test]
fn load_nonces() {
    with_db_path(|(db, path)| {
        let chain = run_strategy(any_headers_chain(3));
        let mut expected = BTreeMap::new();
        for header in &chain {
            let nonces = Nonces {
                active: Nonce::try_from(random_bytes(32).as_slice()).unwrap(),
                evolving: Nonce::try_from(random_bytes(32).as_slice()).unwrap(),
                candidate: Nonce::try_from(random_bytes(32).as_slice()).unwrap(),
                tail: header.parent().unwrap_or(ORIGIN_HASH),
                epoch: Default::default(),
            };
            db.put_nonces(&header.hash(), &nonces).unwrap();
            expected.insert(header.hash(), nonces);
        }

        let db = initialise_test_ro_store(path).unwrap();

        let mut result = db.load_nonces().collect::<Vec<_>>();
        result.sort();
        let mut expected = expected.into_iter().collect::<Vec<_>>();
        expected.sort();
        assert_eq!(result, expected);
    })
}

#[test]
fn load_blocks() {
    with_db_path(|(db, path)| {
        let chain = make_encoded_chain(run_strategy(any_headers_chain(3)), &EraHistory::default());
        let mut expected = BTreeMap::new();
        for block in &chain {
            db.store_block(&block.header.hash(), &block.raw).unwrap();
            expected.insert(block.header.hash(), block.raw.clone());
        }

        let db = initialise_test_ro_store(path).unwrap();

        let mut result = db.load_blocks().collect::<Vec<_>>();
        result.sort();
        let mut expected = expected.into_iter().collect::<Vec<_>>();
        expected.sort();
        assert_eq!(result, expected);
    })
}

#[test]
fn test_retrieve_best_chain() {
    with_db(|db| {
        // create a chain and store it as the best chain
        // with its anchor and tip.
        let chain = run_strategy(any_headers_chain(15));
        for header in &chain {
            db.store_header(header).unwrap();
        }

        // set the chain anchor to the 5th header
        // and the tip to the last header
        db.set_anchor_point(&chain[4].point()).unwrap();
        db.set_best_chain_tip(&chain[14].point()).unwrap();
        let result = db.retrieve_best_chain();
        assert_eq!(result, chain[4..].iter().map(|h| h.hash()).collect::<Vec<_>>());
    })
}

#[test]
fn is_on_best_chain_root_header() {
    with_db(|store| {
        let chain = populate_db(store.clone());
        let root = run_strategy(any_with::<Header>(HeaderParams::WithParent(chain[0].hash())));

        store.roll_forward_chain(&root.point()).expect("should roll forward successfully");

        assert!(store.is_on_best_chain((root.point()).into()));
        assert_eq!(store.get_best_chain_hash(), root.hash());
    });
}

#[test]
fn update_best_chain_to_block_slot_given_new_block_is_valid() {
    with_db(|store| {
        let chain = populate_db(store.clone());
        let new_tip = run_strategy(any_with::<Header>(HeaderParams::WithParent(chain[9].hash())));

        store.roll_forward_chain(&new_tip.point()).expect("should roll forward successfully");

        assert!(store.is_on_best_chain((new_tip.point()).into()));
        assert_eq!(store.get_best_chain_hash(), new_tip.hash());
    });
}

#[test]
fn switch_to_fork_switches_to_fork_and_updates_tip() {
    with_db(|store| {
        let headers = make_forked_headers();
        append_best_chain(store.clone(), headers.main());
        for header in [&headers.h2a, &headers.h3a] {
            store.store_header(header).unwrap();
        }

        store
            .switch_to_fork(&headers.h1.point(), &[headers.h2a.point(), headers.h3a.point()])
            .expect("should replace the best chain successfully");

        assert_eq!(store.get_best_chain_hash(), headers.h3a.hash());
        assert!(!store.is_on_best_chain((headers.h3.point()).into()));
        assert!(store.is_on_best_chain((headers.h2a.point()).into()));
        assert!(store.is_on_best_chain((headers.h3a.point()).into()));
    });
}

#[test]
fn switch_to_fork_raises_error_if_fork_point_is_not_on_best_chain() {
    with_db(|store| {
        let headers = make_forked_headers();
        append_best_chain(store.clone(), headers.main());
        for header in [&headers.h2a, &headers.h3a] {
            store.store_header(header).unwrap();
        }

        let result = store.switch_to_fork(&headers.h2a.point(), &[headers.h3a.point()]);

        if result.is_ok() {
            panic!("expected test to fail");
        }
    });
}

#[test]
fn switch_to_fork_preserves_state_when_fork_point_is_not_on_best_chain() {
    // Atomicity: a switch_to_fork call that fails its fork-point check must leave both
    // the chain index AND the best-tip pointer unchanged from pre-call state.
    with_db(|store| {
        let headers = make_forked_headers();
        append_best_chain(store.clone(), headers.main());
        for header in [&headers.h2a, &headers.h3a] {
            store.store_header(header).unwrap();
        }

        let best_chain_before = store.get_best_chain_hash();
        let chain_before = store.retrieve_best_chain();

        let result = store.switch_to_fork(&headers.h2a.point(), &[headers.h3a.point()]);
        assert!(result.is_err(), "expected fork-point-not-on-chain error");

        assert_eq!(store.get_best_chain_hash(), best_chain_before, "best tip must not move");
        assert_eq!(store.retrieve_best_chain(), chain_before, "chain index must be unchanged");
        assert!(store.is_on_best_chain((headers.h3.point()).into()));
        assert!(!store.is_on_best_chain((headers.h3a.point()).into()));
    });
}

#[test]
fn ancestors_between_returns_the_path_in_parent_to_child_order() {
    with_db(|store| {
        let headers = make_forked_headers();
        append_best_chain(store.clone(), headers.main());

        let path = store.ancestors_between(&headers.h0.point(), headers.h3.hash()).unwrap();

        assert_eq!(path, vec![headers.h1.point(), headers.h2.point(), headers.h3.point()]);
    });
}

#[test]
fn ancestors_between_is_empty_when_from_is_to() {
    with_db(|store| {
        let headers = make_forked_headers();
        append_best_chain(store.clone(), headers.main());

        assert_eq!(store.ancestors_between(&headers.h0.point(), headers.h0.hash()), Some(vec![]));
    });
}

#[test]
fn ancestors_between_reports_a_from_ahead_of_to() {
    with_db(|store| {
        let headers = make_forked_headers();
        append_best_chain(store.clone(), headers.main());
        for header in [&headers.h2a, &headers.h3a] {
            store.store_header(header).unwrap();
        }

        assert_eq!(store.ancestors_between(&headers.h3a.point(), headers.h3.hash()), None);
    });
}

#[test]
fn ancestors_between_reports_a_missing_header() {
    with_db(|store| {
        let headers = make_forked_headers();
        append_best_chain(store.clone(), headers.main());

        let absent = run_strategy(any::<HeaderHash>());
        assert_eq!(store.ancestors_between(&headers.h0.point(), absent), None);
    });
}

#[test]
fn ancestors_between_follows_a_fork_rather_than_the_best_chain() {
    with_db(|store| {
        let headers = make_forked_headers();
        append_best_chain(store.clone(), headers.main());
        for header in [&headers.h2a, &headers.h3a] {
            store.store_header(header).unwrap();
        }

        let path = store.ancestors_between(&headers.h1.point(), headers.h3a.hash()).unwrap();

        assert_eq!(path, vec![headers.h2a.point(), headers.h3a.point()]);
    });
}

#[test]
fn ancestors_between_reports_a_from_on_another_branch() {
    // h0 -> h1 -> h2 -> h3      the best chain
    //  \      \
    //  \       -> h2a -> h3a
    //   ------ -> sibling
    // `sibling` shares h2's slot but hangs off h0, so it is not an ancestor of h3a. Walking up from
    // h3a descends h3a and h2a before reaching h1, whose slot is below `sibling`'s.
    // The search should stop there and return None.
    with_db(|store| {
        let headers = make_forked_headers();
        append_best_chain(store.clone(), headers.main());
        for header in [&headers.h2a, &headers.h3a] {
            store.store_header(header).unwrap();
        }
        let sibling = make_header(3, 3, Some(headers.h0.hash()));
        store.store_header(&sibling).unwrap();
        assert_ne!(sibling.hash(), headers.h2.hash());
        assert!(sibling.slot() > headers.h1.slot() && sibling.slot() < headers.h3a.slot());

        assert_eq!(store.ancestors_between(&sibling.point(), headers.h3a.hash()), None);
    });
}

#[test]
fn find_ancestor_on_best_chain_returns_none_when_start_header_is_not_in_store() {
    with_db(|store| {
        let headers = make_forked_headers();
        append_best_chain(store.clone(), headers.main());
        store.set_anchor_point(&headers.h0.point()).unwrap();

        let absent = run_strategy(any::<HeaderHash>());
        assert_eq!(
            store.find_ancestor_on_best_chain(absent).unwrap(),
            FindAncestorOnBestChainResult::StartHeaderNotFound
        );
    });
}

#[test]
fn find_ancestor_on_best_chain_handles_one_block_fork_off_non_tip() {
    // Best chain: h0 -> h1 -> h2 -> h3
    //                   \
    //                    -> h2a (start, single-block fork off h1)
    with_db(|store| {
        let headers = make_forked_headers();
        append_best_chain(store.clone(), headers.main());
        store.set_anchor_point(&headers.h0.point()).unwrap();
        store.store_header(&headers.h2a).unwrap();

        let result = store.find_ancestor_on_best_chain(headers.h2a.hash()).unwrap();
        assert_eq!(
            result,
            FindAncestorOnBestChainResult::Found {
                fork_point: headers.h1.point(),
                forward_points: NonEmptyVec::singleton(headers.h2a.point())
            }
        );
    });
}

#[test]
fn find_missing_blocks_preserves_boundary_parent_invariant_under_truncation() {
    // For any non-empty return, missing[0].parent() == boundary, regardless of limit.
    with_db(|store| {
        // h0 -> ... -> h9, all headers stored, block present only for h0.
        let chain = populate_blocks(store.clone());
        store.store_block(&chain[0].header.hash(), &chain[0].raw).unwrap();

        for limit in 1..=9usize {
            let MissingBlocksResult::Found(range) = store.find_missing_blocks(chain[9].header.hash(), limit).unwrap()
            else {
                panic!("expected missing blocks");
            };
            let boundary = range.boundary();
            let first_missing = range.first().expect("non-empty missing list with block gap present");
            let first_missing_header = store.load_header(&first_missing.hash()).expect("first missing header exists");
            assert_eq!(
                first_missing_header.parent(),
                Some(boundary.hash()),
                "invariant broken at limit={}: missing[0].parent() != boundary",
                limit,
            );
            assert!(
                range.nb_missing_blocks() <= limit,
                "truncation not respected at limit={}: got {}",
                limit,
                range.nb_missing_blocks(),
            );
        }
    });
}

#[test]
fn next_best_chain_returns_successor_give_valid_point() {
    with_db(|store| {
        let chain = populate_db(store.clone());
        let result = store.next_best_chain(&chain[5].point()).expect("should find successor");
        assert_eq!(result, chain[6].point());
    });
}

#[test]
fn next_best_chain_returns_first_point_on_chain_given_origin() {
    with_db(|store| {
        let chain = populate_db(store.clone());
        let result = store.next_best_chain(&Point::Origin).expect("should find successor");
        assert_eq!(result, chain[0].point());
    });
}

#[test]
fn next_best_chain_returns_slot_zero_point_given_origin() {
    with_db(|store| {
        let h0 = make_header(1, 0, None);
        let h1 = make_header(2, 1, Some(h0.hash()));
        let chain = vec![h0, h1];
        append_best_chain(store.clone(), &chain);

        let result = store.next_best_chain(&Point::Origin).expect("should find successor");

        assert_eq!(result, chain[0].point());
    });
}

#[test]
fn next_best_chain_returns_none_given_point_is_not_on_chain() {
    with_db(|store| {
        let _chain = populate_db(store.clone());
        let invalid_point = Point::Specific(100.into(), run_strategy(any::<HeaderHash>()), BlockHeight::from(100));

        assert!(store.next_best_chain(&invalid_point).is_none());
    });
}

#[test]
fn next_best_chain_returns_none_given_point_is_tip() {
    with_db(|store| {
        let _chain = populate_db(store.clone());
        let tip = store.get_best_chain_hash();
        let tip_header = store.load_header(&tip).unwrap();

        assert!(store.next_best_chain(&tip_header.point()).is_none());
    });
}

#[test]
fn next_best_chain_does_not_jump_a_gap_to_a_non_child() {
    with_db(|store| {
        let h0 = make_header(1, 10, None);
        let h1 = make_header(2, 20, Some(h0.hash()));
        let h2 = make_header(3, 30, Some(h1.hash()));
        store.store_header(&h0).unwrap();
        store.store_header(&h1).unwrap();
        store.store_header(&h2).unwrap();
        store.roll_forward_chain(&h0.point()).unwrap();
        store.roll_forward_chain(&h2.point()).unwrap();

        assert!(store.next_best_chain(&h0.point()).is_none(), "a later best-chain slot is not the successor of h0");
    });
}

#[test]
fn next_best_chain_header_rolls_forward_from_best_chain_pointer() {
    with_db(|store| {
        let chain = populate_db(store.clone());
        let result = store.next_best_chain_header(&chain[5].point()).unwrap();
        assert_eq!(
            result,
            NextBestChainHeader::RollForward {
                point: chain[6].point(),
                header: HeaderContent::new(&chain[6], EraName::Conway)
            }
        );
    });
}

#[test]
fn next_best_chain_header_rolls_forward_from_origin() {
    with_db(|store| {
        let chain = populate_db(store.clone());
        let result = store.next_best_chain_header(&Point::Origin).unwrap();
        assert_eq!(
            result,
            NextBestChainHeader::RollForward {
                point: chain[0].point(),
                header: HeaderContent::new(&chain[0], EraName::Conway)
            }
        );
    });
}

#[test]
fn next_best_chain_header_requests_rollback_for_non_best_chain_pointer() {
    with_db(|store| {
        let headers = make_forked_headers();
        append_best_chain(store.clone(), headers.main());
        for header in [&headers.h2a, &headers.h3a] {
            store.store_header(header).unwrap();
        }

        let result = store.next_best_chain_header(&headers.h3a.point()).unwrap();
        assert_eq!(result, NextBestChainHeader::NeedRollback);
    });
}

#[test]
fn next_best_chain_header_reports_at_tip() {
    with_db(|store| {
        let chain = populate_db(store.clone());
        let result = store.next_best_chain_header(&chain[9].point()).unwrap();
        assert_eq!(result, NextBestChainHeader::AtTip);
    });
}

#[test]
fn chainsync_traverses_imported_blocks_and_the_live_chain() {
    let tempdir = tempfile::tempdir().unwrap();
    let store = Arc::new(initialise_test_rw_store(tempdir.path()));
    let mut archive: Vec<_> = [(0, 0, 0), (1, 1, 0), (0, 1, 21600), (1, 2, 21600)]
        .into_iter()
        .chain((2..=6).map(|tag| (tag, u64::from(tag) + 1, 21600 + u64::from(tag))))
        .scan(None, |parent, (tag, height, slot)| {
            let block = archive_block(tag, height, slot, *parent);
            *parent = Some(block.0.hash());
            Some(block)
        })
        .collect();
    let snapshot = encoded(&make_header(8, 30000, Some(archive.last().unwrap().0.hash())));
    let live = encoded(&make_header(9, 31000, Some(snapshot.header.hash())));
    archive.push(archive_entry(&snapshot));
    store.set_anchor_point(&snapshot.header.point()).unwrap();
    append_best_chain(store.clone(), [&snapshot.header, &live.header]);
    store.store_block(&live.header.hash(), &live.raw).unwrap();
    for block in &archive {
        store.store_historical_blocks(std::slice::from_ref(block)).unwrap();
    }

    // Reimporting a boundary block must not hide its same-slot successor.
    store.store_historical_blocks(&archive[..1]).unwrap();
    let fork = encoded(&make_header(9, 31001, Some(snapshot.header.hash())));
    store.store_header(&fork.header).unwrap();
    store.store_block(&fork.header.hash(), &fork.raw).unwrap();
    store.switch_to_fork(&snapshot.header.point(), &[fork.header.point()]).unwrap();
    assert_eq!(store.next_best_chain_header(&live.header.point()).unwrap(), NextBestChainHeader::NeedRollback);
    assert_eq!(store.next_best_chain(&snapshot.header.point()), Some(fork.header.point()));
    store.switch_to_fork(&snapshot.header.point(), &[live.header.point()]).unwrap();
    drop(store);
    let store = initialise_test_ro_store(tempdir.path()).unwrap();
    let anchor = store.get_anchor_point();
    let tip = store.get_best_chain_tip();
    let mut pointer = store.find_intersect_point(vec![NetworkPoint::Origin]).unwrap().unwrap();
    archive.push(archive_entry(&live));
    let mut expected_range = Vec::new();
    for ((expected, _, block), height) in archive.iter().zip([0, 1, 1, 2, 3, 4, 5, 6, 7, 8, 9]) {
        let NextBestChainHeader::RollForward { point, header } = store.next_best_chain_header(&pointer).unwrap() else {
            panic!("expected a header after {pointer}");
        };
        assert_eq!(point.to_network_point(), *expected);
        assert_eq!(point.block_height(), BlockHeight::from(height));
        assert_eq!(header, HeaderContent::from_block(block).unwrap());
        assert_eq!(amaru_kernel::from_cbor::<HeaderContent>(&to_cbor(&header)), Some(header));
        assert_eq!(store.find_intersect_point(vec![*expected]).unwrap(), Some(point));
        assert_eq!(
            store.find_intersect_point(vec![NetworkPoint::Specific(999999.into(), expected.hash())]).unwrap(),
            None
        );
        expected_range.push(point);
        pointer = point;
    }
    assert_eq!(store.next_best_chain_header(&pointer).unwrap(), NextBestChainHeader::AtTip);
    assert_eq!(store.get_anchor_point(), anchor);
    assert_eq!(store.get_best_chain_tip(), tip);
    assert!(!store.has_header(&archive[0].0.hash()));

    let range = |from: &Point, to: &Point| {
        store.get_block_points_in_range_with_anchor(from, to, &anchor).collect::<Result<Vec<_>, _>>().unwrap()
    };
    assert_eq!(range(&expected_range[0], &tip), expected_range);
    for [boundary, regular] in expected_range.as_chunks::<2>().0.iter().take(2) {
        assert_eq!(range(boundary, regular), [*boundary, *regular]);
        assert!(range(regular, boundary).is_empty());
    }
}

#[test]
fn chainsync_does_not_skip_missing_history_or_accept_unindexed_blocks() {
    let tempdir = tempfile::tempdir().unwrap();
    let store = Arc::new(initialise_test_rw_store(tempdir.path()));
    let blocks = make_linear_blocks(4);
    store.store_historical_blocks(&blocks.iter().map(archive_entry).collect::<Vec<_>>()).unwrap();
    append_best_chain(store.clone(), [&blocks[3].header]);
    store.set_anchor_point(&blocks[3].header.point()).unwrap();
    store.remove_block(&blocks[1].header.hash()).unwrap();
    assert_eq!(store.next_best_chain(&blocks[0].header.point()), None);
    assert!(store.next_best_chain_header(&blocks[0].header.point()).is_err());
    assert!(
        store
            .get_block_points_in_range_and_anchor(&blocks[0].header.point(), &blocks[3].header.point())
            .1
            .collect::<Result<Vec<_>, _>>()
            .is_err()
    );
    assert_eq!(store.find_intersect_point(vec![blocks[1].header.point().into()]).unwrap(), None);
    let other = encoded(&make_header(2, 2, Some(blocks[0].header.hash())));
    store.store_block(&other.header.hash(), &other.raw).unwrap();
    assert_eq!(store.find_intersect_point(vec![other.header.point().into()]).unwrap(), None);
}

fn archive_entry(block: &EncodedTestBlock) -> (NetworkPoint, Option<HeaderHash>, RawBlock) {
    (block.header.point().into(), block.header.parent(), block.raw.clone())
}

mod chainsync_reads {
    use std::sync::Mutex;

    use super::*;

    #[derive(Debug, Default, PartialEq, Eq)]
    struct Reads {
        blocks: usize,
        metadata: usize,
        history: usize,
    }

    struct CountingDb<T> {
        inner: T,
        reads: Arc<Mutex<Reads>>,
    }

    impl<T> CountingDb<T> {
        fn record(&self, key: &[u8]) {
            let mut reads = self.reads.lock().unwrap();
            reads.blocks += usize::from(key.starts_with(&BLOCK_PREFIX));
            reads.metadata += usize::from(key.starts_with(&BLOCK_METADATA_PREFIX));
            reads.history += usize::from(key.starts_with(&HISTORICAL_BLOCK_PREFIX));
        }

        fn take_reads(&self) -> Reads {
            std::mem::take(&mut *self.reads.lock().unwrap())
        }
    }

    impl<T: DbOps> DbOps for CountingDb<T> {
        type Iter<'a>
            = T::Iter<'a>
        where
            Self: 'a;

        fn get_pinned(
            &self,
            key: &[u8],
            opts: ReadOptions,
        ) -> Result<Option<rocksdb::DBPinnableSlice<'_>>, StoreError> {
            self.record(key);
            self.inner.get_pinned(key, opts)
        }

        fn multi_get(&self, keys: &[&[u8]], opts: ReadOptions) -> Vec<Result<Option<Vec<u8>>, StoreError>> {
            keys.iter().for_each(|key| self.record(key));
            self.inner.multi_get(keys, opts)
        }

        fn iterator_opt<'a>(&'a self, mode: IteratorMode<'_>, opts: ReadOptions) -> Self::Iter<'a> {
            if let IteratorMode::From(key, _) = &mode {
                self.record(key);
            }
            self.inner.iterator_opt(mode, opts)
        }
    }

    impl ReadChainStore for RocksDBStore<CountingDb<DB>> {
        fn snapshot(&self) -> Box<dyn BaseReadChainStore + '_> {
            Box::new(RocksDBStore {
                basedir: self.basedir.clone(),
                db: CountingDb { inner: self.db.inner.snapshot(), reads: self.db.reads.clone() },
            })
        }
    }

    fn count_reads(store: RocksDBStore) -> RocksDBStore<CountingDb<DB>> {
        RocksDBStore { basedir: store.basedir, db: CountingDb { inner: store.db, reads: Arc::default() } }
    }

    #[test]
    fn chainsync_reads_history_only_for_historical_points() {
        let tempdir = tempfile::tempdir().unwrap();
        let store = initialise_test_rw_store(tempdir.path());
        let blocks = make_linear_blocks(4);
        store.store_historical_blocks(&blocks[..3].iter().map(archive_entry).collect::<Vec<_>>()).unwrap();
        for block in &blocks[2..] {
            store.store_header(&block.header).unwrap();
            store.roll_forward_chain(&block.header.point()).unwrap();
        }
        let anchor = blocks[2].header.point();
        let tip = blocks[3].header.point();
        store.set_anchor_point(&anchor).unwrap();
        let store = count_reads(store);
        let next = |from| {
            let result = store.next_best_chain_header(&from).unwrap();
            let NextBestChainHeader::RollForward { point, .. } = result else {
                panic!("expected a successor of {from}, got {result:?}");
            };
            point
        };

        let point = blocks[0].header.point();
        assert_eq!(next(anchor), tip);
        assert_eq!(store.find_intersect_point(vec![tip.into()]).unwrap(), Some(tip));
        assert_eq!(store.next_best_chain(&anchor), Some(tip));
        assert_eq!(store.find_anchor_at_height(tip.block_height()), Some(tip));
        assert!(!store.is_on_best_chain(point.into()));
        assert_eq!(store.load_point(&point.hash()), None);
        assert_eq!(store.db.take_reads(), Reads::default());

        assert_eq!(store.find_intersect_point(vec![point.into()]).unwrap(), Some(point));
        assert_eq!(store.db.take_reads(), Reads { blocks: 1, metadata: 1, history: 1 });
        let unknown = NetworkPoint::Specific(point.slot_or_default(), HeaderHash::from([0x99; 32]));
        assert_eq!(store.find_intersect_point(vec![unknown; 1000]).unwrap(), None);
        assert_eq!(store.db.take_reads(), Reads { blocks: 0, metadata: 1, history: 1 });

        assert_eq!(next(Point::Origin), point);
        assert_eq!(store.db.take_reads(), Reads { blocks: 1, metadata: 1, history: 1 });
        let historical = blocks[1].header.point();
        assert_eq!(next(point), historical);
        assert_eq!(store.db.take_reads(), Reads { blocks: 1, metadata: 3, history: 1 });
        assert_eq!(next(historical), anchor);
        assert_eq!(store.db.take_reads(), Reads { blocks: 0, metadata: 4, history: 1 });
    }

    #[test]
    fn cyclic_history_is_rejected_after_three_metadata_reads() {
        let tempdir = tempfile::tempdir().unwrap();
        let store = initialise_test_rw_store(tempdir.path());
        let block = &make_linear_blocks(1)[0];
        let point = block.header.point();
        store.store_historical_blocks(&[(point.into(), Some(point.hash()), block.raw.clone())]).unwrap();
        let store = count_reads(store);
        assert!(store.find_intersect_point(vec![point.into(); 1000]).is_err());
        assert_eq!(store.db.take_reads(), Reads { blocks: 0, metadata: 3, history: 1 });
        assert!(store.next_best_chain_header(&Point::Origin).is_err());
        assert_eq!(store.db.take_reads(), Reads { blocks: 0, metadata: 3, history: 1 });
    }
}

fn archive_block(
    tag: u8,
    height: u64,
    slot: u64,
    parent: Option<HeaderHash>,
) -> (NetworkPoint, Option<HeaderHash>, RawBlock) {
    use amaru_kernel::{Hasher, cbor};

    let mut header = cbor::Encoder::new(Vec::new());
    if tag <= 1 {
        header.array(4).unwrap().u32(2).unwrap().encode(parent).unwrap().null().unwrap();
        if tag == 0 {
            header.array(2).unwrap().u64(slot / 21600).unwrap();
        } else {
            header.array(4).unwrap().encode((slot / 21600, slot % 21600)).unwrap().bytes(&[0; 32]).unwrap();
        }
        header.array(1).unwrap().u64(height).unwrap();
        if tag == 1 {
            header.null().unwrap();
        }
    } else {
        header.array(2).unwrap().array(3).unwrap().u64(height).unwrap().u64(slot).unwrap().encode(parent).unwrap();
        header.null().unwrap();
    }
    let header = header.into_writer();
    let mut hasher = Hasher::<256>::new();
    if tag <= 1 {
        hasher.input(&[0x82, tag]);
    }
    hasher.input(&header);
    let point = NetworkPoint::Specific(slot.into(), hasher.finalize());
    let mut block = vec![0x82, tag, 0x81];
    block.extend(header);
    (point, parent, RawBlock::from(block.into_boxed_slice()))
}

#[test]
fn find_anchor_at_height_returns_first_header_at_or_above_target() {
    with_db(|store| {
        // populate_db sets the anchor to chain[0] (block_height = 1) and best chain to chain[9].
        let chain = populate_db(store.clone());

        let result = store.find_anchor_at_height(BlockHeight::from(5));
        assert_eq!(result, Some(chain[4].point()));
    });
}

#[test]
fn find_anchor_at_height_returns_none_when_target_at_or_below_current_anchor() {
    with_db(|store| {
        // Anchor is at chain[0] (block_height = 1).
        let _chain = populate_db(store.clone());

        assert!(store.find_anchor_at_height(BlockHeight::from(0)).is_none());
        assert!(store.find_anchor_at_height(BlockHeight::from(1)).is_none());
    });
}

#[test]
fn find_anchor_at_height_returns_none_when_target_beyond_best_chain() {
    with_db(|store| {
        // Best chain tip is chain[9] (block_height = 10).
        let _chain = populate_db(store.clone());

        assert!(store.find_anchor_at_height(BlockHeight::from(100)).is_none());
    });
}

#[test]
fn find_anchor_at_height_walks_from_origin_when_anchor_is_origin() {
    with_db(|store| {
        // Do not set an anchor; leave it at ORIGIN. Only roll forward the best chain.
        let chain = run_strategy(any_headers_chain(10));
        for header in chain.iter() {
            store.store_header(header).unwrap();
            store.roll_forward_chain(&header.point()).unwrap();
        }
        assert_eq!(store.get_anchor_hash(), ORIGIN_HASH);

        let result = store.find_anchor_at_height(BlockHeight::from(3));
        assert_eq!(result, Some(chain[2].point()));
    });
}

#[test]
fn unvalidated_ancestor_hashes_returns_missing_validity_segment_in_chain_order() {
    with_db(|store| {
        // h0 -> h1(valid) -> h2(?) -> h3(start)
        //        \
        //         -> h2a -> h3a
        let headers = make_forked_headers();
        for header in headers.all() {
            store.store_header(header).unwrap();
        }
        store.set_block_valid(&headers.h1.hash(), true).unwrap();

        let result = store.unvalidated_ancestor_hashes(headers.h3.hash());
        assert_eq!(result, (vec![headers.h2.hash(), headers.h3.hash()], true));
    });
}

#[test]
fn unvalidated_ancestor_hashes_marks_chain_invalid_when_it_hits_invalid_ancestor() {
    with_db(|store| {
        // h0 -> h1(invalid) -> h2(?) -> h3(start)
        //          \
        //           -> h2a -> h3a
        let headers = make_forked_headers();
        for header in headers.all() {
            store.store_header(header).unwrap();
        }
        store.set_block_valid(&headers.h1.hash(), false).unwrap();

        let result = store.unvalidated_ancestor_hashes(headers.h3.hash());
        assert_eq!(result, (vec![headers.h2.hash(), headers.h3.hash()], false));
    });
}

#[test]
fn find_ancestor_on_best_chain_returns_best_chain_intersection_and_forward_path() {
    with_db(|store| {
        // Best chain: h0 -> h1 -> h2 -> h3
        //                   \
        // fork:              -> h2a -> h3a(start)
        let headers = make_forked_headers();
        append_best_chain(store.clone(), headers.main());
        store.set_anchor_point(&headers.h0.point()).unwrap();
        for header in [&headers.h2a, &headers.h3a] {
            store.store_header(header).unwrap();
        }

        let result = store.find_ancestor_on_best_chain(headers.h3a.hash()).unwrap();
        assert_eq!(
            result,
            FindAncestorOnBestChainResult::Found {
                fork_point: headers.h1.point(),
                forward_points: NonEmptyVec::new(headers.h2a.point(), vec![headers.h3a.point()])
            }
        );
    });
}

#[test]
fn find_ancestor_on_best_chain_returns_none_when_start_is_already_on_best_chain() {
    with_db(|store| {
        let headers = make_forked_headers();
        append_best_chain(store.clone(), headers.main());
        store.set_anchor_point(&headers.h0.point()).unwrap();

        let result = store.find_ancestor_on_best_chain(headers.h3.hash()).unwrap();
        assert_eq!(result, FindAncestorOnBestChainResult::NotFound);
    });
}

#[test]
fn find_common_ancestor_returns_shared_point_between_forks() {
    with_db(|store| {
        // h0 -> h1 -> h2 -> h3
        //        \
        //         -> h2a -> h3a
        // common_ancestor(h3, h3a) = h1
        let headers = make_forked_headers();
        for header in headers.all() {
            store.store_header(header).unwrap();
        }

        let result = store.find_common_ancestor(headers.h3.hash(), headers.h3a.hash()).unwrap();
        assert_eq!(result, FindCommonAncestorResult::Found(headers.h1.point()));
    });
}

#[test]
fn sample_ancestor_points_returns_exponential_walk_back_from_best_tip() {
    with_db(|store| {
        // Best chain:
        // h0 -> h1 -> h2 -> h3 -> h4 -> h5 -> h6 -> h7 -> h8 -> h9 (tip)
        // Samples:
        // h9, h8, h7, h5, h1, h0
        let chain = populate_db(store.clone());

        let result = store.sample_ancestor_points().unwrap();

        assert_eq!(
            result,
            SampleAncestorPointsResult::Found(vec![
                chain[9].point(),
                chain[8].point(),
                chain[7].point(),
                chain[5].point(),
                chain[1].point(),
                chain[0].point(),
            ])
        );
    });
}

#[test]
fn test_intersect_points_includes_best_point_and_are_spaced_with_a_factor_2() {
    with_db(|store| {
        let mut parent = None;
        for slot in 0..=100 {
            let header = make_header(slot + 1, slot, parent);
            store.store_header(&header).unwrap();
            store.roll_forward_chain(&header.point()).unwrap();
            parent = Some(header.hash());
        }

        let SampleAncestorPointsResult::Found(result) = store.sample_ancestor_points().unwrap() else {
            panic!("no ancestor point could be sampled");
        };
        let slots = result.iter().map(|point| u64::from(point.slot_or_default())).collect::<Vec<_>>();

        assert_eq!(slots, vec![100, 99, 98, 96, 92, 84, 68, 36, 0]);
    });
}

#[test]
fn find_missing_blocks_returns_path_from_nearest_available_block_to_tip() {
    with_db(|store| {
        // Best chain:
        // h0 -> h1 -> h2 -> h3 -> h4 -> h5 -> h6 -> h7 -> h8 -> h9 (tip)
        //                                     *
        //                                 block present
        // Missing path to fetch from h9:
        // h6 -> h7 -> h8 -> h9
        let chain = populate_blocks(store.clone());
        store.store_block(&chain[6].header.hash(), &chain[6].raw).unwrap();

        let result = store.find_missing_blocks(chain[9].header.hash(), 10).unwrap();

        assert_eq!(
            result,
            MissingBlocksResult::Found(MissingBlocks::new(
                chain[6].header.point(),
                vec![chain[7].header.point(), chain[8].header.point(), chain[9].header.point()],
            ))
        );
    });
}

#[test]
fn find_missing_blocks_returns_none_when_tip_is_not_found() {
    with_db(|store| {
        let missing_tip = run_strategy(any::<HeaderHash>());
        let result = store.find_missing_blocks(missing_tip, 10).unwrap();
        assert_eq!(result, MissingBlocksResult::StartHeaderNotFound);
    });
}

#[test]
fn find_missing_blocks_returns_boundary_only_when_tip_block_exists() {
    with_db(|store| {
        // Best chain:
        // h0 -> h1 -> h2 -> h3 -> h4 -> h5 -> h6 -> h7 -> h8 -> h9 (tip)
        //                                                 *
        //                                              block present
        let chain = populate_blocks(store.clone());
        store.store_block(&chain[9].header.hash(), &chain[9].raw).unwrap();

        let result = store.find_missing_blocks(chain[9].header.hash(), 10).unwrap();
        assert_eq!(result, MissingBlocksResult::Found(MissingBlocks::new(chain[9].header.point(), vec![])));
    });
}

#[test]
fn read_snapshot_keeps_original_best_chain_view_after_store_changes() {
    with_read_db(
        |store| {
            populate_db(store);
        },
        |store, snapshot| {
            let best_chain_hash = snapshot.get_best_chain_hash();
            let tip = snapshot.load_header(&best_chain_hash).expect("tip should exist in snapshot");
            let next_slot = u64::from(tip.slot()) + 1;
            let new_tip = make_header(next_slot, next_slot, Some(tip.hash()));

            store.store_header(&new_tip).expect("should store header successfully");
            store.roll_forward_chain(&new_tip.point()).expect("should roll forward successfully");
            assert_eq!(snapshot.get_best_chain_hash(), best_chain_hash);
            assert!(!snapshot.is_on_best_chain((new_tip.point()).into()));
            assert!(snapshot.next_best_chain(&tip.point()).is_none());
        },
    );
}

#[test]
fn read_snapshot_exposes_direct_read_operations() {
    let chain = make_forked_chain();
    let headers = chain.headers();
    let nonces = Nonces {
        active: Nonce::try_from(random_bytes(32).as_slice()).unwrap(),
        evolving: Nonce::try_from(random_bytes(32).as_slice()).unwrap(),
        candidate: Nonce::try_from(random_bytes(32).as_slice()).unwrap(),
        tail: headers.h1.hash(),
        epoch: Default::default(),
    };
    let block = chain.h3.raw.clone();

    with_read_db(
        {
            let headers = headers.clone();
            let nonces = nonces.clone();
            let block = block.clone();
            move |store| {
                append_best_chain(store.clone(), headers.main());
                for header in [&headers.h2a, &headers.h3a] {
                    store.store_header(header).unwrap();
                }
                store.set_anchor_point(&headers.h0.point()).unwrap();
                store.put_nonces(&headers.h2.hash(), &nonces).unwrap();
                store.store_block(&headers.h3.hash(), &block).unwrap();
                store.set_block_valid(&headers.h2.hash(), true).unwrap();
            }
        },
        {
            let headers = headers.clone();
            let nonces = nonces.clone();
            let block = block.clone();
            move |_store, snapshot| {
                let mut children = snapshot.get_children(&headers.h1.hash());
                children.sort();
                let mut expected_children = vec![headers.h2.hash(), headers.h2a.hash()];
                expected_children.sort();

                assert_eq!(snapshot.load_header(&headers.h2.hash()), Some(headers.h2.clone()));
                assert_eq!(
                    snapshot.load_header_with_validity(&headers.h2.hash()),
                    Some((headers.h2.clone(), Some(true)))
                );
                assert_eq!(children, expected_children);
                assert_eq!(snapshot.get_anchor_hash(), headers.h0.hash());
                assert_eq!(snapshot.get_best_chain_hash(), headers.h3.hash());
                assert_eq!(snapshot.get_nonces(&headers.h2.hash()), Some(nonces.clone()));
                assert_eq!(snapshot.load_block(&headers.h3.hash()).unwrap(), Some(block.clone()));
                assert!(snapshot.has_header(&headers.h3a.hash()));
                assert!(!snapshot.has_header(&run_strategy(any::<HeaderHash>())));
            }
        },
    );
}

#[test]
fn read_snapshot_supports_best_chain_traversal() {
    let chain = make_linear_headers(10);

    with_read_db(
        {
            let chain = chain.clone();
            move |store| {
                store.set_anchor_point(&chain[0].point()).unwrap();
                append_best_chain(store.clone(), &chain);
            }
        },
        {
            let chain = chain.clone();
            move |store, snapshot| {
                let invalid_point =
                    Point::Specific(100.into(), run_strategy(any::<HeaderHash>()), BlockHeight::from(100));

                assert_eq!(store.retrieve_best_chain(), chain.iter().map(Header::hash).collect::<Vec<_>>());
                assert!(snapshot.is_on_best_chain((chain[0].point()).into()));
                assert!(!snapshot.is_on_best_chain((invalid_point).into()));
                assert_eq!(snapshot.next_best_chain(&Point::Origin), Some(chain[0].point()));
                assert_eq!(snapshot.next_best_chain(&chain[5].point()), Some(chain[6].point()));
                assert_eq!(snapshot.next_best_chain(&chain[9].point()), None);
            }
        },
    );
}

#[test]
fn read_snapshot_supports_best_chain_traversal_from_origin_to_slot_zero() {
    let h0 = make_header(1, 0, None);
    let h1 = make_header(2, 1, Some(h0.hash()));
    let chain = vec![h0, h1];

    with_read_db(
        {
            let chain = chain.clone();
            move |store| {
                append_best_chain(store.clone(), &chain);
            }
        },
        {
            let chain = chain.clone();
            move |_store, snapshot| {
                assert_eq!(snapshot.next_best_chain(&Point::Origin), Some(chain[0].point()));
                assert_eq!(snapshot.next_best_chain(&chain[0].point()), Some(chain[1].point()));
            }
        },
    );
}

#[test]
fn read_snapshot_supports_find_intersect_point_queries() {
    let chain = make_linear_headers(10);

    with_read_db(
        {
            let chain = chain.clone();
            move |store| {
                append_best_chain(store.clone(), &chain);
                store.set_anchor_point(&chain[5].point()).unwrap();
            }
        },
        {
            let chain = chain.clone();
            move |store, _snapshot| {
                let unknown = NetworkPoint::Specific(Slot::from(999), Hash::new([0xff; HEADER]));

                // intersect one point
                assert_eq!(
                    store.find_intersect_point(vec![chain[5].point().to_network_point()]).unwrap(),
                    Some(chain[5].point())
                );
                // intersect the most recent point
                assert_eq!(
                    store
                        .find_intersect_point(vec![
                            chain[3].point().to_network_point(),
                            chain[7].point().to_network_point(),
                        ])
                        .unwrap(),
                    Some(chain[7].point())
                );
                // intersect the most recent point
                assert_eq!(
                    store.find_intersect_point(vec![chain[2].point().to_network_point()]).unwrap(),
                    Some(chain[2].point())
                );
                // intersect with no points
                assert_eq!(store.find_intersect_point(vec![]).unwrap(), None);
                // intersect with an unknown point
                assert_eq!(store.find_intersect_point(vec![unknown]).unwrap(), None);
            }
        },
    );
}

#[test]
fn find_intersect_point_returns_origin_when_best_chain_is_non_empty() {
    with_db(|store| {
        let _chain = populate_db(store.clone());

        assert_eq!(store.find_intersect_point(vec![NetworkPoint::Origin]).unwrap(), Some(Point::Origin));
    });
}

#[test]
fn read_snapshot_supports_ancestor_fork_and_sampling_queries() {
    let headers = make_forked_headers();
    let chain = make_linear_headers(10);

    with_read_db(
        {
            let headers = headers.clone();
            let chain = chain.clone();
            move |store| {
                append_best_chain(store.clone(), headers.main());
                for header in [&headers.h2a, &headers.h3a] {
                    store.store_header(header).unwrap();
                }
                store.set_anchor_point(&headers.h0.point()).unwrap();
                store.set_block_valid(&headers.h1.hash(), true).unwrap();

                append_best_chain(store.clone(), &chain[4..]);
            }
        },
        {
            let headers = headers.clone();
            let chain = chain.clone();
            move |store, _snapshot| {
                assert_eq!(
                    store.unvalidated_ancestor_hashes(headers.h3.hash()),
                    (vec![headers.h2.hash(), headers.h3.hash()], true)
                );
                assert_eq!(
                    store.find_ancestor_on_best_chain(headers.h3a.hash()).unwrap(),
                    FindAncestorOnBestChainResult::Found {
                        fork_point: headers.h1.point(),
                        forward_points: NonEmptyVec::new(headers.h2a.point(), vec![headers.h3a.point()])
                    }
                );
                assert_eq!(
                    store.find_common_ancestor(headers.h3.hash(), headers.h3a.hash()).unwrap(),
                    FindCommonAncestorResult::Found(headers.h1.point())
                );
                assert_eq!(
                    store.sample_ancestor_points().unwrap(),
                    SampleAncestorPointsResult::Found(vec![
                        chain[9].point(),
                        chain[8].point(),
                        chain[7].point(),
                        chain[5].point(),
                        chain[1].point(),
                        chain[0].point(),
                    ])
                );
            }
        },
    );
}

#[test]
fn read_snapshot_supports_missing_block_queries() {
    let chain = make_linear_blocks(10);

    with_read_db(
        {
            let chain = chain.clone();
            move |store| {
                store.set_anchor_point(&chain[0].header.point()).unwrap();
                append_best_chain(store.clone(), chain.iter().map(|b| &b.header));
                store.store_block(&chain[6].header.hash(), &chain[6].raw).unwrap();
            }
        },
        {
            let chain = chain.clone();
            move |store, _snapshot| {
                let missing_tip = run_strategy(any::<HeaderHash>());

                assert_eq!(
                    store.find_missing_blocks(chain[9].header.hash(), 10).unwrap(),
                    MissingBlocksResult::Found(MissingBlocks::new(
                        chain[6].header.point(),
                        vec![chain[7].header.point(), chain[8].header.point(), chain[9].header.point()],
                    ))
                );
                assert_eq!(
                    store.find_missing_blocks(missing_tip, 10).unwrap(),
                    MissingBlocksResult::StartHeaderNotFound
                );
            }
        },
    );
}

#[test]
fn read_snapshot_supports_child_tips_all() {
    let chain = make_forked_chain();
    let headers = chain.headers();

    with_read_db(
        {
            let chain = chain.clone();
            move |store| {
                for block in chain.all() {
                    store.store_header(&block.header).unwrap();
                    store.store_block(&block.header.hash(), &block.raw).unwrap();
                }
            }
        },
        {
            move |store, _snapshot| {
                let mut tips = store.child_tips(&headers.h0.hash(), ChildTipsMode::All);
                tips.sort();
                let mut expected = vec![headers.h3.point(), headers.h3a.point()];
                expected.sort();
                assert_eq!(tips, expected, "\nheaders\n{headers}");
            }
        },
    );
}

#[test]
fn read_snapshot_supports_child_tips_skip_invalid() {
    let chain = make_forked_chain();
    let headers = chain.headers();

    with_read_db(
        {
            let chain = chain.clone();
            let headers = headers.clone();
            move |store| {
                for block in chain.all() {
                    store.store_header(&block.header).unwrap();
                    store.store_block(&block.header.hash(), &block.raw).unwrap();
                    store.set_block_valid(&block.header.hash(), block.header.hash() != headers.h2.hash()).unwrap();
                }
            }
        },
        {
            move |store, _snapshot| {
                assert_eq!(
                    store.child_tips(&headers.h0.hash(), ChildTipsMode::SkipInvalid),
                    vec![headers.h3a.point()],
                    "\nheaders\n{headers}"
                );
            }
        },
    );
}

#[test]
fn opcert_sequence_number_is_none_for_an_unknown_pool() {
    with_db(|db| {
        let header1 = make_header_with_op_cert_seq(1, 1, None, 3);
        let header2 = make_header_with_op_cert_seq(2, 2, Some(header1.hash()), 4);
        db.store_header(&header1).unwrap();
        db.roll_forward_chain(&header1.point()).unwrap();
        db.set_anchor_point(&header1.point()).unwrap();
        db.store_header(&header2).unwrap();

        let unknown_pool_id = run_strategy(any::<PoolId>());
        assert_eq!(db.get_latest_opcert_sequence_number(&unknown_pool_id, &header2).unwrap(), None);
    })
}

#[test]
fn storing_a_header_records_its_opcert_sequence_number() {
    with_db(|db| {
        let header1 = make_header_with_op_cert_seq(1, 1, None, 3);
        let header2 = make_header_with_op_cert_seq(2, 2, Some(header1.hash()), 4);
        let header3 = make_header_with_op_cert_seq(3, 3, Some(header2.hash()), 5);
        db.store_header(&header1).unwrap();
        db.roll_forward_chain(&header1.point()).unwrap();
        db.set_anchor_point(&header1.point()).unwrap();
        db.store_header(&header1).unwrap();
        db.store_header(&header2).unwrap();
        db.store_header(&header3).unwrap();
        let pool_id = header1.pool_id();

        assert_eq!(db.get_latest_opcert_sequence_number(&pool_id, &header1).unwrap(), None, "no parent for header1");
        assert_eq!(
            db.get_latest_opcert_sequence_number(&pool_id, &header2).unwrap(),
            Some(3),
            "the opcert sequence number of its parent"
        );
        assert_eq!(
            db.get_latest_opcert_sequence_number(&pool_id, &header3).unwrap(),
            Some(4),
            "the opcert sequence number of its parent"
        );
    })
}

#[test]
fn storing_a_validated_header_records_its_opcert_sequence_number() {
    with_db(|db| {
        let header1 = make_header_with_op_cert_seq(1, 1, None, 3);
        let header2 = make_header_with_op_cert_seq(2, 2, Some(header1.hash()), 4);
        let header3 = make_header_with_op_cert_seq(3, 3, Some(header2.hash()), 5);
        db.store_validated_header(&header1, &Nonces::for_tests()).unwrap();
        db.roll_forward_chain(&header1.point()).unwrap();
        db.set_anchor_point(&header1.point()).unwrap();
        db.store_validated_header(&header2, &Nonces::for_tests()).unwrap();
        db.store_validated_header(&header3, &Nonces::for_tests()).unwrap();
        let pool_id = header1.pool_id();

        assert_eq!(
            db.get_latest_opcert_sequence_number(&pool_id, &header2).unwrap(),
            Some(3),
            "the opcert sequence number of its parent"
        );
        assert_eq!(
            db.get_latest_opcert_sequence_number(&pool_id, &header3).unwrap(),
            Some(4),
            "the opcert sequence number of its parent"
        );
    })
}

#[test]
fn pools_can_be_initialized_with_opcert_sequence_numbers() {
    with_db(|db| {
        // mirror bootstrap + first-start initialization (build_node.rs)
        let tip = make_header(1, 100, None);
        db.store_header(&tip).unwrap();
        db.set_anchor_point(&tip.point()).unwrap();
        db.roll_forward_chain(&tip.point()).unwrap();

        let pool_id = run_strategy(any::<PoolId>());
        db.put_opcert_seed(&OpcertSequenceNumbers::from(BTreeMap::from([(pool_id, 5)])), &tip.point()).unwrap();

        let next = make_header(2, 110, Some(tip.hash()));
        db.store_header(&next).unwrap();
        assert_eq!(db.get_latest_opcert_sequence_number(&pool_id, &next).unwrap(), Some(5));
        assert_eq!(db.get_latest_opcert_sequence_number(&pool_id, &tip).unwrap(), None);
    })
}

#[test]
fn a_header_entry_supersedes_an_older_seed_entry() {
    with_db(|db| {
        let seed_header = make_header(1, 100, None);
        let header = make_header_with_op_cert_seq(2, 200, Some(seed_header.hash()), 6);
        let next = make_header(3, 300, Some(header.hash()));
        let pool_id = header.pool_id();
        let seed = OpcertSequenceNumbers::from(BTreeMap::from([(pool_id, 5)]));
        db.store_header(&seed_header).unwrap();
        db.roll_forward_chain(&seed_header.point()).unwrap();
        db.set_anchor_point(&seed_header.point()).unwrap();
        db.put_opcert_seed(&seed, &seed_header.point()).unwrap();
        db.store_header(&header).unwrap();
        db.store_header(&next).unwrap();

        assert_eq!(db.get_latest_opcert_sequence_number(&pool_id, &header).unwrap(), Some(5));
        assert_eq!(db.get_latest_opcert_sequence_number(&pool_id, &next).unwrap(), Some(6));
    })
}

#[test]
fn opcert_lookup_follows_forks() {
    with_db(|db| {
        // root 1 -> fork_a 5 -> next_a
        //        -> fork_b 2 -> next_b
        let root = make_header_with_op_cert_seq(1, 10, None, 1);
        let fork_a = make_header_with_op_cert_seq(2, 20, Some(root.hash()), 5);
        let fork_b = make_header_with_op_cert_seq(2, 25, Some(root.hash()), 2);
        let next_a = make_header(3, 30, Some(fork_a.hash()));
        let next_b = make_header(3, 35, Some(fork_b.hash()));
        db.store_header(&root).unwrap();
        db.roll_forward_chain(&root.point()).unwrap();
        db.set_anchor_point(&root.point()).unwrap();
        for h in [&fork_a, &fork_b, &next_a, &next_b] {
            db.store_header(h).unwrap();
        }
        let pool_id = root.pool_id();

        assert_eq!(db.get_latest_opcert_sequence_number(&pool_id, &root).unwrap(), None);
        assert_eq!(db.get_latest_opcert_sequence_number(&pool_id, &fork_a).unwrap(), Some(1));
        assert_eq!(db.get_latest_opcert_sequence_number(&pool_id, &fork_b).unwrap(), Some(1));
        assert_eq!(db.get_latest_opcert_sequence_number(&pool_id, &next_a).unwrap(), Some(5));
        assert_eq!(db.get_latest_opcert_sequence_number(&pool_id, &next_b).unwrap(), Some(2));
    })
}

// MIGRATIONS

#[test]
fn fails_to_open_rw_db_if_it_does_not_exist() {
    let tempdir = tempfile::tempdir().unwrap();
    let path = tempdir.path();
    let basedir = init_dir(path);
    let config = RocksDbConfig::new(basedir);

    let result = RocksDBStore::open(&config);
    match result {
        Err(StoreError::OpenError { .. }) => (), // OK
        Err(e) => panic!("Expected OpenError error, got: {:?}", e),
        _other => panic!("Expected failure to open RocksDBStore but it succeeded"),
    }
}

#[cfg(not(target_os = "windows"))]
#[test]
fn fails_to_open_rw_db_if_it_exists_with_wrong_version() {
    let tempdir = tempfile::tempdir().unwrap();
    let target = tempdir.path();
    let config = RocksDbConfig::new(target.to_path_buf());
    let source = PathBuf::from("sample-chain-db/v0");

    copy_recursively(source, target).unwrap();

    let result = RocksDBStore::open(&config);
    match result {
        Err(StoreError::IncompatibleChainStoreVersions { stored, current }) => {
            assert_eq!(stored, 0);
            assert_eq!(current, CHAIN_DB_VERSION);
        }
        Err(e) => panic!("Expected OpenError error, got: {:?}", e),
        _other => panic!("Expected failure to open RocksDBStore but it succeeded"),
    }
}

#[cfg(not(target_os = "windows"))]
#[test]
fn open_with_older_version_recommends_migration() {
    let tempdir = tempfile::tempdir().unwrap();
    let target = tempdir.path();
    let config = RocksDbConfig::new(target.to_path_buf());
    let source = PathBuf::from("sample-chain-db/v0");

    copy_recursively(source, target).unwrap();

    let err = match RocksDBStore::open(&config) {
        Err(err) => err,
        Ok(_) => panic!("opening an older chain DB version must fail"),
    };
    let message = err.to_string();

    assert!(
        matches!(err, StoreError::IncompatibleChainStoreVersions { stored: 0, current } if current == CHAIN_DB_VERSION),
        "expected IncompatibleChainStoreVersions, got: {err:?}"
    );
    assert!(
        message.contains("--db-chain-automatic-migration") && message.contains("AMARU_DB_CHAIN_AUTOMATIC_MIGRATION"),
        "error should recommend enabling migration on node run, got: {message}"
    );
}

#[test]
fn raises_an_error_when_creating_a_database_given_directory_is_non_empty() {
    let tempdir = tempfile::tempdir().unwrap();
    let path = tempdir.path();
    let basedir = init_dir(path);

    fs::write(basedir.join("some_file.txt"), b"some data").unwrap();
    let result = RocksDBStore::create(RocksDbConfig::new(basedir));

    match result {
        Err(StoreError::OpenError { error: _ }) => {
            // expected
        }
        Err(e) => panic!("Expected OpenError, got: {:?}", e),
        _other => panic!("Expected failure to create DB but it succeeded"),
    };
}

#[test]
fn creates_a_database_with_current_version_given_directory_is_empty() {
    let tempdir = tempfile::tempdir().unwrap();
    let path = tempdir.path();
    let basedir = init_dir(path);

    let store = RocksDBStore::create(RocksDbConfig::new(basedir)).expect("should create DB successfully");
    let version = get_version(&store).expect("should read version successfully");

    assert_eq!(version, CHAIN_DB_VERSION);
}

#[test]
fn open_and_migrate_creates_current_version_given_directory_is_empty() {
    let tempdir = tempfile::tempdir().unwrap();
    let basedir = init_dir(tempdir.path());
    let config = RocksDbConfig::new(basedir);

    let store = RocksDBStore::open_and_migrate(&config).expect("should create DB successfully");
    let version = get_version(&store).expect("should read version successfully");

    assert_eq!(version, CHAIN_DB_VERSION);
}

#[test]
fn open_and_migrate_creates_current_version_given_directory_is_absent() {
    let tempdir = tempfile::tempdir().unwrap();
    let basedir = tempdir.path().join("new-chain-db");
    let config = RocksDbConfig::new(basedir);

    let store = RocksDBStore::open_and_migrate(&config).expect("should create DB successfully");
    let version = get_version(&store).expect("should read version successfully");

    assert_eq!(version, CHAIN_DB_VERSION);
}

#[cfg(not(target_os = "windows"))]
#[test]
fn can_convert_v0_sample_db_to_v1() {
    let tempdir = tempfile::tempdir().unwrap();
    let target = tempdir.path();
    let config = RocksDbConfig::new(target.to_path_buf());
    let source = PathBuf::from("sample-chain-db/v0");

    copy_recursively(source, target).unwrap();

    let (basedir, db) = open_db(&config).expect("cannot open sample v0 DB");
    let store = RocksDBStore { db, basedir };
    migrate_to_v1(&store).expect("Migration should succeed");

    let header =
        store.db.get_pinned([&HEADER_PREFIX[..], hex::decode(SAMPLE_HASH).unwrap().as_slice()].concat()).ok().flatten();

    assert!(header.is_some(), "Sample data should be preserved");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn can_convert_v1_sample_db_to_v4() {
    use std::str::FromStr;

    let tempdir = tempfile::tempdir().unwrap();
    let target = tempdir.path();
    let config = RocksDbConfig::new(target.to_path_buf());
    let source = PathBuf::from("sample-chain-db/v1");

    copy_recursively(source, target).unwrap();

    let (basedir, db) = open_db(&config).expect("cannot open sample v1 DB");
    let store = RocksDBStore { db, basedir };

    assert_eq!(get_version(&store).unwrap(), 1, "sample DB should be v1");
    migrate_to_v2(&store).expect("Migration to v2 should succeed");
    assert_eq!(get_version(&store).unwrap(), 2, "sample DB should be v2");
    migrate_to_v3(&store).expect("Migration to v3 should succeed");
    assert_eq!(get_version(&store).unwrap(), 3, "sample DB should be v3");
    let best = store.db.get(BEST_CHAIN_PREFIX).unwrap().expect("v3 best chain");
    let anchor = store.db.get(ANCHOR_PREFIX).unwrap().expect("v3 anchor");
    assert_eq!(best.len(), HEADER, "v3 best chain is a 32-byte header hash");
    assert_eq!(best, anchor, "v3 resets best chain to the anchor hash");
    migrate_to_v4(&store).expect("Migration to v4 should succeed");
    assert_eq!(get_version(&store).unwrap(), 4, "sample DB should be v4");

    let chain_key = [&CHAIN_PREFIX[..], &5u64.to_be_bytes()[..]].concat();
    let stored = store.db.get(chain_key).unwrap().expect("sample chain entry at slot 5");
    let stored_hash = HeaderHash::try_from(&stored[..]).unwrap();
    assert_eq!(stored_hash, HeaderHash::from_str(SAMPLE_HASH).unwrap(), "Sample data should be preserved");
}

#[test]
fn migrate_to_v3_writes_best_chain_as_header_hash() {
    let tempdir = tempfile::tempdir().unwrap();
    let store = initialise_test_rw_store(tempdir.path());

    let anchor = make_header(1, 10, None);
    let tip = make_header(2, 20, Some(anchor.hash()));
    store.store_header(&anchor).unwrap();
    store.store_header(&tip).unwrap();

    // Shape a v2 database: tip, anchor, and chain index are raw 32-byte hashes.
    store.db.put(BEST_CHAIN_PREFIX, tip.hash().as_ref()).unwrap();
    store.db.put(ANCHOR_PREFIX, anchor.hash().as_ref()).unwrap();
    store.db.put([&CHAIN_PREFIX[..], &10u64.to_be_bytes()[..]].concat(), anchor.hash().as_ref()).unwrap();
    store.db.put([&CHAIN_PREFIX[..], &20u64.to_be_bytes()[..]].concat(), tip.hash().as_ref()).unwrap();
    set_version(&store, 2).unwrap();

    migrate_to_v3(&store).unwrap();

    assert_eq!(get_version(&store).unwrap(), 3);

    let best = store.db.get(BEST_CHAIN_PREFIX).unwrap().unwrap();
    assert_eq!(best.len(), HEADER, "v3 best chain must be a 32-byte header hash");
    assert_eq!(HeaderHash::try_from(&best[..]).unwrap(), anchor.hash());

    let stored_anchor = store.db.get(ANCHOR_PREFIX).unwrap().unwrap();
    assert_eq!(stored_anchor.len(), HEADER);
    assert_eq!(HeaderHash::try_from(&stored_anchor[..]).unwrap(), anchor.hash());

    let validity = store.db.get([&HEADER_PREFIX[..], &anchor.hash()[..], &[0]].concat()).unwrap();
    assert_eq!(validity.as_deref(), Some([1u8].as_slice()), "v3 marks the new tip valid");

    let chain_tip = store.db.get([&CHAIN_PREFIX[..], &20u64.to_be_bytes()[..]].concat()).unwrap().unwrap();
    assert_eq!(chain_tip.len(), HEADER, "v3 must not rewrite the chain index as a Point");
}

#[test]
fn migrate_to_v4_backfills_opcert_entries_from_stored_headers() {
    let tempdir = tempfile::tempdir().unwrap();
    let store = initialise_test_rw_store(tempdir.path());

    let header1 = make_header_with_op_cert_seq(1, 10, None, 1);
    let header2 = make_header_with_op_cert_seq(2, 20, Some(header1.hash()), 2);
    store.store_header(&header1).unwrap();
    store.store_header(&header2).unwrap();

    // shape the DB like a v3 store: no opcert entries, version 3
    for header in [&header1, &header2] {
        store.db.delete(opcert_key(header)).unwrap();
    }
    set_version(&store, 3).unwrap();
    assert_eq!(store.load_opcert_sequence_numbers().count(), 0);

    migrate_to_v4(&store).unwrap();

    assert_eq!(get_version(&store).unwrap(), 4);
    let entries: Vec<_> = store.load_opcert_sequence_numbers().collect();
    assert_eq!(entries.len(), 2);
    assert!(entries.contains(&(header1.pool_id(), Slot::from(10), header1.hash(), 1)));
    assert!(entries.contains(&(header2.pool_id(), Slot::from(20), header2.hash(), 2)));
}

#[test]
fn migrate_to_v5_requires_rebootstrap_from_snapshot() {
    let tempdir = tempfile::tempdir().unwrap();
    let store = initialise_test_rw_store(tempdir.path());
    set_version(&store, 4).unwrap();

    let err = migrate_db(&store).expect_err("migration to v5 must fail");
    let StoreError::OpenError { error } = err else {
        panic!("expected OpenError, got: {err:?}");
    };
    assert!(error.contains("cannot be migrated to version 5"), "unexpected message: {error}");
    assert!(error.contains("amaru node rm --wipe-all-dbs"), "missing rm command: {error}");
    assert!(error.contains("amaru node bootstrap"), "missing bootstrap command: {error}");
    assert_eq!(get_version(&store).unwrap(), 4, "failed migration must not bump the version");
}

#[test]
fn migrate_to_v6_rewrites_legacy_hash_encodings() {
    let tempdir = tempfile::tempdir().unwrap();
    let store = initialise_test_rw_store(tempdir.path());

    let h0 = make_header(1, 10, None);
    let h1 = make_header(2, 20, Some(h0.hash()));
    store.store_header(&h0).unwrap();
    store.store_header(&h1).unwrap();

    store.db.put(BEST_CHAIN_PREFIX, h1.hash().as_ref()).unwrap();
    store.db.put(ANCHOR_PREFIX, h0.hash().as_ref()).unwrap();
    store.db.put([&CHAIN_PREFIX[..], &10u64.to_be_bytes()[..]].concat(), h0.hash().as_ref()).unwrap();
    store.db.put([&CHAIN_PREFIX[..], &20u64.to_be_bytes()[..]].concat(), h1.hash().as_ref()).unwrap();
    set_version(&store, 5).unwrap();

    migrate_to_v6(&store).unwrap();

    assert_eq!(get_version(&store).unwrap(), 6);
    assert_eq!(store.get_best_chain_tip(), h1.point());
    assert_eq!(store.get_anchor_point(), h0.point());
    assert!(store.is_on_best_chain(h0.point().into()));
    assert!(store.is_on_best_chain(h1.point().into()));
    assert_eq!(store.next_best_chain(&h0.point()), Some(h1.point()));

    let best_raw = store.db.get(BEST_CHAIN_PREFIX).unwrap().unwrap();
    assert_ne!(best_raw.len(), HEADER, "best tip must be stored as NetworkTip CBOR");
    let chain_raw = store.db.get([&CHAIN_PREFIX[..], &20u64.to_be_bytes()[..]].concat()).unwrap().unwrap();
    assert_ne!(chain_raw.len(), HEADER, "chain entries must be stored as NetworkTip CBOR");
}

#[test]
fn migrate_to_v6_is_idempotent_for_point_encodings() {
    let tempdir = tempfile::tempdir().unwrap();
    let store = initialise_test_rw_store(tempdir.path());
    let header = make_header(1, 10, None);
    store.store_header(&header).unwrap();
    store.set_anchor_point(&header.point()).unwrap();
    store.roll_forward_chain(&header.point()).unwrap();
    set_version(&store, 5).unwrap();

    migrate_to_v6(&store).unwrap();
    migrate_to_v6(&store).unwrap();

    assert_eq!(get_version(&store).unwrap(), 6);
    assert_eq!(store.get_anchor_point(), header.point());
    assert_eq!(store.get_best_chain_tip(), header.point());
    assert!(store.is_on_best_chain(header.point().into()));
}

#[test]
fn migrate_to_v6_fails_when_header_is_missing() {
    let tempdir = tempfile::tempdir().unwrap();
    let store = initialise_test_rw_store(tempdir.path());
    let hash = run_strategy(any::<HeaderHash>());
    store.db.put(BEST_CHAIN_PREFIX, hash.as_ref()).unwrap();
    set_version(&store, 5).unwrap();

    let err = migrate_to_v6(&store).expect_err("missing header must fail the rewrite");
    assert!(matches!(err, StoreError::ReadError { .. }), "expected ReadError, got: {err:?}");
    assert_eq!(get_version(&store).unwrap(), 5, "failed migration must not bump the version");
}

#[test]
fn migrate_db_fails_given_directory_does_not_exist() {
    let tempdir = tempfile::tempdir().unwrap();
    let target = tempdir.path();

    let result = migrate_db_path(target);

    match result {
        Err(StoreError::OpenError { error: _ }) => {
            // expected
        }
        Err(e) => panic!("Expected OpenError, got: {:?}", e),
        _other => panic!("Expected failure to migrate DB but it succeeded"),
    }
}

#[cfg(not(target_os = "windows"))]
#[test]
fn open_and_migrate_fails_on_existing_db_that_cannot_reach_v5() {
    let tempdir = tempfile::tempdir().unwrap();
    let target = tempdir.path();
    let config = RocksDbConfig::new(target.to_path_buf());
    let source = PathBuf::from("sample-chain-db/v0");

    copy_recursively(source, target).unwrap();

    let Err(err) = RocksDBStore::open_and_migrate(&config) else {
        panic!("migration to v5 must fail");
    };
    let StoreError::OpenError { error } = err else {
        panic!("expected OpenError, got: {err:?}");
    };
    assert!(error.contains("cannot be migrated to version 5"), "unexpected message: {error}");
}

#[test]
fn iterator_over_chain() {
    let tempdir = tempfile::tempdir().unwrap();
    let target = tempdir.path();
    let config = RocksDbConfig::new(target.to_path_buf());
    let (_, db) = open_or_create_db(&config).expect("should open DB successfully");

    // populate DB
    for slot in 1..10 {
        let prefix = [&CHAIN_PREFIX[..], &(slot as u64).to_be_bytes()[..]].concat();
        let header_hash = run_strategy(any::<HeaderHash>());
        db.put(&prefix, header_hash).expect("should put data successfully");
    }
    // iterate over chain from 4 to 8
    let slot4 = 4u64.to_be_bytes();
    let slot6 = 6u64.to_be_bytes();
    let slot7 = 7u64.to_be_bytes();
    let slot8 = 8u64.to_be_bytes();
    let slot9 = 9u64.to_be_bytes();
    let slot10 = 10u64.to_be_bytes();
    let prefix = [&CHAIN_PREFIX[..], &slot4].concat();

    let mut readopts = ReadOptions::default();
    readopts.set_iterate_upper_bound([&CHAIN_PREFIX[..], &slot10[..]].concat());
    let mut iter = db.iterator_opt(IteratorMode::From(&prefix, Direction::Forward), readopts);
    let mut count = 0;
    while let Some(Ok((_, v))) = iter.next()
        && count < 3
    {
        let _header_hash: HeaderHash = Hash::try_from(v.as_ref()).unwrap();
        count += 1;
    }

    // we can delete keys the iterator has seen and not seen
    db.delete([&CHAIN_PREFIX[..], &slot6].concat()).expect("should delete data successfully");
    db.delete([&CHAIN_PREFIX[..], &slot7].concat()).expect("should delete data successfully");

    // iterator continues from where it left off, skipping deleted keys
    assert_eq!(*(iter.next().unwrap().unwrap().0), [&CHAIN_PREFIX[..], &slot8].concat());
    assert_eq!(*(iter.next().unwrap().unwrap().0), [&CHAIN_PREFIX[..], &slot9].concat());
}

/// The points of a range are read along the best chain up to the anchor, then by walking back from the end point.
/// This table covers the ranges that start or end on the best chain, or on a fork that leaves the best chain
/// before, at, or after the anchor.
///
/// ```text
///  slot    10   20   30   40   50   60   70
///  best    b0 - b1 - b2 - b3 - b4 - b5 - b6      anchor: b3
///                 \         \    \
///                  \         \    x1 - x2
///                   \         fa1 - fa2
///                    fb1 - fb2 - fb3 - fb4
///                    25    55    58    59
/// ```
mod block_points_in_range {
    use std::collections::BTreeMap;

    use super::*;

    /// A row of the table: what the range is about, its two ends, and the names of the points that are expected.
    type Row = (&'static str, &'static str, &'static str, &'static [&'static str]);

    #[rustfmt::skip]
    const ROWS: &[Row] = &[
        // On the best chain
        ("a single point before the anchor",              "b0", "b0", &["b0"]),
        ("the anchor alone",                              "b3", "b3", &["b3"]),
        ("a single point after the anchor",               "b6", "b6", &["b6"]),
        ("up to the anchor",                              "b1", "b3", &["b1", "b2", "b3"]),
        ("across the anchor",                             "b2", "b5", &["b2", "b3", "b4", "b5"]),
        ("after the anchor",                              "b4", "b6", &["b4", "b5", "b6"]),
        ("the whole chain",                               "b0", "b6", &["b0", "b1", "b2", "b3", "b4", "b5", "b6"]),
        ("from after to",                                 "b4", "b2", &[]),
        // A fork that leaves the best chain at the anchor
        ("from the anchor to the tip of the fork",        "b3", "fa2", &["b3", "fa1", "fa2"]),
        ("from before the anchor to the tip of the fork", "b2", "fa2", &["b2", "b3", "fa1", "fa2"]),
        ("from the start of the chain to the fork",       "b0", "fa1", &["b0", "b1", "b2", "b3", "fa1"]),
        ("inside the fork",                               "fa1", "fa2", &["fa1", "fa2"]),
        ("the tip of the fork alone",                     "fa2", "fa2", &["fa2"]),
        ("from the best chain after the anchor to the fork", "b4", "fa2", &[]),
        // A fork that leaves the best chain after the anchor
        ("from the fork point to the tip of the fork",    "b4", "x2", &["b4", "x1", "x2"]),
        ("from the anchor to the tip of the fork",        "b3", "x2", &["b3", "b4", "x1", "x2"]),
        ("inside the fork after the anchor",              "x1", "x2", &["x1", "x2"]),
        ("the tip of the fork alone",                     "x2", "x2", &["x2"]),
        ("from past the fork point to the fork",          "b5", "x2", &[]),
        // A fork that leaves the best chain before the anchor
        ("from the start of the chain to the tip",        "b0", "fb2", &[]),
        ("from the fork point to the tip",                "b1", "fb2", &[]),
        ("from a point past the fork point to the tip",   "b2", "fb2", &[]),
        ("from before the anchor on the fork to its tip", "fb1", "fb2", &[]),
        ("to a point before the anchor on the fork",      "b0", "fb1", &[]),
        ("a point before the anchor on the fork alone",   "fb1", "fb1", &[]),
        ("a point after the anchor on the fork alone",    "fb2", "fb2", &[]),
        ("the tip of the fork alone",                     "fb4", "fb4", &[]),
        ("the end of the fork, past its first point after the anchor", "fb3", "fb4", &[]),
        ("the whole fork after the anchor",               "fb2", "fb4", &[]),
        // Headers that are not stored
        ("an unknown end point",                          "b0", "unknown", &[]),
        ("an unknown starting point",                     "unknown", "b2", &[]),
    ];

    #[test]
    fn get_points_in_a_range() {
        with_db(|store| {
            let blocks = range_blocks();
            for (name, block) in &blocks {
                if *name != "unknown" {
                    store.store_block(&block.header.hash(), &block.raw).unwrap();
                    store.store_header(&block.header).unwrap();
                }
            }
            for name in ["b0", "b1", "b2", "b3", "b4", "b5", "b6"] {
                store.roll_forward_chain(&blocks[name].header.point()).unwrap();
            }
            store.set_anchor_point(&blocks["b3"].header.point()).unwrap();

            for (description, from, to, expected) in ROWS {
                let expected: Vec<Point> = expected.iter().map(|name| blocks[name].header.point()).collect();
                let actual = points_in_range(&store, &blocks[from].header, &blocks[to].header);
                assert_eq!(actual, expected, "{description}: {from} -> {to}");
            }
        });
    }

    /// The blocks of the diagram above, by name. The block named `unknown` must not be stored.
    fn range_blocks() -> BTreeMap<&'static str, EncodedTestBlock> {
        let mut blocks: BTreeMap<&'static str, EncodedTestBlock> = BTreeMap::new();
        let mut add = |name: &'static str, parent: Option<&str>, height: u64, slot: u64| {
            let parent_hash = parent.map(|parent| blocks[parent].header.hash());
            blocks.insert(name, encoded(&make_header(height, slot, parent_hash)));
        };
        add("b0", None, 1, 10);
        add("b1", Some("b0"), 2, 20);
        add("b2", Some("b1"), 3, 30);
        add("b3", Some("b2"), 4, 40);
        add("b4", Some("b3"), 5, 50);
        add("b5", Some("b4"), 6, 60);
        add("b6", Some("b5"), 7, 70);
        add("fb1", Some("b1"), 3, 25);
        add("fb2", Some("fb1"), 4, 55);
        add("fb3", Some("fb2"), 5, 58);
        add("fb4", Some("fb3"), 6, 59);
        add("fa1", Some("b3"), 5, 45);
        add("fa2", Some("fa1"), 6, 65);
        add("x1", Some("b4"), 6, 57);
        add("x2", Some("x1"), 7, 67);
        add("unknown", Some("b6"), 8, 80);
        blocks
    }
}

// HELPERS

#[cfg(not(target_os = "windows"))]
const SAMPLE_HASH: &str = "4b1f95026700f5b3df8432b3f93b023f3cbdf13c85704e0f71b0089e6e81c947";

#[derive(Clone)]
struct ForkedHeaders {
    h0: Header,
    h1: Header,
    h2: Header,
    h3: Header,
    h2a: Header,
    h3a: Header,
}

impl Display for ForkedHeaders {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(f, "h0 {}.{:.6}", self.h0.slot(), self.h0.hash().to_string())?;
        write!(f, " -> h1: {}.{:.6}", self.h1.slot(), self.h1.hash().to_string())?;
        write!(f, " -> h2:  {}.{:.6}", self.h2.slot(), self.h2.hash().to_string())?;
        writeln!(f, "  -> h3:  {}.{:.6}", self.h3.slot(), self.h3.hash().to_string())?;
        write!(f, "                            -> h2a: {}.{:.6}", self.h2a.slot(), self.h2a.hash().to_string())?;
        write!(f, " -> h3a: {}.{:.6}", self.h3a.slot(), self.h3a.hash().to_string())?;
        Ok(())
    }
}

impl ForkedHeaders {
    fn main(&self) -> [&Header; 4] {
        [&self.h0, &self.h1, &self.h2, &self.h3]
    }

    fn all(&self) -> [&Header; 6] {
        [&self.h0, &self.h1, &self.h2, &self.h3, &self.h2a, &self.h3a]
    }
}

#[derive(Clone)]
struct ForkedChain {
    h0: EncodedTestBlock,
    h1: EncodedTestBlock,
    h2: EncodedTestBlock,
    h3: EncodedTestBlock,
    h2a: EncodedTestBlock,
    h3a: EncodedTestBlock,
}

impl ForkedChain {
    fn headers(&self) -> ForkedHeaders {
        ForkedHeaders {
            h0: self.h0.header.clone(),
            h1: self.h1.header.clone(),
            h2: self.h2.header.clone(),
            h3: self.h3.header.clone(),
            h2a: self.h2a.header.clone(),
            h3a: self.h3a.header.clone(),
        }
    }

    fn all(&self) -> [&EncodedTestBlock; 6] {
        [&self.h0, &self.h1, &self.h2, &self.h3, &self.h2a, &self.h3a]
    }
}

fn encoded(seed: &Header) -> EncodedTestBlock {
    EncodedTestBlock::from_seed(seed, &EraHistory::default())
}

/// h0 -> h1 -> h2 -> h3
///          -> h2a -> h3a
fn make_forked_chain() -> ForkedChain {
    let h0 = encoded(&make_header(1, 1, None));
    let h1 = encoded(&make_header(2, 2, Some(h0.header.hash())));
    let h2 = encoded(&make_header(3, 3, Some(h1.header.hash())));
    let h3 = encoded(&make_header(4, 4, Some(h2.header.hash())));
    let h2a = encoded(&make_header(3, 10, Some(h1.header.hash())));
    let h3a = encoded(&make_header(4, 11, Some(h2a.header.hash())));
    ForkedChain { h0, h1, h2, h3, h2a, h3a }
}

fn make_forked_headers() -> ForkedHeaders {
    make_forked_chain().headers()
}

fn make_linear_blocks(len: usize) -> Vec<EncodedTestBlock> {
    let mut parent = None;
    let mut blocks = Vec::with_capacity(len);
    for i in 0..len {
        let block = encoded(&make_header((i + 1) as u64, (i + 1) as u64, parent));
        parent = Some(block.header.hash());
        blocks.push(block);
    }
    blocks
}

fn make_linear_headers(len: usize) -> Vec<Header> {
    make_linear_blocks(len).into_iter().map(|block| block.header).collect()
}

fn append_best_chain<'a>(store: Arc<dyn ChainStore>, headers: impl IntoIterator<Item = &'a Header>) {
    for header in headers {
        store.store_header(header).unwrap();
        store.roll_forward_chain(&header.point()).unwrap();
    }
}

fn populate_blocks(store: Arc<dyn ChainStore>) -> Vec<EncodedTestBlock> {
    let chain = make_encoded_chain(run_strategy(any_headers_chain(10)), &EraHistory::default());

    store.set_anchor_point(&chain[0].header.point()).expect("should set anchor hash successfully");

    for block in chain.iter() {
        store.roll_forward_chain(&block.header.point()).expect("should roll forward successfully");
        store.store_header(&block.header).expect("should store header successfully");
    }
    chain
}

fn populate_db(store: Arc<dyn ChainStore>) -> Vec<Header> {
    populate_blocks(store).into_iter().map(|block| block.header).collect()
}

pub fn initialise_test_rw_store(path: &Path) -> RocksDBStore {
    let basedir = init_dir(path);
    let config = RocksDbConfig::new(basedir);

    RocksDBStore::create(config).expect("fail to initialise RocksDB")
}

pub fn initialise_test_ro_store(path: &Path) -> Result<RocksDBStore<DB>, StoreError> {
    let basedir = init_dir(path);
    RocksDBStore::open_for_readonly(&RocksDbConfig::new(basedir))
}

fn init_dir(path: &Path) -> PathBuf {
    let basedir = path.join("rocksdb_chain_store");
    use std::fs::create_dir_all;
    create_dir_all(&basedir).expect("fail to create test dir");
    basedir
}

fn with_db(f: impl Fn(Arc<dyn FullChainStore>)) {
    // try first with in-memory store
    let in_memory_store: Arc<dyn FullChainStore> = Arc::new(InMemoryChainStore::new());
    run_against("in-memory", &f, in_memory_store);

    // then with rocksdb store
    let tempdir = tempfile::tempdir().unwrap();
    let rw_store: Arc<dyn FullChainStore> = Arc::new(initialise_test_rw_store(tempdir.path()));
    run_against("rocksdb", &f, rw_store);
}

fn with_read_db(
    setup: impl Fn(Arc<dyn ChainStore>),
    assert: impl Fn(Arc<dyn FullChainStore>, &dyn BaseReadChainStore),
) {
    let in_memory_store: Arc<dyn FullChainStore> = Arc::new(InMemoryChainStore::new());
    // Initialize the store and take a snapshot
    setup(in_memory_store.clone());
    let snapshot = in_memory_store.snapshot();
    // check assertions against the in-memory snapshot
    assert(in_memory_store.clone(), snapshot.as_ref());

    let tempdir = tempfile::tempdir().unwrap();
    let rw_store: Arc<dyn FullChainStore> = Arc::new(initialise_test_rw_store(tempdir.path()));
    // Initialize the store and take a snapshot
    setup(rw_store.clone());
    let snapshot = rw_store.snapshot();
    // check assertions against the RocksDB snapshot
    assert(rw_store.clone(), snapshot.as_ref());
}

fn with_db_path(f: impl Fn((Arc<dyn ChainStore>, &Path))) {
    let tempdir = tempfile::tempdir().unwrap();
    let rw_store: Arc<dyn ChainStore> = Arc::new(initialise_test_rw_store(tempdir.path()));
    f((rw_store, tempdir.path()));
}

fn run_against(label: &str, f: impl Fn(Arc<dyn FullChainStore>), store: Arc<dyn FullChainStore>) {
    if let Err(panic) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(store))) {
        let message = panic
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| panic.downcast_ref::<&str>().copied())
            .unwrap_or("<non-string panic>");
        panic!("\n[{label} store]\n\n{message}");
    }
}

fn sort_entries(mut v: Vec<(HeaderHash, Vec<HeaderHash>)>) -> Vec<(HeaderHash, Vec<HeaderHash>)> {
    v.sort_by_key(|(k, _)| *k);
    for (_, children) in &mut v {
        children.sort();
    }
    v
}

// from https://nick.groenen.me/notes/recursively-copy-files-in-rust/
// NOTE: the stored database is only valid for Unix (Linux/MacOS) systems, so
// any test relying on it should be guarded for not running on windows
pub fn copy_recursively(source: impl AsRef<Path>, destination: impl AsRef<Path>) -> io::Result<()> {
    fs::create_dir_all(&destination)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let filetype = entry.file_type()?;
        if filetype.is_dir() {
            copy_recursively(entry.path(), destination.as_ref().join(entry.file_name()))?;
        } else {
            fs::copy(entry.path(), destination.as_ref().join(entry.file_name()))?;
        }
    }
    Ok(())
}

fn points_in_range(store: &Arc<dyn FullChainStore>, from: &Header, through: &Header) -> Vec<Point> {
    store
        .get_block_points_in_range_and_anchor(&from.point(), &through.point())
        .1
        .collect::<Result<Vec<_>, _>>()
        .unwrap()
}
