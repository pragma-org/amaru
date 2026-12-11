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

use amaru_kernel::PlutusVersion;

use crate::{
    arena::Arena,
    binder::Eval,
    machine::{CostModel, EvalResult, ExBudget, Machine, MachineError, MachineVersion},
    term::Term,
};

#[derive(Debug, PartialEq)]
pub struct Program<'a, V> {
    /// Version used for syntax and evaluation checks. Oversized components are capped at
    /// `usize::MAX`, which preserves their ordering against supported versions.
    pub version: MachineVersion,
    pub term: &'a Term<'a, V>,
    /// Original Flat version header when a component exceeds the machine word size.
    pub(crate) flat_version: Option<&'a [u8]>,
}

impl<'a, V> Program<'a, V> {
    pub fn new(arena: &'a Arena, version: MachineVersion, term: &'a Term<'a, V>) -> &'a Self {
        Self::new_with_flat_version(arena, version, term, None)
    }

    pub(crate) fn new_with_flat_version(
        arena: &'a Arena,
        version: MachineVersion,
        term: &'a Term<'a, V>,
        flat_version: Option<&'a [u8]>,
    ) -> &'a Self {
        let program = Program { version, term, flat_version };

        arena.alloc(program)
    }

    pub fn apply(&'a self, arena: &'a Arena, term: &'a Term<'a, V>) -> &'a Self {
        let term = self.term.apply(arena, term);

        Self::new_with_flat_version(arena, self.version, term, self.flat_version)
    }
}

impl<'a, V> Program<'a, V>
where
    V: Eval<'a>,
{
    /// Evaluate a program for the given `CostModel` and budget.
    /// Reject unavailable program versions before running any term or spending budget.
    pub fn eval(&'a self, arena: &'a Arena, cost_model: CostModel, budget: ExBudget) -> EvalResult<'a, V> {
        let version_available =
            self.flat_version.is_none() && cost_model.semantics.supports_program_version(self.version);
        let mut machine = Machine::new(arena, budget, cost_model);
        let value = if version_available {
            machine.run(self.term)
        } else {
            Err(MachineError::UnavailableProgramVersion(self.version))
        };
        let info = machine.info();
        EvalResult::new(value, info, arena)
    }

    /// Evaluate with default (most recent) parameters.
    pub fn eval_default(&'a self, arena: &'a Arena) -> EvalResult<'a, V> {
        self.eval_version(arena, PlutusVersion::default())
    }

    /// Evaluate with explicit Plutus version but default budget. This uses the latest/default semantics.
    pub fn eval_version(&'a self, arena: &'a Arena, plutus_version: PlutusVersion) -> EvalResult<'a, V> {
        self.eval_version_budget(arena, plutus_version, ExBudget::default())
    }

    /// Evaluate with explicit Plutus version and budget, but default cost models for the given
    /// version. This uses the latest/default semantics.
    pub fn eval_version_budget(
        &'a self,
        arena: &'a Arena,
        plutus_version: PlutusVersion,
        budget: ExBudget,
    ) -> EvalResult<'a, V> {
        self.eval(
            arena,
            match plutus_version {
                PlutusVersion::V1 => CostModel::v1(),
                PlutusVersion::V2 => CostModel::v2(),
                PlutusVersion::V3 => CostModel::v3(),
            },
            budget,
        )
    }
}
