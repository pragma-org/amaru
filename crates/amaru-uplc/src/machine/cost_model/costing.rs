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

use super::cost_argument::{CostArgument, DataWalker, FixedSize};
use crate::{data::PlutusData, machine::ExBudget};

pub trait Cost {
    fn cost(&self, args: &[CostArgument<'_>]) -> i64;
}

// Struct using the trait
#[derive(Debug, PartialEq, Clone)]
pub struct Costing<T: Cost> {
    pub mem: T,
    pub cpu: T,
}

// TODO: {One, Two, Three, Four, Five, Size}Arguments enum no longer needed
//
// The multiple enums are no longer necessary since we have made the cost arguments more uniform. We
// could simply all the code below and reduce duplication significantly by flattening all the enums
// into one.
//
// A better approach, though, would be to avoid the enum entirely and simply have each costing
// function represented as its own type; each implementing the `Cost` trait. This would allow to
// then attach costing functions directly to the relevant builtins, and remove entirely the need for
// this ugly enum.
#[derive(Debug, PartialEq, Clone)]
pub enum OneArgument {
    Constant(i64),
    LinearInX(LinearSize),
    Quadratic(QuadraticFunction),
}

impl Cost for OneArgument {
    fn cost(&self, args: &[CostArgument<'_>]) -> i64 {
        match self {
            OneArgument::Constant(c) => *c,
            OneArgument::LinearInX(m) => m.eval(args[0].size()),
            OneArgument::Quadratic(q) => q.eval(args[0].size()),
        }
    }
}

#[derive(Debug, PartialEq, Clone)]
pub enum TwoArguments {
    Constant(i64),
    LinearInX(LinearSize),
    LinearInY(LinearSize),
    LinearInXAndY(TwoVariableLinearSize),
    AddedSizes(AddedSizes),
    SubtractedSizes(SubtractedSizes),
    MultipliedSizes(MultipliedSizes),
    MinSize(MinSize),
    MaxSize(MaxSize),
    LinearOnDiagonal(ConstantOrLinear),
    ConstAboveDiagonal(i64, Box<TwoArguments>),
    AboveAndBelowDiagonal(Box<TwoArguments>),
    QuadraticInY(QuadraticFunction),
    QuadraticInXAndY(TwoArgumentsQuadraticFunction),
    WithInteraction(WithInteraction),
}

impl Cost for TwoArguments {
    fn cost(&self, args: &[CostArgument<'_>]) -> i64 {
        match self {
            TwoArguments::Constant(c) => *c,
            TwoArguments::LinearInX(l) => {
                let x = args[0].size();
                l.slope.saturating_mul(x).saturating_add(l.intercept)
            }
            TwoArguments::LinearInY(l) => {
                let y = args[1].size();
                l.slope.saturating_mul(y).saturating_add(l.intercept)
            }
            TwoArguments::LinearInXAndY(l) => {
                let x = args[0].size();
                let y = args[1].size();
                l.slope1.saturating_mul(x).saturating_add(l.slope2.saturating_mul(y)).saturating_add(l.intercept)
            }
            TwoArguments::AddedSizes(s) => {
                let x = args[0].size();
                let y = args[1].size();
                s.slope.saturating_mul(x.saturating_add(y)).saturating_add(s.intercept)
            }
            TwoArguments::SubtractedSizes(s) => {
                let x = args[0].size();
                let y = args[1].size();
                s.slope.saturating_mul(s.minimum.max(x.saturating_sub(y))).saturating_add(s.intercept)
            }
            TwoArguments::MultipliedSizes(s) => {
                let x = args[0].size();
                let y = args[1].size();
                s.slope.saturating_mul(x.saturating_mul(y)).saturating_add(s.intercept)
            }
            TwoArguments::MinSize(s) => s.eval(args[0].size().min(args[1].size())),
            TwoArguments::MaxSize(s) => {
                let x = args[0].size();
                let y = args[1].size();
                s.slope.saturating_mul(x.max(y)).saturating_add(s.intercept)
            }
            TwoArguments::LinearOnDiagonal(l) => {
                let x = args[0].size();
                let y = args[1].size();
                if x == y { x.saturating_mul(l.slope).saturating_add(l.intercept) } else { l.constant }
            }
            TwoArguments::QuadraticInY(q) => {
                let y = args[1].size();
                q.coeff_0
                    .saturating_add(q.coeff_1.saturating_mul(y))
                    .saturating_add(q.coeff_2.saturating_mul(y).saturating_mul(y))
            }
            TwoArguments::QuadraticInXAndY(q) => {
                let x = args[0].size();
                let y = args[1].size();
                q.minimum.max(
                    q.coeff_00
                        .saturating_add(q.coeff_10.saturating_mul(x))
                        .saturating_add(q.coeff_01.saturating_mul(y))
                        .saturating_add(q.coeff_20.saturating_mul(x).saturating_mul(x))
                        .saturating_add(q.coeff_11.saturating_mul(x).saturating_mul(y))
                        .saturating_add(q.coeff_02.saturating_mul(y).saturating_mul(y)),
                )
            }
            TwoArguments::ConstAboveDiagonal(constant, q) => {
                let x = args[0].size();
                let y = args[1].size();
                if x < y { *constant } else { q.cost(args) }
            }
            TwoArguments::AboveAndBelowDiagonal(q) => {
                let x = args[0].size();
                let y = args[1].size();
                {
                    let maximum = FixedSize(x.max(y));
                    let minimum = FixedSize(x.min(y));
                    q.cost(&[(&maximum).into(), (&minimum).into()])
                }
            }
            TwoArguments::WithInteraction(w) => {
                let x = args[0].size();
                let y = args[1].size();
                w.coeff_00
                    .saturating_add(w.coeff_10.saturating_mul(x))
                    .saturating_add(w.coeff_01.saturating_mul(y))
                    .saturating_add(w.coeff_11.saturating_mul(x).saturating_mul(y))
            }
        }
    }
}

#[derive(Debug, PartialEq, Clone)]
pub enum ThreeArguments {
    Constant(i64),
    LinearInX(LinearSize),
    LinearInY(LinearSize),
    LinearInZ(LinearSize),
    QuadraticInZ(QuadraticFunction),
    LiteralInYorLinearInZ(LinearSize),
    LinearInYAndZ(TwoVariableLinearSize),
    LinearInMaxYZ(LinearSize),
    ExpModCost(ExpModCost),
}

impl Cost for ThreeArguments {
    fn cost(&self, args: &[CostArgument<'_>]) -> i64 {
        match self {
            ThreeArguments::Constant(c) => *c,
            ThreeArguments::LinearInX(l) => {
                let x = args[0].size();
                x.saturating_mul(l.slope).saturating_add(l.intercept)
            }
            ThreeArguments::LinearInY(l) => {
                let y = args[1].size();
                y.saturating_mul(l.slope).saturating_add(l.intercept)
            }
            ThreeArguments::LinearInZ(l) => {
                let z = args[2].size();
                z.saturating_mul(l.slope).saturating_add(l.intercept)
            }
            ThreeArguments::QuadraticInZ(q) => {
                let z = args[2].size();
                q.coeff_0
                    .saturating_add(q.coeff_1.saturating_mul(z))
                    .saturating_add(q.coeff_2.saturating_mul(z).saturating_mul(z))
            }
            ThreeArguments::LiteralInYorLinearInZ(l) => {
                let y = args[1].size();
                if y == 0 {
                    let z = args[2].size();
                    l.slope.saturating_mul(z).saturating_add(l.intercept)
                } else {
                    y
                }
            }
            ThreeArguments::LinearInYAndZ(l) => {
                let y = args[1].size();
                let z = args[2].size();
                y.saturating_mul(l.slope1).saturating_add(z.saturating_mul(l.slope2)).saturating_add(l.intercept)
            }
            ThreeArguments::LinearInMaxYZ(l) => {
                let y = args[1].size();
                let z = args[2].size();
                y.max(z).saturating_mul(l.slope).saturating_add(l.intercept)
            }
            ThreeArguments::ExpModCost(c) => {
                let x = args[0].size();
                let y = args[1].size();
                let z = args[2].size();
                let cost = c
                    .coeff_00
                    .saturating_add(c.coeff_11.saturating_mul(y).saturating_mul(z))
                    .saturating_add(c.coeff_12.saturating_mul(y).saturating_mul(z).saturating_mul(z));
                if x <= z { cost } else { cost.saturating_add(cost / 2) }
            }
        }
    }
}

#[derive(Debug, PartialEq, Clone)]
pub enum FourArguments {
    LinearInU(LinearSize),
}

impl Cost for FourArguments {
    fn cost(&self, args: &[CostArgument<'_>]) -> i64 {
        match self {
            FourArguments::LinearInU(l) => {
                let u = args[3].size();
                u.saturating_mul(l.slope).saturating_add(l.intercept)
            }
        }
    }
}

#[derive(Debug, PartialEq, Clone)]
pub enum SixArguments {
    Constant(i64),
}

impl Cost for SixArguments {
    fn cost(&self, _args: &[CostArgument<'_>]) -> i64 {
        match self {
            SixArguments::Constant(c) => *c,
        }
    }
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub struct LinearSize {
    pub intercept: i64,
    pub slope: i64,
}

impl LinearSize {
    pub fn eval(&self, x: i64) -> i64 {
        self.slope.saturating_mul(x).saturating_add(self.intercept)
    }
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub struct TwoVariableLinearSize {
    pub intercept: i64,
    pub slope1: i64,
    pub slope2: i64,
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub struct AddedSizes {
    pub intercept: i64,
    pub slope: i64,
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub struct SubtractedSizes {
    pub intercept: i64,
    pub slope: i64,
    pub minimum: i64,
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub struct MultipliedSizes {
    pub intercept: i64,
    pub slope: i64,
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub struct MinSize {
    pub intercept: i64,
    pub slope: i64,
}

impl MinSize {
    pub fn eval(&self, x: i64) -> i64 {
        self.slope.saturating_mul(x).saturating_add(self.intercept)
    }
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub struct MaxSize {
    pub intercept: i64,
    pub slope: i64,
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub struct ConstantOrLinear {
    pub constant: i64,
    pub intercept: i64,
    pub slope: i64,
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub struct QuadraticFunction {
    pub coeff_0: i64,
    pub coeff_1: i64,
    pub coeff_2: i64,
}

impl QuadraticFunction {
    pub fn eval(&self, x: i64) -> i64 {
        self.coeff_0
            .saturating_add(self.coeff_1.saturating_mul(x))
            .saturating_add(self.coeff_2.saturating_mul(x).saturating_mul(x))
    }
}

/// Typed costing model for `EqualsData` (`mem`: constant, `cpu`: linear in `min(size(d1), size(d2))`).
#[derive(Debug, PartialEq, Clone, Copy)]
pub struct EqualsDataCosting {
    pub mem: i64,
    pub cpu: MinSize,
}

impl EqualsDataCosting {
    pub fn cost_for_sizes(&self, x: i64, y: i64) -> ExBudget {
        ExBudget::new(self.mem, self.cpu.eval(x.min(y)))
    }

    /// Walk both [`PlutusData`] trees in lockstep, stopping once the smaller tree is exhausted or
    /// `remaining` budget is exceeded.
    pub fn cost_budgeted(&self, d1: &PlutusData<'_>, d2: &PlutusData<'_>, remaining: ExBudget) -> ExBudget {
        if remaining.mem < self.mem || (self.cpu.slope >= 0 && remaining.cpu < self.cpu.intercept) {
            return ExBudget::new(self.mem, self.cpu.intercept);
        }

        let max_min_size =
            if self.cpu.slope > 0 { (remaining.cpu - self.cpu.intercept) / self.cpu.slope } else { i64::MAX };

        let mut left = DataWalker::new(d1);
        let mut right = DataWalker::new(d2);
        let (mut left_acc, mut right_acc) = (0i64, 0i64);
        let (mut left_done, mut right_done) = (false, false);

        while !(left_done && right_acc >= left_acc) && !(right_done && left_acc >= right_acc) {
            if left_acc > max_min_size && right_acc > max_min_size {
                break;
            }

            if !left_done && (right_done || left_acc <= right_acc) {
                match left.step_memory_usage() {
                    Some(weight) => left_acc = left_acc.saturating_add(weight),
                    None => left_done = true,
                }
            } else {
                match right.step_memory_usage() {
                    Some(weight) => right_acc = right_acc.saturating_add(weight),
                    None => right_done = true,
                }
            }
        }

        self.cost_for_sizes(left_acc, right_acc)
    }
}

/// Typed costing model for `SerialiseData` (`mem` and `cpu`: linear in `ExMemoryUsage(data)`).
#[derive(Debug, PartialEq, Clone, Copy)]
pub struct SerialiseDataCosting {
    pub mem: LinearSize,
    pub cpu: LinearSize,
}

impl SerialiseDataCosting {
    pub fn cost_for_size(&self, x: i64) -> ExBudget {
        ExBudget::new(self.mem.eval(x), self.cpu.eval(x))
    }

    /// Walk `data` iteratively, aborting once `remaining` budget is exceeded.
    pub fn cost_budgeted(&self, data: &PlutusData<'_>, remaining: ExBudget) -> ExBudget {
        if (self.mem.slope >= 0 && remaining.mem < self.mem.intercept)
            || (self.cpu.slope >= 0 && remaining.cpu < self.cpu.intercept)
        {
            return ExBudget::new(self.mem.intercept, self.cpu.intercept);
        }

        let max_mem = if self.mem.slope > 0 { (remaining.mem - self.mem.intercept) / self.mem.slope } else { i64::MAX };
        let max_cpu = if self.cpu.slope > 0 { (remaining.cpu - self.cpu.intercept) / self.cpu.slope } else { i64::MAX };
        let max_size = max_mem.min(max_cpu);

        let mut acc = 0i64;
        let mut walker = DataWalker::new(data);
        while let Some(weight) = walker.step_memory_usage() {
            acc = acc.saturating_add(weight);
            if acc > max_size {
                break;
            }
        }

        self.cost_for_size(acc)
    }
}

/// Typed costing model for `UnValueData` (`mem`: linear, `cpu`: quadratic in `DataNodeCount(data)`).
#[derive(Debug, PartialEq, Clone, Copy)]
pub struct UnValueDataCosting {
    pub mem: LinearSize,
    pub cpu: QuadraticFunction,
}

impl UnValueDataCosting {
    pub fn cost_for_size(&self, x: i64) -> ExBudget {
        ExBudget::new(self.mem.eval(x), self.cpu.eval(x))
    }

    /// Count nodes in `data` iteratively, aborting once `remaining` budget is exceeded.
    pub fn cost_budgeted(&self, data: &PlutusData<'_>, remaining: ExBudget) -> ExBudget {
        let monotonic = self.mem.slope >= 0 && self.cpu.coeff_1 >= 0 && self.cpu.coeff_2 >= 0;
        if monotonic && (remaining.mem < self.mem.intercept || remaining.cpu < self.cpu.coeff_0) {
            return ExBudget::new(self.mem.intercept, self.cpu.coeff_0);
        }

        let mut count = 0i64;
        let mut walker = DataWalker::new(data);
        while let Some(step) = walker.step_node_count() {
            count = count.saturating_add(step);
            if monotonic {
                let budget = self.cost_for_size(count);
                if budget.mem > remaining.mem || budget.cpu > remaining.cpu {
                    return budget;
                }
            }
        }

        self.cost_for_size(count)
    }
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub struct TwoArgumentsQuadraticFunction {
    pub minimum: i64,
    pub coeff_00: i64,
    pub coeff_01: i64,
    pub coeff_02: i64,
    pub coeff_10: i64,
    pub coeff_11: i64,
    pub coeff_20: i64,
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub struct WithInteraction {
    pub coeff_00: i64,
    pub coeff_10: i64,
    pub coeff_01: i64,
    pub coeff_11: i64,
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub struct ExpModCost {
    pub coeff_00: i64,
    pub coeff_11: i64,
    pub coeff_12: i64,
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use test_case::test_case;

    use super::{Cost, LinearSize, ThreeArguments};
    use crate::{
        arena::Arena,
        data::PlutusData,
        machine::{
            ExBudget,
            cost_model::{
                builtin_costs::BuiltinCosts,
                cost_argument::{CostArgument, IntoMachineSize},
            },
        },
    };

    const CBOR_INT_ZERO: &str = "00";
    const CBOR_INT_MILLION: &str = "1a000f4240";
    const CBOR_INT_NEG: &str = "3903e7";
    const CBOR_BIGNUM: &str = "c249010000000000000000";
    const CBOR_EMPTY_BYTES: &str = "40";
    const CBOR_BYTES: &str = "44deadbeef";
    const CBOR_EMPTY_LIST: &str = "80";
    const CBOR_LIST: &str = "83010203";
    const CBOR_EMPTY_MAP: &str = "a0";
    const CBOR_MAP: &str = "a20142cafe02820304";
    const CBOR_EMPTY_CONSTR: &str = "d87980";
    const CBOR_CONSTR: &str = "d87a8201a141ff820203";
    const CBOR_NESTED: &str = "d87983820102a10343aabbccd87a811864";
    const CBOR_LIST_24: &str = "9818010101010101010101010101010101010101010101010101";

    fn decode_hex<'a>(arena: &'a Arena, cbor_hex: &str) -> &'a PlutusData<'a> {
        let bytes = hex::decode(cbor_hex).expect("valid hex");
        PlutusData::from_cbor(arena, &bytes).expect("valid CBOR PlutusData")
    }

    fn naive_memory_usage(data: &PlutusData<'_>) -> i64 {
        4 + match data {
            PlutusData::Integer(i) => i.size(),
            PlutusData::ByteString(b) => b.size(),
            PlutusData::Constr { fields, .. } | PlutusData::List(fields) => fields.iter().map(naive_memory_usage).sum(),
            PlutusData::Map(pairs) => pairs.iter().map(|(k, v)| naive_memory_usage(k) + naive_memory_usage(v)).sum(),
        }
    }

    fn naive_node_count(data: &PlutusData<'_>) -> i64 {
        1 + match data {
            PlutusData::Integer(_) | PlutusData::ByteString(_) => 0,
            PlutusData::Constr { fields, .. } | PlutusData::List(fields) => fields.iter().map(naive_node_count).sum(),
            PlutusData::Map(pairs) => pairs.iter().map(|(k, v)| naive_node_count(k) + naive_node_count(v)).sum(),
        }
    }

    #[test_case(CBOR_INT_ZERO, CBOR_INT_ZERO ; "zero_eq_zero")]
    #[test_case(CBOR_INT_ZERO, CBOR_NESTED ; "small_vs_nested")]
    #[test_case(CBOR_NESTED, CBOR_INT_ZERO ; "nested_vs_small")]
    #[test_case(CBOR_BIGNUM, CBOR_BYTES ; "bignum_vs_bytes")]
    #[test_case(CBOR_EMPTY_LIST, CBOR_EMPTY_MAP ; "empty_containers")]
    #[test_case(CBOR_LIST, CBOR_MAP ; "list_vs_map")]
    #[test_case(CBOR_CONSTR, CBOR_NESTED ; "constr_vs_nested")]
    #[test_case(CBOR_NESTED, CBOR_NESTED ; "nested_eq_nested")]
    fn equals_data_cost_matches_naive_oracle(left_hex: &str, right_hex: &str) {
        let arena = Arena::new();
        let left = decode_hex(&arena, left_hex);
        let right = decode_hex(&arena, right_hex);
        let costing = BuiltinCosts::default().equals_data;

        let naive = costing.cost_for_sizes(naive_memory_usage(left), naive_memory_usage(right));
        let incremental = costing.cost_budgeted(left, right, ExBudget::default());

        assert_eq!(incremental, naive);
    }

    #[test_case(CBOR_INT_ZERO ; "int_zero")]
    #[test_case(CBOR_INT_MILLION ; "int_million")]
    #[test_case(CBOR_INT_NEG ; "int_negative")]
    #[test_case(CBOR_BIGNUM ; "bignum")]
    #[test_case(CBOR_EMPTY_BYTES ; "empty_bytes")]
    #[test_case(CBOR_BYTES ; "bytes")]
    #[test_case(CBOR_EMPTY_LIST ; "empty_list")]
    #[test_case(CBOR_LIST ; "list")]
    #[test_case(CBOR_EMPTY_MAP ; "empty_map")]
    #[test_case(CBOR_MAP ; "map")]
    #[test_case(CBOR_EMPTY_CONSTR ; "empty_constr")]
    #[test_case(CBOR_CONSTR ; "constr")]
    #[test_case(CBOR_NESTED ; "nested")]
    fn serialise_and_un_value_data_cost_match_naive_oracle(cbor_hex: &str) {
        let arena = Arena::new();
        let data = decode_hex(&arena, cbor_hex);
        let costs = BuiltinCosts::default();

        assert_eq!(
            costs.serialise_data.cost_budgeted(data, ExBudget::default()),
            costs.serialise_data.cost_for_size(naive_memory_usage(data)),
        );
        assert_eq!(
            costs.un_value_data.cost_budgeted(data, ExBudget::default()),
            costs.un_value_data.cost_for_size(naive_node_count(data)),
        );
    }

    #[test]
    fn incremental_data_costing_diverges_by_aborting_early_when_over_budget() {
        let arena = Arena::new();
        let data = decode_hex(&arena, CBOR_LIST_24);
        let costs = BuiltinCosts::default();
        let full_mem = naive_memory_usage(data);
        let full_nodes = naive_node_count(data);

        // EqualsData: tight CPU budget below full-tree cost causes early abort.
        let eq_naive = costs.equals_data.cost_for_sizes(full_mem, full_mem);
        let eq_tight = ExBudget::new(10_000, (costs.equals_data.cpu.intercept + eq_naive.cpu) / 2);
        let eq_inc = costs.equals_data.cost_budgeted(data, data, eq_tight);
        assert!(eq_inc.cpu > eq_tight.cpu, "must still exceed remaining budget");
        assert!(eq_inc.cpu < eq_naive.cpu, "expected early abort ({eq_inc:?} vs naive {eq_naive:?})");

        // SerialiseData: tight CPU budget below full-tree cost causes early abort.
        let ser_naive = costs.serialise_data.cost_for_size(full_mem);
        let ser_tight = ExBudget::new(10_000, (costs.serialise_data.cpu.intercept + ser_naive.cpu) / 2);
        let ser_inc = costs.serialise_data.cost_budgeted(data, ser_tight);
        assert!(ser_inc.cpu > ser_tight.cpu, "must still exceed remaining budget");
        assert!(ser_inc.cpu < ser_naive.cpu, "expected early abort ({ser_inc:?} vs naive {ser_naive:?})");

        // UnValueData: tight CPU budget below full-tree cost causes early abort.
        let uv_naive = costs.un_value_data.cost_for_size(full_nodes);
        let uv_tight = ExBudget::new(10_000, (costs.un_value_data.cpu.coeff_0 + uv_naive.cpu) / 2);
        let uv_inc = costs.un_value_data.cost_budgeted(data, uv_tight);
        assert!(uv_inc.cpu > uv_tight.cpu, "must still exceed remaining budget");
        assert!(uv_inc.cpu < uv_naive.cpu, "expected early abort ({uv_inc:?} vs naive {uv_naive:?})");
    }

    struct CountedMachineSize<'a> {
        calls: &'a Cell<u8>,
        value: i64,
    }

    impl IntoMachineSize for CountedMachineSize<'_> {
        fn size(&self) -> i64 {
            self.calls.set(self.calls.get() + 1);
            self.value
        }
    }

    #[test]
    fn constant_cost_does_not_measure_arguments() {
        let calls = Cell::new(0);
        let value = CountedMachineSize { calls: &calls, value: 10 };
        let args = [CostArgument::from(&value), CostArgument::from(&value), CostArgument::from(&value)];

        assert_eq!(ThreeArguments::Constant(42).cost(args.as_slice()), 42);
        assert_eq!(calls.get(), 0);
    }

    #[test]
    fn cost_models_measure_only_the_arguments_they_use() {
        let x_calls = Cell::new(0);
        let y_calls = Cell::new(0);
        let z_calls = Cell::new(0);
        let x = CountedMachineSize { calls: &x_calls, value: 2 };
        let y = CountedMachineSize { calls: &y_calls, value: 3 };
        let z = CountedMachineSize { calls: &z_calls, value: 4 };
        let args = [CostArgument::from(&x), CostArgument::from(&y), CostArgument::from(&z)];
        assert_eq!(ThreeArguments::LinearInX(LinearSize { intercept: 1, slope: 2 }).cost(args.as_slice()), 5);
        assert_eq!(ThreeArguments::LinearInY(LinearSize { intercept: 1, slope: 2 }).cost(args.as_slice()), 7);
        assert_eq!(ThreeArguments::LinearInY(LinearSize { intercept: 1, slope: 2 }).cost(args.as_slice()), 7);
        assert_eq!(x_calls.get(), 1);
        assert_eq!(y_calls.get(), 1);
        assert_eq!(z_calls.get(), 0);
    }
}
