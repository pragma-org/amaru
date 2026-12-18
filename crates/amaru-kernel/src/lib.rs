// Copyright 2024 PRAGMA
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

#[cfg(all(not(target_family = "wasm"), not(target_arch = "riscv32")))]
const _: () = amaru_deps::AMARU_DEPS_USED;

pub use ed25519_dalek as ed25519;
pub use num;
pub use serde_json as json;

pub mod maths;

pub mod macros;

pub mod utils;
pub use utils::byte_size::{ByteSize, ByteSizeError, SiByteSize};

pub mod bech32;

pub mod vrf;

mod hasher;
pub use hasher::Hasher;

mod traits;
pub use traits::{
    AsHash, AsIndex, AsShelley, HasEra, HasExUnits, HasLovelace, HasMajorVersion, HasOwnership, HasScriptHash,
    HasTransactionId, IsHeader, as_hash, as_index, as_shelley, has_era, has_ex_units, has_lovelace, has_major_version,
    has_ownership, has_script_hash, has_transaction_id, is_header,
};

mod data_structures;
pub use data_structures::{
    compact_collections::{self, CompactMap, CompactSet, Entry},
    ignore_eq::IgnoreEq,
    key_value_pairs::{IntoKeyValuePairsError, KeyValuePairs},
    legacy::Legacy,
    non_empty_bytes::{EmptyBytesError, NonEmptyBytes},
    non_empty_key_value_pairs::{IntoNonEmptyKeyValuePairsError, NonEmptyKeyValuePairs},
    non_empty_unique_vec::{IntoNonEmptyUniqueVecError, NonEmptyUniqueVec},
    non_empty_vec::{IntoNonEmptyVecError, NonEmptyVec},
    non_empty_vec_set::{IntoNonEmptyVecSetError, NonEmptyVecSet},
    non_zero_duration::{NonZeroDuration, ZeroDurationError},
    set::{IntoSetError, Set},
    sorted_pairs::SortedPairs,
    vec_set::{IntoVecSetError, VecSet},
    witness_vec::WitnessVec,
};

pub mod cbor {
    pub use amaru_minicbor_extra::{
        IndefiniteArray, IndefiniteMap, TAG_MAP_259, TAG_SET_258, WithOriginalBytes, WithSize, allow_tag,
        btree_map_with_unique_keys, check_tagged_array_length, collect_array_item_bytes, collect_map_value_bytes,
        count_bytes, count_bytes_with, decode_break, decode_bytes, decode_integer, decode_string, encode_bytestring,
        encode_indefinite_array, encode_indefinite_map, encode_variable_length_array, encode_variable_length_map,
        expect_tag, from_cbor_no_leftovers_with, heterogeneous_array, heterogeneous_array_definite, heterogeneous_map,
        heterogeneous_map_unique_keys, heterogeneous_map_with, heterogeneous_map_with_unique_keys, is_map_len64, lazy,
        missing_field, shortest_head_len, tee, to_cbor_with, unexpected_field,
    };
    pub use minicbor::{
        CborLen, Decode, Decoder, Encode, Encoder, bytes,
        data::{self, IanaTag, Tag, Type},
        decode, decode_with, display, encode, encode_with, len, len_with, to_vec, to_vec_with,
    };

    #[cfg(any(test, feature = "test-utils"))]
    pub use super::utils::cbor::Skip;
    pub use super::utils::cbor::{
        BytesExt, CodecContext, DecoderExt, EncoderExt, HasDecodingContext, HasEncodingContext, Storage, ToCbor,
        ToCborWith, ToStoredCbor, ToVersionedCbor, decode_bytes_v12, heterogeneous_array_v12,
    };
}
pub use cbor::{BytesExt, ToCbor, ToCborWith, ToStoredCbor, ToVersionedCbor, from_cbor_no_leftovers_with};

pub mod cardano;
pub use cardano::{
    account::Account,
    address::{self, Address, AddressPointer, AddressType, ByronAddress, ShelleyAddress, StakeReference},
    anchor::{self, Anchor},
    asset_name::{AssetName, EMPTY_ASSET_NAME},
    auxiliary_data::AuxiliaryData,
    ballot::Ballot,
    ballot_id::BallotId,
    block::{self, Block},
    block_body_builder::{self, BlockBodyBuilder},
    block_body_constraints::{self, BlockBodyBuilderError, BlockBuilderConstraints},
    block_body_parts::{self, BlockBodyCommitment, BlockBodyParts, BlockBodyPartsError, TransactionIndex},
    block_height::BlockHeight,
    bootstrap_witness::BootstrapWitness,
    bytes::{self, Bytes},
    certificate::Certificate,
    certificate_pointer::CertificatePointer,
    certificates::Certificates,
    chain_code::{CHAIN_CODE_SIZE, ChainCode},
    collateral::Collateral,
    consensus_parameters::ConsensusParameters,
    constitution::Constitution,
    constitutional_committee::ConstitutionalCommittee,
    constitutional_committee_member_status::ConstitutionalCommitteeMemberStatus,
    constitutional_committee_status::ConstitutionalCommitteeStatus,
    constitutional_committee_update::{self, ConstitutionalCommitteeUpdate},
    conway_block::ConwayBlock,
    conway_block_body_builder::{self, ConwayBlockBodyBuilder},
    conway_header_body::ConwayHeaderBody,
    cost_model::{self, CostModel},
    cost_models::{self, CostModels},
    credential::{BorrowedCredential, Credential},
    credential_kind::CredentialKind,
    dijkstra_block::{BlockBody, DijkstraBlock},
    dijkstra_block_body_builder::{self, DijkstraBlockBodyBuilder},
    dijkstra_header_body::{DijkstraHeaderBody, EbReferencesAnnouncement},
    drep::{self, DRep},
    drep_registration::DRepRegistration,
    drep_state::DRepState,
    drep_voting_thresholds::{self, DRepVotingThresholds},
    ed25519_signature::Ed25519Signature,
    epoch::Epoch,
    era_bound::EraBound,
    era_history::{
        EraHistory, EraHistoryError, EraHistoryFileError, MAINNET_ERA_HISTORY, PREPROD_ERA_HISTORY, PREVIEW_ERA_HISTORY,
    },
    era_name::{EraName, EraNameError},
    era_params::EraParams,
    era_summary::EraSummary,
    ex_units::{self, ExUnits},
    ex_units_prices::{self, ExUnitPrices},
    fee::{self, minimum_fee, plutus_execution_fee, reference_scripts_fee, size_fee},
    global_parameters::{
        GlobalParameters, MAINNET_GLOBAL_PARAMETERS, PREPROD_GLOBAL_PARAMETERS, PREVIEW_GLOBAL_PARAMETERS,
    },
    governance_action::GovernanceAction,
    hash::{self, Hash, HeaderHash, NULL_HASH28, NULL_HASH32, ORIGIN_HASH, size},
    header::{Header, KES_SIGNATURE, KesSignature},
    header_body::HeaderBody,
    header_version_info::HeaderVersionInfo,
    int::Int,
    kes_period::{KesEvolution, KesPeriod, KesPeriodError},
    language_view::LanguageView,
    lovelace::Lovelace,
    max_string::MaxString128,
    memoized::{
        self, BorrowedScript, InlineData, MemoizedDatum, MemoizedScript, MemoizedTransactionOutput, deserialize_script,
        serialize_memoized_script, serialize_script,
    },
    mempool_transaction::{MempoolTransaction, MempoolTransactionId, decode_era_tag},
    metadatum::Metadatum,
    monetary_expansion_rate::MonetaryExpansionRate,
    multiasset::{self, Assets, EmptyAssets, Multiasset},
    native_script::{self, NativeScript},
    network::{self, Network},
    network_magic::{self, NetworkMagic},
    network_name::{self, NetworkName, PEER_SNAPSHOT_NETWORKS},
    network_point::NetworkPoint,
    network_tip::NetworkTip,
    non_zero_int::NonZeroInt,
    nonce::{Nonce, parse_nonce},
    operational_cert::{self, OperationalCert},
    orphan_proposal::{self, OrphanProposal},
    output_reference::OutputReference,
    peer::{AddressScope, DnsName, DnsNameError, Peer, PeerCandidate, PeerCandidateParseError, PeerError},
    plutus_data::{self, MemoizedPlutusData, PlutusData, PlutusDataSet, PlutusDatums},
    plutus_script::PlutusScript,
    plutus_version::{IsKnownPlutusVersion, KnownPlutusVersion, PlutusVersion, reify_plutus_version},
    point::Point,
    pool_id::PoolId,
    pool_metadata::{self, PoolMetadata},
    pool_params::PoolParams,
    pool_voting_thresholds::{self, PoolVotingThresholds},
    positive_coin::PositiveCoin,
    positive_rational_number::PositiveRationalNumber,
    pots::{self, Pots},
    proposal::Proposal,
    proposal_enum::{self, ProposalEnum},
    proposal_id::{self, ProposalId},
    proposal_pointer::ProposalPointer,
    proposal_slim::{self, ProposalSlim},
    proposal_state::ProposalState,
    proposals::Proposals,
    proposals_roots::{self, ProposalsRoots, ProposalsRootsRc},
    protocol_parameters::{
        self, MAINNET_DEFAULT_PROTOCOL_PARAMETERS, PREPROD_DEFAULT_PROTOCOL_PARAMETERS,
        PREVIEW_DEFAULT_PROTOCOL_PARAMETERS, ProtocolParameters,
    },
    protocol_parameters_update::{self, ProtocolParamUpdate, display_protocol_parameters_update},
    protocol_version::{
        self, MajorProtocolVersion, PROTOCOL_VERSION_8, PROTOCOL_VERSION_9, PROTOCOL_VERSION_10, PROTOCOL_VERSION_11,
        PROTOCOL_VERSION_12, ProtocolVersion, ProtocolVersionTooOld,
    },
    ratification_status::{self, RatificationStatus},
    rational_number::{self, RationalNumber, SafeRatio, floor_to_lovelace, into_safe_ratio, safe_ratio},
    raw_block::{RawBlock, extract_block_header_cbor},
    redeemer::{self, Redeemer},
    redeemer_key::{self, RedeemerKey},
    redeemer_tag::{self, RedeemerTag},
    redeemer_value::RedeemerValue,
    redeemers::{PlutusRedeemers, RedeemerEntry, Redeemers},
    reference_inputs::ReferenceInputs,
    relay::{self, Relay},
    required_script::RequiredScript,
    required_signers::RequiredSigners,
    reward::Reward,
    reward_account::{MalformedRewardAccount, PlutusWithdrawals, RewardAccount},
    reward_kind::RewardKind,
    script_context::ScriptContext,
    script_info::{ScriptInfo, ScriptPurpose},
    script_integrity_data::{ScriptIntegrityData, compute_script_integrity_hash},
    slot::{Slot, SlotArithmeticError},
    software_tag::{
        AmaruTag, AmaruTagError, Payload, PayloadError, ProducerId, ProducerIdError, ReleaseDay, ReleaseDayError,
        SoftwareTag, SoftwareTagError,
    },
    stake_entry::{self, StakeEntry},
    time_range::TimeRange,
    transaction::{BlockTransaction, Transaction},
    transaction_body::TransactionBody,
    transaction_id::TransactionId,
    transaction_input::{self, TransactionInput},
    transaction_pointer::TransactionPointer,
    transaction_ref::TransactionRef,
    treasury_delta::TreasuryDelta,
    treasury_expansion_rate::TreasuryExpansionRate,
    tx_info::{TxInfo, TxInfoTranslationError},
    unit_rational_number::UnitRationalNumber,
    utxos::Utxos,
    validity_interval::ValidityInterval,
    value::{self, CurrencySymbol, Mint, PlutusMint, Value},
    verification_key::VerificationKey,
    verification_key_witness::{InvalidEd25519Signature, VerificationKeyWitness, verify_ed25519_signature},
    vote::Vote,
    voter::Voter,
    voter_kind::VoterKind,
    voting_procedure::{PlutusVotes, VotingProcedure},
    voting_procedures::VotingProcedures,
    vrf_cert::VrfCert,
    withdrawals::Withdrawals,
    witness_set::WitnessSet,
};
#[cfg(any(test, feature = "test-utils"))]
pub use cardano::{
    header::{HeaderParams, any_headers_chain, any_headers_chain_with_root, make_header, make_header_with_op_cert_seq},
    memoized::OutputFormat,
    native_script::Depth,
    transaction_pointer::SlotUpperBound,
    vote::{VOTE_ABSTAIN, VOTE_NO, VOTE_YES, any_vote_ref},
};
