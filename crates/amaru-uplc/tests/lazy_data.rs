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

#![expect(clippy::unwrap_used)]

use amaru_kernel::{PlutusVersion, protocol_version::PROTOCOL_VERSION_11};
use amaru_uplc::{
    arena::Arena,
    binder::DeBruijn,
    constant::Constant,
    data::PlutusData,
    flat,
    machine::{CostModel, ExBudget, MachineError, MachineVersion},
    program::Program,
    term::Term,
    typ::Type,
};

fn v3_pv11_cost_model() -> CostModel {
    CostModel::default_for(PlutusVersion::V3, PROTOCOL_VERSION_11)
}

fn cbor_constr<'a, const N: usize>(arena: &'a Arena, tag: u64) -> &'a PlutusData<'a> {
    let scratch = Arena::new();
    let fields: [&PlutusData<'_>; N] = std::array::from_fn(|i| PlutusData::integer_from(&scratch, i as i128));
    let data = PlutusData::constr(&scratch, tag, scratch.alloc(fields).as_slice());
    let cbor = minicbor::to_vec(data).unwrap();
    PlutusData::from_cbor(arena, &cbor).unwrap()
}

fn cbor_list<'a, const N: usize>(arena: &'a Arena) -> &'a PlutusData<'a> {
    let scratch = Arena::new();
    let items: [&PlutusData<'_>; N] = std::array::from_fn(|i| PlutusData::integer_from(&scratch, i as i128));
    let data = PlutusData::list(&scratch, scratch.alloc(items).as_slice());
    let cbor = minicbor::to_vec(data).unwrap();
    PlutusData::from_cbor(arena, &cbor).unwrap()
}

fn cbor_map<'a, const N: usize>(arena: &'a Arena) -> &'a PlutusData<'a> {
    let scratch = Arena::new();
    let pairs: [(&PlutusData<'_>, &PlutusData<'_>); N] = std::array::from_fn(|i| {
        (PlutusData::integer_from(&scratch, i as i128), PlutusData::integer_from(&scratch, (i * 10) as i128))
    });
    let data = PlutusData::map(&scratch, scratch.alloc(pairs).as_slice());
    let cbor = minicbor::to_vec(data).unwrap();
    PlutusData::from_cbor(arena, &cbor).unwrap()
}

fn data_list_constant<'a, const N: usize>(arena: &'a Arena) -> &'a Constant<'a> {
    let items: [&'a Constant<'a>; N] =
        std::array::from_fn(|i| Constant::data(arena, PlutusData::integer_from(arena, i as i128)));
    Constant::proto_list(arena, Type::data(arena), arena.alloc(items).as_slice())
}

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

fn eval_used_bytes_delta(build: impl for<'a> FnOnce(&'a Arena) -> &'a Term<'a, DeBruijn>) -> usize {
    let arena = Arena::new();
    let term = build(&arena);
    let program = Program::new(&arena, MachineVersion::V1_1_0, term);
    let before = arena.used_bytes();
    let result = program.eval(&arena, v3_pv11_cost_model(), ExBudget::default());
    assert!(result.is_success(), "unexpected evaluation failure: {:?}", result.error());
    arena.used_bytes().saturating_sub(before)
}

#[test]
fn partial_inspection_and_wrapping_allocates_independently_of_container_size() {
    // ConstrData / ListData / MapData allocation must be identical for 8 vs 512 elements.
    let constr_small = eval_used_bytes_delta(|arena| {
        Term::constr_data(arena)
            .apply(arena, Term::integer_from(arena, 0))
            .apply(arena, Term::constant(arena, data_list_constant::<8>(arena)))
    });
    let constr_large = eval_used_bytes_delta(|arena| {
        Term::constr_data(arena)
            .apply(arena, Term::integer_from(arena, 0))
            .apply(arena, Term::constant(arena, data_list_constant::<512>(arena)))
    });
    assert_eq!(constr_small, constr_large);

    let list_small = eval_used_bytes_delta(|arena| {
        Term::list_data(arena).apply(arena, Term::constant(arena, data_list_constant::<8>(arena)))
    });
    let list_large = eval_used_bytes_delta(|arena| {
        Term::list_data(arena).apply(arena, Term::constant(arena, data_list_constant::<512>(arena)))
    });
    assert_eq!(list_small, list_large);

    let map_small = eval_used_bytes_delta(|arena| {
        Term::map_data(arena).apply(arena, Term::constant(arena, data_pair_list_constant::<8>(arena)))
    });
    let map_large = eval_used_bytes_delta(|arena| {
        Term::map_data(arena).apply(arena, Term::constant(arena, data_pair_list_constant::<512>(arena)))
    });
    assert_eq!(map_small, map_large);

    // UnConstrData + ChooseData / UnListData + NullList + HeadList / UnMapData + HeadList + FstPair
    // must NOT materialize unrelated elements as container size grows from 8 to 512.
    let un_constr_small = eval_used_bytes_delta(|arena| {
        Term::un_constr_data(arena).apply(arena, Term::data(arena, cbor_constr::<8>(arena, 3)))
    });
    let un_constr_large = eval_used_bytes_delta(|arena| {
        Term::un_constr_data(arena).apply(arena, Term::data(arena, cbor_constr::<512>(arena, 3)))
    });
    assert_eq!(un_constr_small, un_constr_large);

    let head_list_small = eval_used_bytes_delta(|arena| {
        let unwrapped = Term::un_list_data(arena).apply(arena, Term::data(arena, cbor_list::<8>(arena)));
        Term::head_list(arena).force(arena).apply(arena, unwrapped)
    });
    let head_list_large = eval_used_bytes_delta(|arena| {
        let unwrapped = Term::un_list_data(arena).apply(arena, Term::data(arena, cbor_list::<512>(arena)));
        Term::head_list(arena).force(arena).apply(arena, unwrapped)
    });
    assert_eq!(head_list_small, head_list_large);

    let head_map_small = eval_used_bytes_delta(|arena| {
        let unwrapped = Term::un_map_data(arena).apply(arena, Term::data(arena, cbor_map::<8>(arena)));
        let head = Term::head_list(arena).force(arena).apply(arena, unwrapped);
        Term::fst_pair(arena).force(arena).force(arena).apply(arena, head)
    });
    let head_map_large = eval_used_bytes_delta(|arena| {
        let unwrapped = Term::un_map_data(arena).apply(arena, Term::data(arena, cbor_map::<512>(arena)));
        let head = Term::head_list(arena).force(arena).apply(arena, unwrapped);
        Term::fst_pair(arena).force(arena).force(arena).apply(arena, head)
    });
    assert_eq!(head_map_small, head_map_large);
}

#[test]
fn cbor_serialization_and_equality_force_lazy_and_consed_data_completely() {
    let arena = Arena::new();

    // Build Constr(7, [I(99), I(1), I(2), I(3)]) via MkCons over TailList(UnListData(cbor_list([0, 1, 2, 3]))).
    let base_list: &Term<'_, DeBruijn> = Term::data(&arena, cbor_list::<4>(&arena));
    let tail_fields =
        Term::tail_list(&arena).force(&arena).apply(&arena, Term::un_list_data(&arena).apply(&arena, base_list));
    let prepended = Term::mk_cons(&arena)
        .force(&arena)
        .apply(&arena, Term::data(&arena, PlutusData::integer_from(&arena, 99)))
        .apply(&arena, tail_fields);
    let lazy_constr = Term::constr_data(&arena).apply(&arena, Term::integer_from(&arena, 7)).apply(&arena, prepended);

    // Expected flat PlutusData with identical structure.
    let expected_fields = arena.alloc([
        PlutusData::integer_from(&arena, 99),
        PlutusData::integer_from(&arena, 1),
        PlutusData::integer_from(&arena, 2),
        PlutusData::integer_from(&arena, 3),
    ]);
    let expected_data = PlutusData::constr(&arena, 7, expected_fields.as_slice());

    // 1. SerialiseData must produce identical CBOR bytes to minicbor::to_vec(expected_data).
    let serialise_prog =
        Program::new(&arena, MachineVersion::V1_1_0, Term::serialise_data(&arena).apply(&arena, lazy_constr));
    let serialised = serialise_prog.eval(&arena, v3_pv11_cost_model(), ExBudget::default()).into_term().unwrap();
    let expected_cbor = minicbor::to_vec(expected_data).unwrap();
    assert_eq!(serialised, Term::byte_string(&arena, arena.alloc(expected_cbor.clone())));
    assert_eq!(PlutusData::from_cbor(&arena, &expected_cbor).unwrap(), expected_data);

    // 2. EqualsData must return true against the flat Constr and false when the last child differs.
    let eq_true = Program::new(
        &arena,
        MachineVersion::V1_1_0,
        Term::equals_data(&arena).apply(&arena, lazy_constr).apply(&arena, Term::data(&arena, expected_data)),
    )
    .eval(&arena, v3_pv11_cost_model(), ExBudget::default())
    .into_term()
    .unwrap();
    assert_eq!(eq_true, Term::bool(&arena, true));

    let different_fields = arena.alloc([
        PlutusData::integer_from(&arena, 99),
        PlutusData::integer_from(&arena, 1),
        PlutusData::integer_from(&arena, 2),
        PlutusData::integer_from(&arena, 4),
    ]);
    let different_data = PlutusData::constr(&arena, 7, different_fields.as_slice());
    let eq_false = Program::new(
        &arena,
        MachineVersion::V1_1_0,
        Term::equals_data(&arena).apply(&arena, lazy_constr).apply(&arena, Term::data(&arena, different_data)),
    )
    .eval(&arena, v3_pv11_cost_model(), ExBudget::default())
    .into_term()
    .unwrap();
    assert_eq!(eq_false, Term::bool(&arena, false));

    // 3. Discharged lazy ConstrData must roundtrip cleanly through Flat encoding/decoding.
    let discharged = Program::new(&arena, MachineVersion::V1_1_0, lazy_constr)
        .eval(&arena, v3_pv11_cost_model(), ExBudget::default())
        .into_term()
        .unwrap();
    let out_prog = Program::new(&arena, MachineVersion::V1_1_0, discharged);
    let encoded_flat = flat::encode(out_prog).unwrap();
    let (decoded_prog, _) =
        flat::decode::<DeBruijn>(&arena, &encoded_flat, PlutusVersion::V3, PROTOCOL_VERSION_11).unwrap();
    assert_eq!(decoded_prog.term, Term::data(&arena, expected_data));
}

#[test]
fn map_pair_order_preserved_across_unmap_drop_mkcons_map_and_cbor() {
    let arena = Arena::new();
    // Base map: [(0, 0), (1, 10), (2, 20), (3, 30)] -> drop 2 -> [(2, 20), (3, 30)] -> prepend (9, 90)
    let base_map = Term::data(&arena, cbor_map::<4>(&arena));
    let dropped = Term::drop_list(&arena)
        .force(&arena)
        .apply(&arena, Term::integer_from(&arena, 2))
        .apply(&arena, Term::un_map_data(&arena).apply(&arena, base_map));
    let new_pair = Term::mk_pair_data(&arena)
        .apply(&arena, Term::data(&arena, PlutusData::integer_from(&arena, 9)))
        .apply(&arena, Term::data(&arena, PlutusData::integer_from(&arena, 90)));
    let consed = Term::mk_cons(&arena).force(&arena).apply(&arena, new_pair).apply(&arena, dropped);
    let rebuilt_map = Term::map_data(&arena).apply(&arena, consed);

    let expected_pairs = arena.alloc([
        (PlutusData::integer_from(&arena, 9), PlutusData::integer_from(&arena, 90)),
        (PlutusData::integer_from(&arena, 2), PlutusData::integer_from(&arena, 20)),
        (PlutusData::integer_from(&arena, 3), PlutusData::integer_from(&arena, 30)),
    ]);
    let expected = PlutusData::map(&arena, expected_pairs.as_slice());

    let serialised =
        Program::new(&arena, MachineVersion::V1_1_0, Term::serialise_data(&arena).apply(&arena, rebuilt_map))
            .eval(&arena, v3_pv11_cost_model(), ExBudget::default())
            .into_term()
            .unwrap();
    let expected_cbor = minicbor::to_vec(expected).unwrap();
    assert_eq!(serialised, Term::byte_string(&arena, arena.alloc(expected_cbor)));

    // Returning the lazy UnMapData list directly must also discharge & Flat-roundtrip cleanly.
    let discharged_list = Program::new(&arena, MachineVersion::V1_1_0, consed)
        .eval(&arena, v3_pv11_cost_model(), ExBudget::default())
        .into_term()
        .unwrap();
    let encoded_flat = flat::encode(Program::new(&arena, MachineVersion::V1_1_0, discharged_list)).unwrap();
    let (decoded, _) = flat::decode::<DeBruijn>(&arena, &encoded_flat, PlutusVersion::V3, PROTOCOL_VERSION_11).unwrap();
    assert_eq!(decoded.term, discharged_list);
}

#[test]
fn equals_data_asymmetric_budget_matches_small_operand_and_handles_deep_nesting() {
    let arena = Arena::new();

    // Build a deeply nested PlutusData list of depth 3,000 without recursion.
    let mut deep = PlutusData::integer_from(&arena, 7);
    for _ in 0..3_000 {
        let single = arena.alloc([deep]);
        deep = PlutusData::list(&arena, single.as_slice());
    }

    let small_a = PlutusData::integer_from(&arena, 1);
    let small_b = PlutusData::integer_from(&arena, 2);

    let small_vs_small = Program::<DeBruijn>::new(
        &arena,
        MachineVersion::V1_1_0,
        Term::equals_data(&arena).apply(&arena, Term::data(&arena, small_a)).apply(&arena, Term::data(&arena, small_b)),
    )
    .eval(&arena, v3_pv11_cost_model(), ExBudget::default());

    let small_vs_deep = Program::<DeBruijn>::new(
        &arena,
        MachineVersion::V1_1_0,
        Term::equals_data(&arena).apply(&arena, Term::data(&arena, small_a)).apply(&arena, Term::data(&arena, deep)),
    )
    .eval(&arena, v3_pv11_cost_model(), ExBudget::default());

    assert_eq!(small_vs_small.info.consumed_budget, small_vs_deep.info.consumed_budget);
    assert_eq!(small_vs_deep.into_term().unwrap(), Term::bool(&arena, false));

    // Comparing the deep structure with itself must also succeed without stack overflow.
    let deep_vs_deep = Program::<DeBruijn>::new(
        &arena,
        MachineVersion::V1_1_0,
        Term::equals_data(&arena).apply(&arena, Term::data(&arena, deep)).apply(&arena, Term::data(&arena, deep)),
    )
    .eval(&arena, v3_pv11_cost_model(), ExBudget::default());
    assert_eq!(deep_vs_deep.into_term().unwrap(), Term::bool(&arena, true));
}

#[test]
fn budget_exhaustion_aborts_data_sizing_early() {
    let arena = Arena::new();
    let large = cbor_list::<2_000>(&arena);
    let tight = ExBudget { mem: 10_000, cpu: 1_000_000 };

    // SerialiseData with tight budget must fail with OutOfExError well before full-tree cost.
    let ser = Program::<DeBruijn>::new(
        &arena,
        MachineVersion::V1_1_0,
        Term::serialise_data(&arena).apply(&arena, Term::data(&arena, large)),
    )
    .eval(&arena, v3_pv11_cost_model(), tight);
    assert!(matches!(ser.error(), Some(MachineError::OutOfExError(_))));
    assert!(ser.info.consumed_budget.cpu < 5_000_000, "expected early abort, got {}", ser.info.consumed_budget.cpu);

    // UnValueData with tight budget must fail with OutOfExError well before full-tree cost.
    let unval = Program::<DeBruijn>::new(
        &arena,
        MachineVersion::V1_1_0,
        Term::un_value_data(&arena).apply(&arena, Term::data(&arena, large)),
    )
    .eval(&arena, v3_pv11_cost_model(), tight);
    assert!(matches!(unval.error(), Some(MachineError::OutOfExError(_))));
    assert!(unval.info.consumed_budget.cpu < 5_000_000, "expected early abort, got {}", unval.info.consumed_budget.cpu);

    // EqualsData(large, large) with tight budget must fail with OutOfExError well before full-tree cost.
    let eq = Program::<DeBruijn>::new(
        &arena,
        MachineVersion::V1_1_0,
        Term::equals_data(&arena).apply(&arena, Term::data(&arena, large)).apply(&arena, Term::data(&arena, large)),
    )
    .eval(&arena, v3_pv11_cost_model(), tight);
    assert!(matches!(eq.error(), Some(MachineError::OutOfExError(_))));
    assert!(eq.info.consumed_budget.cpu < 5_000_000, "expected early abort, got {}", eq.info.consumed_budget.cpu);
}
