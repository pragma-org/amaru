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
    collections::{BTreeMap, BTreeSet},
    fmt::Display,
};

use minicbor::decode;

use crate::{
    AcknowledgedFailure, Category, TestConfiguration, TestKey, TestOutcome, drop_optional_set_tags, error_class,
    forgives_metadata_order, forgives_optional_set_tags, normalize_shape, sort_metadata_labels,
};

/// Rules for data types whose bytes are hashed.
///
/// For those rules we check that a re-encoding of the original bytes is equal to the input bytes
/// used for decoding.
///
/// This serves two purposes:
///
///  1. When transferring transactions to other nodes, this makes sure that the transaction hash still matches the encoded data.
///  2. Script data verification: the TransactionBody::script_data_hash is recomputed over the WitnessSet members
///     and we check that the computed value matches the one on the transaction. In order to recompute correctly
///     we need to keep the original bytes around.
///
const MATCHES_INPUT_BYTES: &[&str] = &["transaction-body", "native-script", "plutus-data", "redeemers"];

/// Rules whose re-encoding must reproduce the corpus reference exactly, with no normalisation.
///
/// The Haskell node performs a KES verification over a block header by computing it over a re-encoding
/// of the header body attributes. Hence Amaru must do the same and make sure that its HeaderBody encoding
/// matching exactly the one done by the Haskell node regardless of the input data (definite vs indefinite for example).
const MATCHES_EXPECTED_BYTES: &[&str] = &["header-body"];

/// Recorded when amaru decodes a sample that should be rejected.
const DECODED_BUT_SHOULD_BE_REJECTED: &str = "decoded successfully, should be rejected";

/// Recorded when amaru re-encodes a sample into bytes the reference does not agree with.
const RE_ENCODING_DIFFERS: &str = "re-encoding differs from the cbor reference";

/// The reason of a failure while decoding a sample, including a sample decoded when it should be rejected.
///
/// The `decode: ` prefix is the category the dataset report format gives such a failure.
fn decode_failure(message: impl Display) -> String {
    format!("decode: {message}")
}

/// The reason of a failure while re-encoding a sample, or comparing its re-encoding to the reference.
///
/// The `encode: ` prefix is the category the dataset report format gives such a failure.
fn encode_failure(message: impl Display) -> String {
    format!("encode: {message}")
}

/// A column of the report: what a sample is expected to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Column {
    /// A valid sample that must decode and re-encode as expected.
    Decoded,
    /// A generated invalid sample that must be rejected.
    Rejected,
    /// A malformed sample that must be rejected.
    Zapped,
}

impl Column {
    /// The column that a sample counts in.
    fn of(key: &TestKey) -> Self {
        match key.category() {
            Category::Valid | Category::ManualValid => Column::Decoded,
            Category::InvalidGenerated | Category::ManualInvalid => Column::Rejected,
            Category::Zapped(_) => Column::Zapped,
        }
    }
}

/// The results of a test run, including the failures and the per-rule outcomes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TestResults {
    /// Every sample the run executed, whether or not the corpus states an expectation for it.
    pub samples: BTreeSet<TestKey>,
    /// Failure by test sample
    pub failures: BTreeMap<TestKey, String>,
    /// Aggregate failure by rule
    pub per_rule: BTreeMap<String, TestOutcome>,
    /// The unacknowledged failures, as a list of `(rule, class)` pairs.
    /// This is updated after all the rules have been checked.
    pub unacknowledged: Vec<(String, String)>,
    /// The failing samples whose cause is acknowledged.
    /// This is updated after all the rules have been checked.
    pub acknowledged_samples: BTreeSet<TestKey>,
    /// The acknowledged failures that are no longer observed in the current run.
    pub stale: Vec<AcknowledgedFailure>,
}

impl TestResults {
    pub fn new() -> Self {
        Self::default()
    }

    /// The test run is successful if there is no failure for any test key.
    pub fn is_successful(&self) -> bool {
        self.failures.is_empty()
    }

    /// Return the outcome a specific rule for detailed reporting
    pub fn get_test_outcome(&self, rule: &str) -> TestOutcome {
        self.per_rule.get(rule).cloned().unwrap_or(TestOutcome::default())
    }

    /// The per-rule outcomes summed into a single outcome for the whole run.
    pub fn totals(&self) -> TestOutcome {
        let mut totals = TestOutcome::default();
        for outcome in self.per_rule.values() {
            totals.merge(outcome.clone());
        }
        totals
    }

    /// The mark for a count of samples that behaved as expected: `✅` if all did, `❓` if some did not
    /// but every such sample has an acknowledged cause, `❌` otherwise.
    ///
    /// The count is for one column of one rule, or for one column of the whole run when `rule` is `None`.
    pub fn mark(&self, rule: Option<&str>, column: Column, actual: usize, expected: usize) -> &'static str {
        if actual == expected {
            return "✅";
        }
        let mut failing =
            self.failures.keys().filter(|key| rule.is_none_or(|rule| key.rule() == rule) && Column::of(key) == column);
        if failing.clone().next().is_some() && failing.all(|key| self.acknowledged_samples.contains(key)) {
            "❓"
        } else {
            "❌"
        }
    }

    /// Total number of samples executed, including both generated and zapped samples.
    pub fn total(&self) -> usize {
        self.per_rule.values().map(|t| t.generated_total + t.zap_must_be_rejected_expected).sum()
    }

    /// Append the results of another run to this one, merging the failures and per-rule outcomes.
    pub fn append(&mut self, other: TestResults) {
        self.samples.extend(other.samples);
        self.failures.extend(other.failures);
        for (rule, outcome) in other.per_rule {
            self.per_rule.entry(rule).or_default().merge(outcome);
        }
    }

    /// Update the test results with the outcome of a single test sample.
    pub fn update(
        &mut self,
        test_key: &TestKey,
        decoded_bytes: &[u8],
        actual_cbor: Result<Vec<u8>, decode::Error>,
        expected_cbor: Option<Vec<u8>>,
    ) -> anyhow::Result<()> {
        self.samples.insert(test_key.clone());

        let rule = test_key.rule();
        let outcome = self.per_rule.entry(rule.into()).or_default();
        match test_key.category() {
            Category::Valid | Category::ManualValid => {
                let Some(expected) = expected_cbor else {
                    anyhow::bail!("no reference bytes for the valid sample {test_key}");
                };
                outcome.generated_total += 1;
                outcome.generated_decoded_reencoded_expected += 1;
                match actual_cbor {
                    Ok(re_encoded) => {
                        // A type that replays what it read is held to the sample, a type whose encoding the
                        // ledger re-derives is held to the reference, and every other type is held to the
                        // reference once the shape of its containers and strings has been normalised away.
                        let (reference, agrees) = if MATCHES_INPUT_BYTES.contains(&rule) {
                            (decoded_bytes, re_encoded == decoded_bytes)
                        } else if MATCHES_EXPECTED_BYTES.contains(&rule) {
                            (expected.as_slice(), re_encoded == expected)
                        } else {
                            let agrees = re_encoded == expected || agrees_in_shape(rule, &re_encoded, &expected)?;
                            (expected.as_slice(), agrees)
                        };
                        if agrees {
                            outcome.generated_decoded_reencoded_actual += 1;
                        } else {
                            self.failures.insert(
                                test_key.clone(),
                                encode_failure(format!(
                                    "{RE_ENCODING_DIFFERS}\n\nexpected\n\n{}\n\ngot\n\n{}\n\n",
                                    hex::encode(reference),
                                    hex::encode(&re_encoded)
                                )),
                            );
                        }
                    }
                    Err(e) => {
                        self.failures.insert(test_key.clone(), decode_failure(e));
                    }
                }
            }
            Category::InvalidGenerated | Category::ManualInvalid => {
                outcome.generated_total += 1;
                outcome.generated_must_be_rejected_expected += 1;
                if actual_cbor.is_err() {
                    outcome.generated_must_be_rejected_actual += 1;
                } else {
                    self.failures.insert(test_key.clone(), decode_failure(DECODED_BUT_SHOULD_BE_REJECTED));
                }
            }
            Category::Zapped(_) => {
                outcome.zap_must_be_rejected_expected += 1;
                if actual_cbor.is_err() {
                    outcome.zap_must_be_rejected_actual += 1;
                } else {
                    self.failures.insert(test_key.clone(), decode_failure(DECODED_BUT_SHOULD_BE_REJECTED));
                }
            }
        }
        Ok(())
    }

    /// Mark some failures as acknowledged, and record any stale acknowledgements that are no longer observed in this run.
    pub fn acknowledge_failures(&mut self, test_configuration: &TestConfiguration) {
        // The distinct `(rule, class)` pairs the run produced, which is what acknowledgements are matched against.
        let observed: BTreeSet<(String, String)> =
            self.failures.iter().map(|(key, reason)| (key.rule().to_string(), error_class(reason))).collect();
        let acknowledged = test_configuration.acknowledged_failures();
        let corpus = test_configuration.corpus().to_string();

        self.acknowledged_samples = self
            .failures
            .iter()
            .filter(|(key, reason)| acknowledged.contains(&corpus, key.rule(), &error_class(reason)))
            .map(|(key, _)| key.clone())
            .collect();

        self.unacknowledged =
            observed.iter().filter(|(rule, class)| !acknowledged.contains(&corpus, rule, class)).cloned().collect();

        // Only collect stale acknowledgements if no filter is applied, otherwise the stale list would be incomplete and misleading.
        self.stale =
            if test_configuration.filter().is_none() { acknowledged.stale(&corpus, &observed) } else { Vec::new() };
    }
}

/// Whether a re-encoding says the same thing as the reference, once the differences the format allows are
/// rewritten away.
fn agrees_in_shape(rule: &str, re_encoded: &[u8], expected: &[u8]) -> anyhow::Result<bool> {
    Ok(rewrite_what_is_forgiven(rule, re_encoded)? == rewrite_what_is_forgiven(rule, expected)?)
}

/// Rewrite away every difference the format allows: the shape of each container and string, the set tag a
/// witness set field may or may not carry, and the order of the labels in a metadata map.
fn rewrite_what_is_forgiven(rule: &str, bytes: &[u8]) -> anyhow::Result<Vec<u8>> {
    let bytes = normalize_shape(bytes)?;

    // The set tag #6.258 is optional on the fields of a witness set below protocol version 12.
    let bytes = if forgives_optional_set_tags(rule) { drop_optional_set_tags(rule, &bytes)? } else { bytes };

    // The node replays the bytes it read for metadata, where amaru rebuilds them in label order.
    let bytes = if forgives_metadata_order(rule) { sort_metadata_labels(rule, &bytes)? } else { bytes };

    Ok(bytes)
}
