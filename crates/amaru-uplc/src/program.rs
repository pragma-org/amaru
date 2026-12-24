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

#[cfg(test)]
use amaru_kernel::{PlutusVersion, ProtocolVersion};

use crate::{
    arena::Arena,
    binder::Eval,
    machine::{CostModel, EvalResult, ExBudget, Machine, MachineError, MachineVersion},
    term::Term,
};

#[derive(Debug, PartialEq)]
pub struct Program<'a, V> {
    pub version: MachineVersion<'a>,
    pub term: &'a Term<'a, V>,
}

impl<'a, V> Program<'a, V> {
    pub fn new(arena: &'a Arena, version: MachineVersion<'a>, term: &'a Term<'a, V>) -> &'a Self {
        let program = Program { version, term };

        arena.alloc(program)
    }

    pub fn apply(&'a self, arena: &'a Arena, term: &'a Term<'a, V>) -> &'a Self {
        let term = self.term.apply(arena, term);

        Self::new(arena, self.version, term)
    }
}

impl<'a, V> Program<'a, V>
where
    V: Eval<'a>,
{
    /// Evaluate a program for the given `CostModel` and budget.
    /// Reject unavailable program versions before running any term or spending budget.
    pub fn eval(&'a self, arena: &'a Arena, cost_model: CostModel, budget: ExBudget) -> EvalResult<'a, V> {
        let version_available = cost_model.semantics.supports_program_version(self.version);
        let mut machine = Machine::new(arena, budget, cost_model);
        let value = if version_available {
            machine.run(self.term)
        } else {
            Err(MachineError::UnavailableProgramVersion(self.version))
        };
        let info = machine.info();
        EvalResult::new(value, info, arena)
    }

    /// Evaluate with the default cost model for the given versions and the default budget.
    #[cfg(test)]
    pub fn eval_version(
        &'a self,
        arena: &'a Arena,
        plutus_version: PlutusVersion,
        protocol_version: ProtocolVersion,
    ) -> EvalResult<'a, V> {
        self.eval(arena, CostModel::default_for(plutus_version, protocol_version), ExBudget::default())
    }
}
