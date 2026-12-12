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

mod common;

use amaru_kernel::{PROTOCOL_VERSION_12, protocol_version::PROTOCOL_VERSION_11};
pub use common::*;

/// Conformance against the CBOR corpus published by <https://github.com/r2rationality/cardano-cbor-dataset>.
/// Fetch it with:
/// ```text
/// make fetch-cbor-dataset
/// ```
///
/// If the data is missing, the test just prints a warning.
///
/// Set `AMARU_TEST_CORPUS=conway` or `AMARU_TEST_CORPUS=dijkstra` to test one corpus only.
///
/// Set `AMARU_TEST_REPORT_DIRECTORY=<directory>` to also write the outcome of every sample to a JSON file, in the
/// report format of the dataset, that will be used to report the Amaru node conformance.
#[test]
fn test_cbor_dataset() {
    for protocol_version in [PROTOCOL_VERSION_11, PROTOCOL_VERSION_12] {
        if !is_corpus_selected(corpus_for(protocol_version)).unwrap() {
            continue;
        }
        let Some(test_configuration) = TestConfiguration::create(protocol_version).unwrap() else {
            return;
        };
        let mut test_results = TestResults::new();

        for (rule, round_trip) in RULES {
            let results = check_rule(&test_configuration, rule, round_trip).expect("failed to check the rule");
            test_results.append(results);
        }

        // Don't fail the test if some failures are acknowledged in the acknowledged-failures.toml file.
        test_results.acknowledge_failures(&test_configuration);

        report(&test_configuration, &test_results).expect("failed to report the results");

        // Fail the test if some failures are not acknowledged in the acknowledged-failures.toml file
        // or if some acknowledgements are now obsolete.
        // The table of the rules is printed last, after the failures.
        let failure = unacknowledged_failures(&test_results);
        if let Some(failure) = &failure {
            eprintln!("{failure}");
        }
        report_by_rule(&test_results);
        assert!(failure.is_none(), "the {} corpus does not conform", test_configuration.corpus());
    }
}
