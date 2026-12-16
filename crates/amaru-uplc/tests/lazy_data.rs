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

//! Regression tests for O(1) host-arena allocation on lazy `PlutusData` builtins.
//!
//! Conformance tests only check the evaluated term and Plutus `ExBudget`, which remain identical
//! even if the runtime regresses to eager `O(n)` copying in the host arena. These tests compare
//! `Arena::used_bytes()` during evaluation of small (`8`) vs. large (`512`) containers and assert
//! that wrapping a list into `Data` or inspecting only the outer shape allocates the exact same
//! number of bytes regardless of container length.

#![expect(clippy::unwrap_used)]

use amaru_kernel::{PlutusVersion, protocol_version::PROTOCOL_VERSION_11};
use amaru_uplc::{
    arena::Arena,
    binder::DeBruijn,
    constant::Constant,
    data::PlutusData,
    machine::{CostModel, ExBudget, MachineVersion},
    program::Program,
    term::Term,
    typ::Type,
};

const SMALL: usize = 8;
const LARGE: usize = 512;

/// `ConstrData`, `ListData`, and `MapData` must reuse the input constant list spine in O(1)
/// instead of allocating a fresh `O(n)` slice in the arena.
#[test]
fn wrapping_data_allocates_independently_of_container_size() {
    assert_constant_allocation("constrData", constr_data_term::<SMALL>, constr_data_term::<LARGE>);
    assert_constant_allocation("listData", list_data_term::<SMALL>, list_data_term::<LARGE>);
    assert_constant_allocation("mapData", map_data_term::<SMALL>, map_data_term::<LARGE>);
}

/// `UnConstrData`, `UnListData` + `HeadList`, and `UnMapData` + `HeadList` + `FstPair` must expose
/// lazy wrapper views without eagerly materializing unrelated tail elements.
#[test]
fn partial_inspection_allocates_independently_of_container_size() {
    assert_constant_allocation("unConstrData", un_constr_data_term::<SMALL>, un_constr_data_term::<LARGE>);
    assert_constant_allocation("unListData + headList", un_list_head_term::<SMALL>, un_list_head_term::<LARGE>);
    assert_constant_allocation(
        "unMapData + headList + fstPair",
        un_map_first_key_term::<SMALL>,
        un_map_first_key_term::<LARGE>,
    );
}

// -------------------------------------------------------------------------------------------------
// Evaluation & assertion helpers
// -------------------------------------------------------------------------------------------------

/// Evaluates `small` and `large` independently and asserts that both allocate the exact same
/// number of arena bytes during CEK evaluation (excluding input term construction).
fn assert_constant_allocation(
    label: &str,
    small: impl for<'a> FnOnce(&'a Arena) -> &'a Term<'a, DeBruijn>,
    large: impl for<'a> FnOnce(&'a Arena) -> &'a Term<'a, DeBruijn>,
) {
    let small_bytes = eval_used_bytes_delta(small);
    let large_bytes = eval_used_bytes_delta(large);
    assert_eq!(
        small_bytes, large_bytes,
        "{label} allocation grew with container size ({SMALL} elements: {small_bytes} B, {LARGE} elements: {large_bytes} B)"
    );
}

/// Builds a program in a fresh arena, snapshots `arena.used_bytes()` *after* input construction,
/// evaluates under the V3 / PV11 cost model, and returns the net bytes allocated during evaluation.
fn eval_used_bytes_delta(build: impl for<'a> FnOnce(&'a Arena) -> &'a Term<'a, DeBruijn>) -> usize {
    let arena = Arena::new();
    let term = build(&arena);
    let program = Program::new(&arena, MachineVersion::V1_1_0, term);
    let before = arena.used_bytes();
    let result =
        program.eval(&arena, CostModel::default_for(PlutusVersion::V3, PROTOCOL_VERSION_11), ExBudget::default());
    assert!(result.is_success(), "unexpected evaluation failure: {:?}", result.error());
    arena.used_bytes().saturating_sub(before)
}

// -------------------------------------------------------------------------------------------------
// UPLC program builders
// -------------------------------------------------------------------------------------------------

/// `[(builtin constrData) (con integer 0) (con (list data) [I 0, ..., I (N-1)])]`
fn constr_data_term<'a, const N: usize>(arena: &'a Arena) -> &'a Term<'a, DeBruijn> {
    Term::constr_data(arena)
        .apply(arena, Term::integer_from(arena, 0))
        .apply(arena, Term::constant(arena, data_list_constant::<N>(arena)))
}

/// `[(builtin listData) (con (list data) [I 0, ..., I (N-1)])]`
fn list_data_term<'a, const N: usize>(arena: &'a Arena) -> &'a Term<'a, DeBruijn> {
    Term::list_data(arena).apply(arena, Term::constant(arena, data_list_constant::<N>(arena)))
}

/// `[(builtin mapData) (con (list (pair data data)) [(I 0, I 0), ..., (I (N-1), I (10*(N-1)))])]`
fn map_data_term<'a, const N: usize>(arena: &'a Arena) -> &'a Term<'a, DeBruijn> {
    Term::map_data(arena).apply(arena, Term::constant(arena, data_pair_list_constant::<N>(arena)))
}

/// `[(builtin unConstrData) (con data (Constr 3 [I 0, ..., I (N-1)]))]`
fn un_constr_data_term<'a, const N: usize>(arena: &'a Arena) -> &'a Term<'a, DeBruijn> {
    Term::un_constr_data(arena).apply(arena, Term::data(arena, cbor_constr::<N>(arena, 3)))
}

/// `[(force (builtin headList)) [(builtin unListData) (con data (List [I 0, ..., I (N-1)]))]]`
fn un_list_head_term<'a, const N: usize>(arena: &'a Arena) -> &'a Term<'a, DeBruijn> {
    let unwrapped = Term::un_list_data(arena).apply(arena, Term::data(arena, cbor_list::<N>(arena)));
    Term::head_list(arena).force(arena).apply(arena, unwrapped)
}

/// `[(force (force (builtin fstPair))) [(force (builtin headList)) [(builtin unMapData) (con data (Map [...]))]]]`
fn un_map_first_key_term<'a, const N: usize>(arena: &'a Arena) -> &'a Term<'a, DeBruijn> {
    let unwrapped = Term::un_map_data(arena).apply(arena, Term::data(arena, cbor_map::<N>(arena)));
    let head = Term::head_list(arena).force(arena).apply(arena, unwrapped);
    Term::fst_pair(arena).force(arena).force(arena).apply(arena, head)
}

// -------------------------------------------------------------------------------------------------
// Input data fixtures
// -------------------------------------------------------------------------------------------------

/// Builds a `Constr(tag, [I 0, ..., I (N-1)])` in a scratch arena and decodes it from CBOR into
/// `arena` so the resulting `PlutusData` matches the arena layout produced by on-chain decoding.
fn cbor_constr<'a, const N: usize>(arena: &'a Arena, tag: u64) -> &'a PlutusData<'a> {
    let scratch = Arena::new();
    let fields: [&PlutusData<'_>; N] = std::array::from_fn(|i| PlutusData::integer_from(&scratch, i as i128));
    let data = PlutusData::constr(&scratch, tag, scratch.alloc(fields).as_slice());
    let cbor = minicbor::to_vec(data).unwrap();
    PlutusData::from_cbor(arena, &cbor).unwrap()
}

/// Builds a CBOR-decoded `List([I 0, ..., I (N-1)])` in `arena`.
fn cbor_list<'a, const N: usize>(arena: &'a Arena) -> &'a PlutusData<'a> {
    let scratch = Arena::new();
    let items: [&PlutusData<'_>; N] = std::array::from_fn(|i| PlutusData::integer_from(&scratch, i as i128));
    let data = PlutusData::list(&scratch, scratch.alloc(items).as_slice());
    let cbor = minicbor::to_vec(data).unwrap();
    PlutusData::from_cbor(arena, &cbor).unwrap()
}

/// Builds a CBOR-decoded `Map([(I 0, I 0), ..., (I (N-1), I (10*(N-1)))])` in `arena`.
fn cbor_map<'a, const N: usize>(arena: &'a Arena) -> &'a PlutusData<'a> {
    let scratch = Arena::new();
    let pairs: [(&PlutusData<'_>, &PlutusData<'_>); N] = std::array::from_fn(|i| {
        (PlutusData::integer_from(&scratch, i as i128), PlutusData::integer_from(&scratch, (i * 10) as i128))
    });
    let data = PlutusData::map(&scratch, scratch.alloc(pairs).as_slice());
    let cbor = minicbor::to_vec(data).unwrap();
    PlutusData::from_cbor(arena, &cbor).unwrap()
}

/// Builds a UPLC `(list data)` constant containing `N` integer `Data` values.
fn data_list_constant<'a, const N: usize>(arena: &'a Arena) -> &'a Constant<'a> {
    let items: [&'a Constant<'a>; N] =
        std::array::from_fn(|i| Constant::data(arena, PlutusData::integer_from(arena, i as i128)));
    Constant::proto_list(arena, Type::data(arena), arena.alloc(items).as_slice())
}

/// Builds a UPLC `(list (pair data data))` constant containing `N` `(I i, I (10*i))` pairs.
fn data_pair_list_constant<'a, const N: usize>(arena: &'a Arena) -> &'a Constant<'a> {
    let data_ty = Type::data(arena);
    let pair_ty = Type::pair(arena, data_ty, data_ty);
    let items: [&'a Constant<'a>; N] = std::array::from_fn(|i| {
        Constant::proto_pair(
            arena,
            data_ty,
            data_ty,
            Constant::data(arena, PlutusData::integer_from(arena, i as i128)),
            Constant::data(arena, PlutusData::integer_from(arena, (i * 10) as i128)),
        )
    });
    Constant::proto_list(arena, pair_ty, arena.alloc(items).as_slice())
}
