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

use crate::{
    ExUnitPrices, ExUnits, HasExUnits, ProtocolParameters, ProtocolVersion, RationalNumber, Transaction,
    plutus_execution_fee, reference_scripts_fee, size_fee,
};

/// Limits and fee parameters needed while selecting transactions for a block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockBuilderConstraints {
    pub max_size: u32,
    pub max_ex_units: ExUnits,
    pub max_ref_scripts_size: u32,
    pub min_fee_a: u64,
    pub min_fee_b: u64,
    pub prices: ExUnitPrices,
    pub min_fee_ref_script_lovelace_per_byte: RationalNumber,
    pub max_ref_script_size_per_tx: u32,
    pub ref_script_cost_stride: u32,
    pub ref_script_cost_multiplier: RationalNumber,
    pub protocol_version: ProtocolVersion,
}

impl BlockBuilderConstraints {
    /// Create constraints that do not impose any block-selection limit.
    ///
    /// This is only suitable while protocol parameters are unavailable; it disables the
    /// fee-based reference-script estimate until they can be supplied.
    pub fn unlimited() -> Self {
        Self {
            max_size: u32::MAX,
            max_ex_units: ExUnits::MAX,
            max_ref_scripts_size: u32::MAX,
            min_fee_a: 0,
            min_fee_b: 0,
            prices: ExUnitPrices { mem_price: RationalNumber::zero(), step_price: RationalNumber::zero() },
            min_fee_ref_script_lovelace_per_byte: RationalNumber::zero(),
            max_ref_script_size_per_tx: 0,
            ref_script_cost_stride: u32::MAX,
            ref_script_cost_multiplier: RationalNumber::one(),
            protocol_version: ProtocolVersion::default(),
        }
    }

    /// Infer a conservative reference-script size from the fee headroom.
    ///
    /// An accepted transaction paid at least the linear transaction fee, the execution-unit fee,
    /// and the tiered reference-script fee. The remaining fee therefore bounds the latter. The
    /// inverse is deliberately rounded upward and capped by the per-transaction protocol limit.
    ///
    /// The goal here is to come up with a realistic upper bound for the transaction selection for block
    /// forging that is somewhat conservative but still precise enough that we don't up leaving some
    /// transactions aside due reference scripts.
    ///
    /// This inferrence happen because reference scripts are not contained in the transaction, they are
    /// stored separately. So to avoid potentially many database lookup at the moment of forging to
    /// resolve and measure scripts, we infer their size from the transaction fee.
    pub(crate) fn ref_scripts_size_upper_bound(&self, transaction: &Transaction) -> u64 {
        let tx_size = transaction.tx_ref().len();
        let linear_fee = size_fee(tx_size, self.min_fee_a, self.min_fee_b);
        let execution_fee = plutus_execution_fee(transaction.witnesses().total_ex_units(), &self.prices);
        let fee_headroom = transaction.body().fee.saturating_sub(linear_fee.saturating_add(execution_fee));

        let mut lower = 0;
        let mut upper = u64::from(self.max_ref_script_size_per_tx) + 1;

        while lower + 1 < upper {
            let candidate = lower + (upper - lower) / 2;
            if reference_scripts_fee(
                candidate,
                u64::from(self.ref_script_cost_stride),
                &self.min_fee_ref_script_lovelace_per_byte,
                &self.ref_script_cost_multiplier,
            ) <= fee_headroom
            {
                lower = candidate;
            } else {
                upper = candidate;
            }
        }

        lower
    }
}

impl From<&ProtocolParameters> for BlockBuilderConstraints {
    fn from(parameters: &ProtocolParameters) -> Self {
        Self {
            max_size: parameters.max_block_body_size,
            max_ex_units: parameters.max_block_ex_units,
            max_ref_scripts_size: parameters.max_ref_script_size_per_block,
            min_fee_a: parameters.min_fee_a,
            min_fee_b: parameters.min_fee_b,
            prices: parameters.prices.clone(),
            min_fee_ref_script_lovelace_per_byte: parameters.min_fee_ref_script_lovelace_per_byte,
            max_ref_script_size_per_tx: parameters.max_ref_script_size_per_tx,
            ref_script_cost_stride: parameters.ref_script_cost_stride,
            ref_script_cost_multiplier: parameters.ref_script_cost_multiplier,
            protocol_version: parameters.protocol_version,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, serde::Serialize, serde::Deserialize)]
pub enum BlockBodyBuilderError {
    #[error("a block cannot contain more than 65536 transactions")]
    TooManyTransactions,
    #[error("serialized block body exceeds the u32 size limit")]
    SizeOverflow,
    #[error("serialized block body size mismatch: counted {counted} bytes, encoded {encoded} bytes")]
    SizeMismatch { counted: u32, encoded: u32 },
    #[error("block body builder protocol version changed from {expected} to {actual}")]
    ProtocolVersionMismatch { expected: ProtocolVersion, actual: ProtocolVersion },
}
