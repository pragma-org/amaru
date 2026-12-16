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
    machine::{CostModel, ExBudget, MachineVersion},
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

    // UnConstrData / UnListData + HeadList / UnMapData + HeadList + FstPair must NOT materialize
    // unrelated elements as container size grows from 8 to 512.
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
