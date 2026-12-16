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

#![feature(allocator_api)]

#[cfg(all(not(target_family = "wasm"), not(target_arch = "riscv32")))]
const _: () = amaru_deps::AMARU_DEPS_USED;

pub mod arena;
pub mod arena_pool;
pub mod binder;
pub mod bls;
pub mod builtin;
pub mod constant;
pub mod data;
pub mod flat;
pub(crate) mod integer;
pub mod ledger_value;
pub mod machine;
pub mod program;
pub mod syn;
pub mod term;
pub mod typ;

pub use bumpalo;

#[cfg(test)]
mod tests {
    use amaru_kernel::{
        PlutusVersion,
        protocol_version::{PROTOCOL_VERSION_10, PROTOCOL_VERSION_11},
    };
    use bumpalo::collections::Vec as BumpVec;
    use pretty_assertions::assert_eq;
    use test_case::test_case;

    use super::{
        arena::Arena,
        constant::{Constant, Integer},
        ledger_value::LedgerValue,
        program::Program,
        term::Term,
        typ::Type,
    };
    use crate::{
        binder::DeBruijn,
        builtin::DefaultFunction,
        flat,
        machine::{CostModel, ExBudget, MachineError, MachineVersion, RuntimeError},
        syn::parse_program,
    };

    fn alloc_constants<'a>(
        arena: &'a Arena,
        values: impl IntoIterator<Item = &'a Constant<'a>>,
    ) -> &'a [&'a Constant<'a>] {
        arena.alloc(BumpVec::from_iter_in(values, arena.as_bump()))
    }

    fn integer_list<'a>(arena: &'a Arena, values: &[i128]) -> &'a Term<'a, DeBruijn> {
        let list = Constant::proto_list(
            arena,
            Type::integer(arena),
            alloc_constants(arena, values.iter().copied().map(|value| Constant::integer_from(arena, value))),
        );

        Term::constant(arena, list)
    }

    fn integer_array<'a>(arena: &'a Arena, values: &[i128]) -> &'a Term<'a, DeBruijn> {
        let array = Constant::proto_array(
            arena,
            Type::integer(arena),
            alloc_constants(arena, values.iter().copied().map(|value| Constant::integer_from(arena, value))),
        );

        Term::constant(arena, array)
    }

    fn singleton_value<'a>(arena: &'a Arena) -> &'a LedgerValue<'a> {
        LedgerValue::insert_coin(
            arena,
            arena.alloc([]),
            arena.alloc([0x01]),
            arena.alloc_integer(1.into()),
            LedgerValue::empty(arena),
        )
    }

    fn exp_mod_integer_fixture<'a>(arena: &'a Arena) -> &'a Term<'a, DeBruijn> {
        Term::<DeBruijn>::exp_mod_integer(arena)
            .apply(arena, Term::integer_from(arena, 2))
            .apply(arena, Term::integer_from(arena, 3))
            .apply(arena, Term::integer_from(arena, 5))
    }

    fn singleton_value_fixture<'a>(arena: &'a Arena) -> &'a Term<'a, DeBruijn> {
        let value = Constant::ledger_value(arena, singleton_value(arena));
        Term::constant(arena, value)
    }

    fn empty_value_fixture<'a>(arena: &'a Arena) -> &'a Term<'a, DeBruijn> {
        let value = Constant::ledger_value(arena, LedgerValue::empty(arena));
        Term::constant(arena, value)
    }

    fn singleton_value_data_fixture<'a>(arena: &'a Arena) -> &'a Term<'a, DeBruijn> {
        let data = LedgerValue::value_data(arena, singleton_value(arena)).unwrap();
        Term::data(arena, data)
    }

    fn drop_list_fixture<'a>(arena: &'a Arena) -> &'a Term<'a, DeBruijn> {
        Term::drop_list(arena)
            .force(arena)
            .apply(arena, Term::integer_from(arena, 1))
            .apply(arena, integer_list(arena, &[1, 2]))
    }

    fn length_of_array_fixture<'a>(arena: &'a Arena) -> &'a Term<'a, DeBruijn> {
        Term::length_of_array(arena).force(arena).apply(arena, integer_array(arena, &[1, 2]))
    }

    fn list_to_array_fixture<'a>(arena: &'a Arena) -> &'a Term<'a, DeBruijn> {
        Term::list_to_array(arena).force(arena).apply(arena, integer_list(arena, &[1, 2]))
    }

    fn index_array_fixture<'a>(arena: &'a Arena) -> &'a Term<'a, DeBruijn> {
        Term::index_array(arena)
            .force(arena)
            .apply(arena, integer_array(arena, &[1, 2]))
            .apply(arena, Term::integer_from(arena, 1))
    }

    fn bls12_381_g1_multi_scalar_mul_fixture<'a>(arena: &'a Arena) -> &'a Term<'a, DeBruijn> {
        Term::bls12_381_g1_multi_scalar_mul(arena)
            .apply(arena, Term::var(arena, DeBruijn::zero(arena)))
            .lambda(arena, DeBruijn::zero(arena))
    }

    fn bls12_381_g2_multi_scalar_mul_fixture<'a>(arena: &'a Arena) -> &'a Term<'a, DeBruijn> {
        Term::bls12_381_g2_multi_scalar_mul(arena)
            .apply(arena, Term::var(arena, DeBruijn::zero(arena)))
            .lambda(arena, DeBruijn::zero(arena))
    }

    fn insert_coin_fixture<'a>(arena: &'a Arena) -> &'a Term<'a, DeBruijn> {
        Term::insert_coin(arena)
            .apply(arena, Term::var(arena, DeBruijn::zero(arena)))
            .lambda(arena, DeBruijn::zero(arena))
    }

    fn lookup_coin_fixture<'a>(arena: &'a Arena) -> &'a Term<'a, DeBruijn> {
        Term::lookup_coin(arena)
            .apply(arena, Term::byte_string(arena, arena.alloc([])))
            .apply(arena, Term::byte_string(arena, arena.alloc([0x01])))
            .apply(arena, singleton_value_fixture(arena))
    }

    fn union_value_fixture<'a>(arena: &'a Arena) -> &'a Term<'a, DeBruijn> {
        Term::union_value(arena).apply(arena, singleton_value_fixture(arena)).apply(arena, empty_value_fixture(arena))
    }

    fn value_contains_fixture<'a>(arena: &'a Arena) -> &'a Term<'a, DeBruijn> {
        Term::value_contains(arena)
            .apply(arena, singleton_value_fixture(arena))
            .apply(arena, singleton_value_fixture(arena))
    }

    fn value_data_fixture<'a>(arena: &'a Arena) -> &'a Term<'a, DeBruijn> {
        Term::value_data(arena).apply(arena, singleton_value_fixture(arena))
    }

    fn un_value_data_fixture<'a>(arena: &'a Arena) -> &'a Term<'a, DeBruijn> {
        Term::un_value_data(arena).apply(arena, singleton_value_data_fixture(arena))
    }

    fn scale_value_fixture<'a>(arena: &'a Arena) -> &'a Term<'a, DeBruijn> {
        Term::scale_value(arena).apply(arena, Term::integer_from(arena, 2)).apply(arena, singleton_value_fixture(arena))
    }

    #[test]
    fn add_integer() {
        let arena = Arena::new();

        let version = MachineVersion::V1_1_0;

        let term = Term::add_integer(&arena)
            .apply(&arena, Term::integer_from(&arena, 1))
            .apply(&arena, Term::integer_from(&arena, 3));

        let program = Program::<DeBruijn>::new(&arena, version, term);

        let result = program.eval_default(&arena);

        assert_eq!(result.into_term().unwrap(), Term::integer_from(&arena, 4));
    }

    #[test]
    fn constr_evaluation_allocates_linearly_in_field_count() {
        const FIELDS: usize = 1024;
        const MAX_BYTES_PER_FIELD: usize = 64;

        let arena = Arena::new();

        let fields: &[_] = arena
            .alloc(BumpVec::from_iter_in((0..FIELDS as i128).map(|i| Term::integer_from(&arena, i)), arena.as_bump()));
        let term = Term::constr(&arena, 7, fields);
        let program = Program::<DeBruijn>::new(&arena, MachineVersion::V1_1_0, term);

        let used_before = arena.used_bytes();
        let result = program.eval_default(&arena);
        let used = arena.used_bytes() - used_before;

        assert_eq!(result.info.consumed_budget, ExBudget { mem: 102_600, cpu: 16_400_100 });
        assert_eq!(result.into_term().unwrap(), term);
        assert!(used <= FIELDS * MAX_BYTES_PER_FIELD, "evaluating {FIELDS} fields used {used} bytes of arena");
    }

    #[test]
    fn constr_loop_within_transaction_budget_stays_within_arena_bound() {
        const FIELDS: usize = 1024;
        const ITERATIONS: usize = 157;
        const MAX_ARENA_BYTES: usize = 16 * 1024 * 1024;

        let fields = "(con integer 0) ".repeat(FIELDS);
        let source = format!(
            "(program 1.1.0
              [ (lam f [ [ f f ] (con integer {ITERATIONS}) ])
                (lam f (lam n
                  (force
                    [ [ [ (force (builtin ifThenElse)) [ [ (builtin equalsInteger) n ] (con integer 0) ] ]
                        (delay (con unit ())) ]
                      (delay
                        [ (lam ignored [ [ f f ] [ [ (builtin subtractInteger) n ] (con integer 1) ] ])
                          (constr 0 {fields}) ]) ]))) ])"
        );

        let arena = Arena::new();
        let program = parse_program(&arena, &source, PROTOCOL_VERSION_11).into_result().unwrap();

        let used_before = arena.used_bytes();
        let result = program.eval_version_budget(&arena, PlutusVersion::V3, ExBudget::new(16_500_000, 10_000_000_000));
        let used = arena.used_bytes() - used_before;

        assert!(result.is_unit(), "{result:?}");
        assert_eq!(result.info.consumed_budget, ExBudget::new(16_488_030, 2_674_142_112));
        assert!(used <= MAX_ARENA_BYTES, "{ITERATIONS} evaluations of {FIELDS} fields used {used} bytes of arena");
    }

    #[test]
    fn constr_recursive_first_field_does_not_reserve_unevaluated_fields() {
        const TRAILING_FIELDS: usize = 1023;
        const MAX_ARENA_BYTES: usize = 4 * 1024 * 1024;

        let trailing = "(con unit ()) ".repeat(TRAILING_FIELDS);
        let source = format!(
            "(program 1.1.0
              [ (lam g [ g g ])
                (lam f (constr 0 [ f f ] {trailing})) ])"
        );

        let arena = Arena::new();
        let program = parse_program(&arena, &source, PROTOCOL_VERSION_11).into_result().unwrap();

        let used_before = arena.used_bytes();
        let result = program.eval_version_budget(&arena, PlutusVersion::V3, ExBudget::new(16_500_000, 10_000_000_000));
        let used = arena.used_bytes() - used_before;

        assert!(
            matches!(result.into_term(), Err(MachineError::OutOfExError(_))),
            "expected recursive constr to exhaust execution budget"
        );
        assert!(
            used <= MAX_ARENA_BYTES,
            "recursive constr with {TRAILING_FIELDS} unevaluated fields used {used} bytes of arena"
        );
    }

    #[test]
    fn constr_single_field_evaluates_correctly() {
        let arena = Arena::new();
        let program = parse_program(&arena, "(program 1.1.0 (constr 3 (con integer 42)))", PROTOCOL_VERSION_11)
            .into_result()
            .unwrap();

        let result = program.eval_default(&arena);
        let expected_fields: &[_] = arena.alloc([Term::integer_from(&arena, 42)]);
        assert_eq!(result.into_term().unwrap(), Term::constr(&arena, 3, expected_fields));
    }

    #[test]
    fn verify_ed25519_signature_rejects_identity_key_and_signature() {
        let arena = Arena::new();

        let mut public_key = [0; 32];
        public_key[0] = 1;

        let mut signature = [0; 64];
        signature[0] = 1;

        let term = Term::verify_ed25519_signature(&arena)
            .apply(&arena, Term::byte_string(&arena, arena.alloc(public_key)))
            .apply(&arena, Term::byte_string(&arena, arena.alloc(*b"any message")))
            .apply(&arena, Term::byte_string(&arena, arena.alloc(signature)));

        let result = Program::<DeBruijn>::new(&arena, MachineVersion::V1_1_0, term).eval_default(&arena);

        assert_eq!(result.into_term().unwrap(), Term::bool(&arena, false));
    }

    #[test]
    fn verify_ecdsa_secp256k1_signature_rejects_uncompressed_key() {
        use secp256k1::PublicKey;

        let arena = Arena::new();

        let public_key = PublicKey::from_slice(
            &hex::decode("032e433589dce61863199171f4d1e3fa946a5832621fcd29559940a0950f96fb6f").unwrap(),
        )
        .unwrap()
        .serialize_uncompressed();

        let message = hex::decode("e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855").unwrap();
        let signature = hex::decode(
            "4941155e2303988a1be97a021fbaf9fe6064d05ea694bc5e89328f297154e5c63a2f3e7b5f509294a4c2e22feb697a16b792fabfebe9d0f38403b1c929836b5a",
        )
        .unwrap();

        let term = Term::verify_ecdsa_secp256k1_signature(&arena)
            .apply(&arena, Term::byte_string(&arena, arena.alloc(public_key)))
            .apply(&arena, Term::byte_string(&arena, arena.alloc(message)))
            .apply(&arena, Term::byte_string(&arena, arena.alloc(signature)));

        let result = Program::<DeBruijn>::new(&arena, MachineVersion::V1_1_0, term).eval_default(&arena);

        assert!(!result.is_success());
    }

    #[test]
    fn fibonacci() {
        let arena = &Arena::new();

        let version = MachineVersion::V1_1_0;

        let double_force = Term::var(arena, DeBruijn::new(arena, 1))
            .apply(arena, Term::var(arena, DeBruijn::new(arena, 1)))
            .lambda(arena, DeBruijn::zero(arena))
            .delay(arena)
            .force(arena)
            .apply(
                arena,
                Term::var(arena, DeBruijn::new(arena, 3))
                    .apply(
                        arena,
                        Term::var(arena, DeBruijn::new(arena, 1))
                            .apply(arena, Term::var(arena, DeBruijn::new(arena, 1)))
                            .lambda(arena, DeBruijn::zero(arena))
                            .delay(arena)
                            .force(arena)
                            .apply(arena, Term::var(arena, DeBruijn::new(arena, 2))),
                    )
                    .apply(arena, Term::var(arena, DeBruijn::new(arena, 1)))
                    .lambda(arena, DeBruijn::zero(arena))
                    .lambda(arena, DeBruijn::zero(arena)),
            )
            .lambda(arena, DeBruijn::zero(arena))
            .delay(arena)
            .delay(arena)
            .force(arena)
            .force(arena);

        let if_condition = Term::if_then_else(arena)
            .force(arena)
            .apply(arena, Term::var(arena, DeBruijn::new(arena, 3)))
            .apply(arena, Term::var(arena, DeBruijn::new(arena, 2)))
            .apply(arena, Term::var(arena, DeBruijn::new(arena, 1)))
            .apply(arena, Term::unit(arena))
            .lambda(arena, DeBruijn::zero(arena))
            .lambda(arena, DeBruijn::zero(arena))
            .lambda(arena, DeBruijn::zero(arena))
            .delay(arena)
            .force(arena);

        let add = Term::add_integer(arena)
            .apply(
                arena,
                Term::var(arena, DeBruijn::new(arena, 3)).apply(
                    arena,
                    Term::subtract_integer(arena)
                        .apply(arena, Term::var(arena, DeBruijn::new(arena, 2)))
                        .apply(arena, Term::integer_from(arena, 1)),
                ),
            )
            .apply(
                arena,
                Term::var(arena, DeBruijn::new(arena, 3)).apply(
                    arena,
                    Term::subtract_integer(arena)
                        .apply(arena, Term::var(arena, DeBruijn::new(arena, 2)))
                        .apply(arena, Term::integer_from(arena, 2)),
                ),
            )
            .lambda(arena, DeBruijn::zero(arena));

        let term = double_force
            .apply(
                arena,
                if_condition
                    .apply(
                        arena,
                        Term::less_than_equals_integer(arena)
                            .apply(arena, Term::var(arena, DeBruijn::new(arena, 1)))
                            .apply(arena, Term::integer_from(arena, 1)),
                    )
                    .apply(arena, Term::var(arena, DeBruijn::new(arena, 2)).lambda(arena, DeBruijn::zero(arena)))
                    .apply(arena, add)
                    .lambda(arena, DeBruijn::zero(arena))
                    .lambda(arena, DeBruijn::zero(arena)),
            )
            .apply(arena, Term::var(arena, DeBruijn::new(arena, 1)))
            .lambda(arena, DeBruijn::zero(arena))
            .apply(arena, Term::integer_from(arena, 15));

        let program = Program::new(arena, version, term);

        let result = program.eval_default(arena);

        assert_eq!(result.into_term().unwrap(), Term::integer_from(arena, 610));
    }
    // --- eval_with_params protocol_version gating tests ---

    #[test]
    fn eval_with_params_base_builtin_same_budget_across_protocol_versions() {
        // add_integer is a base V3 builtin (positions 0-3 in the cost key list).
        // Its costs should be identical regardless of protocol_version since they
        // are always included in the base key section.
        let arena = Arena::new();

        let version = MachineVersion::V1_1_0;

        let term = Term::add_integer(&arena)
            .apply(&arena, Term::integer_from(&arena, 1))
            .apply(&arena, Term::integer_from(&arena, 3));

        let program = Program::<DeBruijn>::new(&arena, version, term);

        let r10 =
            program.eval(&arena, CostModel::default_for(PlutusVersion::V3, PROTOCOL_VERSION_10), ExBudget::default());

        let r11 =
            program.eval(&arena, CostModel::default_for(PlutusVersion::V3, PROTOCOL_VERSION_11), ExBudget::default());

        // All should produce the correct result
        let budget10 = r10.info.consumed_budget;
        let budget11 = r11.info.consumed_budget;
        assert_eq!(r10.into_term().unwrap(), Term::integer_from(&arena, 4));
        assert_eq!(r11.into_term().unwrap(), Term::integer_from(&arena, 4));

        // Base builtin budgets should be identical regardless of protocol version
        assert_eq!(budget10, budget11);
    }

    // TODO: Convert into conformance test cases
    fn out_of_range_integer_terms<'a>(arena: &'a Arena, builtin: DefaultFunction) -> Vec<&'a Term<'a, DeBruijn>> {
        let out_of_range = arena.alloc_integer(Integer::from(1u8) << 262_143usize);
        #[expect(clippy::wildcard_enum_match_arm)]
        let two_operands_term = match builtin {
            DefaultFunction::AddInteger => Term::add_integer,
            DefaultFunction::ConsByteString => {
                return vec![
                    Term::cons_byte_string(arena)
                        .apply(arena, Term::integer(arena, out_of_range))
                        .apply(arena, Term::byte_string(arena, &[])),
                ];
            }
            DefaultFunction::DivideInteger => Term::divide_integer,
            DefaultFunction::LessThanEqualsInteger => Term::less_than_equals_integer,
            DefaultFunction::LessThanInteger => Term::less_than_integer,
            DefaultFunction::ModInteger => Term::mod_integer,
            DefaultFunction::MultiplyInteger => Term::multiply_integer,
            DefaultFunction::QuotientInteger => Term::quotient_integer,
            DefaultFunction::RemainderInteger => Term::remainder_integer,
            DefaultFunction::SubtractInteger => Term::subtract_integer,
            _ => unimplemented!("unexpected builtin in 'out_of_range_integer_term' helper: {builtin:?}"),
        };

        vec![
            two_operands_term(arena)
                .apply(arena, Term::integer(arena, out_of_range))
                .apply(arena, Term::integer_from(arena, 1)),
            two_operands_term(arena)
                .apply(arena, Term::integer_from(arena, 1))
                .apply(arena, Term::integer(arena, out_of_range)),
        ]
    }

    #[test_case(DefaultFunction::AddInteger)]
    #[test_case(DefaultFunction::ConsByteString)]
    #[test_case(DefaultFunction::DivideInteger)]
    #[test_case(DefaultFunction::LessThanEqualsInteger)]
    #[test_case(DefaultFunction::LessThanInteger)]
    #[test_case(DefaultFunction::ModInteger)]
    #[test_case(DefaultFunction::MultiplyInteger)]
    #[test_case(DefaultFunction::QuotientInteger)]
    #[test_case(DefaultFunction::RemainderInteger)]
    #[test_case(DefaultFunction::SubtractInteger)]
    fn arithmetic_rejects_out_of_range_integers_from_v11(builtin: DefaultFunction) {
        let version = MachineVersion::V1_0_0;
        let arena = Arena::new();

        for term in out_of_range_integer_terms(&arena, builtin) {
            let program = Program::<DeBruijn>::new(&arena, version, term);

            let pre_v11 = program.eval(
                &arena,
                CostModel::default_for(PlutusVersion::V2, PROTOCOL_VERSION_10),
                ExBudget::default(),
            );
            assert!(dbg!(pre_v11.is_success()), "{builtin:?}");

            let post_v11 = program.eval(
                &arena,
                CostModel::default_for(PlutusVersion::V2, PROTOCOL_VERSION_11),
                ExBudget::default(),
            );
            assert!(
                matches!(dbg!(post_v11.error()), Some(MachineError::Runtime(RuntimeError::IntegerOutOfBounds(..)))),
                "{builtin:?}"
            );
        }
    }

    #[test_case(exp_mod_integer_fixture; "exp_mod_integer")]
    #[test_case(drop_list_fixture; "drop_list")]
    #[test_case(length_of_array_fixture; "length_of_array")]
    #[test_case(list_to_array_fixture; "list_to_array")]
    #[test_case(index_array_fixture; "index_array")]
    #[test_case(bls12_381_g1_multi_scalar_mul_fixture; "bls12_381_g1_multi_scalar_mul")]
    #[test_case(bls12_381_g2_multi_scalar_mul_fixture; "bls12_381_g2_multi_scalar_mul")]
    #[test_case(insert_coin_fixture; "insert_coin")]
    #[test_case(lookup_coin_fixture; "lookup_coin")]
    #[test_case(union_value_fixture; "union_value")]
    #[test_case(value_contains_fixture; "value_contains")]
    #[test_case(value_data_fixture; "value_data")]
    #[test_case(un_value_data_fixture; "un_value_data")]
    #[test_case(scale_value_fixture; "scale_value")]
    fn cannot_parse_v10_programs_using_pre_v11_builtins(
        term: impl for<'a> FnOnce(&'a Arena) -> &'a Term<'a, DeBruijn>,
    ) {
        let arena = Arena::new();

        let version = MachineVersion::V1_1_0;

        let program = Program::<DeBruijn>::new(&arena, version, term(&arena));

        assert!(
            flat::decode::<DeBruijn>(
                &arena,
                &flat::encode::<DeBruijn>(program).unwrap(),
                PlutusVersion::V3,
                PROTOCOL_VERSION_10,
            )
            .is_err(),
            "builtin introduced in v11 should not be decoded successfully in v10"
        );
    }

    #[test_case(exp_mod_integer_fixture; "exp_mod_integer")]
    #[test_case(drop_list_fixture; "drop_list")]
    #[test_case(length_of_array_fixture; "length_of_array")]
    #[test_case(list_to_array_fixture; "list_to_array")]
    #[test_case(index_array_fixture; "index_array")]
    #[test_case(bls12_381_g1_multi_scalar_mul_fixture; "bls12_381_g1_multi_scalar_mul")]
    #[test_case(bls12_381_g2_multi_scalar_mul_fixture; "bls12_381_g2_multi_scalar_mul")]
    #[test_case(insert_coin_fixture; "insert_coin")]
    #[test_case(lookup_coin_fixture; "lookup_coin")]
    #[test_case(union_value_fixture; "union_value")]
    #[test_case(value_contains_fixture; "value_contains")]
    #[test_case(value_data_fixture; "value_data")]
    #[test_case(un_value_data_fixture; "un_value_data")]
    #[test_case(scale_value_fixture; "scale_value")]
    fn can_parse_and_evaluate_v11_programs_with_v11_builtins(
        term: impl for<'a> FnOnce(&'a Arena) -> &'a Term<'a, DeBruijn>,
    ) {
        let arena = Arena::new();

        let version = MachineVersion::V1_1_0;

        let program = Program::<DeBruijn>::new(&arena, version, term(&arena));

        assert!(
            flat::decode::<DeBruijn>(
                &arena,
                &flat::encode::<DeBruijn>(program).unwrap(),
                PlutusVersion::V3,
                PROTOCOL_VERSION_11,
            )
            .is_ok(),
            "builtin introduced in v11 should be decoded successfully in v11"
        );

        assert!(dbg!(program.eval_default(&arena).is_success()))
    }
}
