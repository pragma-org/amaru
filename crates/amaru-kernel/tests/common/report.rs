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
    collections::BTreeMap,
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::Context;

use crate::{Column, TestConfiguration, TestKey, TestResults, check_commit, dataset_commit};

/// Report the results of a test run to both JSON (if configured) and the console.
pub fn report(test_configuration: &TestConfiguration, test_results: &TestResults) -> anyhow::Result<()> {
    report_json(test_configuration, test_results)?;
    report_console(test_configuration, test_results)?;
    Ok(())
}

/// Report the results of a test run to the console:
///
fn report_console(test_configuration: &TestConfiguration, test_results: &TestResults) -> anyhow::Result<()> {
    let stale = &test_results.stale;
    let unacknowledged = &test_results.unacknowledged;

    if !stale.is_empty() {
        eprintln!();
        if stale.len() == 1 {
            eprintln!("1 acknowledged failure no longer occurs; delete it from");
        } else {
            eprintln!("{} acknowledged failures no longer occur; delete them from", stale.len());
        }
        eprintln!("{}:", test_configuration.acknowledged_failures_file().display());
        for entry in stale {
            eprintln!("  {entry}");
        }
    }

    if !unacknowledged.is_empty() {
        eprintln!();
        if unacknowledged.len() == 1 {
            eprintln!("1 failure is not acknowledged:");
        } else {
            eprintln!("{} failures are not acknowledged:", unacknowledged.len());
        }
        for (rule, class) in unacknowledged {
            eprintln!("  {rule} / {class}");
        }
    }

    if !test_results.failures.is_empty() {
        eprintln!();
        print_failure_causes(test_configuration, test_results);
        print_summary(test_configuration, test_results);
    }
    Ok(())
}

/// Print one entry per defect, grouped the way acknowledgements are keyed so that the console names
/// exactly what a declaration in the acknowledged failures has to say.
fn print_failure_causes(test_configuration: &TestConfiguration, test_results: &TestResults) {
    let mut causes: BTreeMap<(&str, String), (&TestKey, &String, usize)> = BTreeMap::new();
    for (key, reason) in &test_results.failures {
        causes
            .entry((key.rule(), error_class(reason)))
            .and_modify(|(_, _, count)| *count += 1)
            .or_insert((key, reason, 1));
    }

    eprintln!();
    eprintln!("----------------------------------------------------------------------------");
    eprintln!(
        "FAILURE CAUSES for cbor dataset {} (protocol version {})",
        test_configuration.corpus(),
        test_configuration.protocol_version()
    );
    eprintln!("----------------------------------------------------------------------------");
    eprintln!();
    for ((rule, class), (example, reason, count)) in causes {
        let t = test_results.get_test_outcome(rule);
        eprintln!("{count:>3} samples failed in rule '{rule}' with class '{class}'");
        eprintln!("  example sample: {example}");
        eprintln!("  reason: {reason}");
        eprintln!();
        eprintln!(
            "rule summary:\n  decoded and re-encoded ok {}/{}\n  generated rejected ok     {}/{}\n  zapped rejected ok        {}/{}",
            t.generated_decoded_reencoded_actual,
            t.generated_decoded_reencoded_expected,
            t.generated_must_be_rejected_actual,
            t.generated_must_be_rejected_expected,
            t.zap_must_be_rejected_actual,
            t.zap_must_be_rejected_expected
        );
        eprintln!();
    }
}

fn print_summary(test_configuration: &TestConfiguration, test_results: &TestResults) {
    let totals = test_results.totals();
    let generated_total = totals.generated_total;
    let generated_decoded_reencoded_actual = totals.generated_decoded_reencoded_actual;
    let generated_decoded_reencoded_expected = totals.generated_decoded_reencoded_expected;
    let check_generated_decoded_reencoded = test_results.mark(
        None,
        Column::Decoded,
        generated_decoded_reencoded_actual,
        generated_decoded_reencoded_expected,
    );
    let generated_must_be_rejected_actual = totals.generated_must_be_rejected_actual;
    let generated_must_be_rejected_expected = totals.generated_must_be_rejected_expected;
    let check_generated_must_be_rejected = test_results.mark(
        None,
        Column::Rejected,
        generated_must_be_rejected_actual,
        generated_must_be_rejected_expected,
    );
    let zap_must_be_rejected_actual = totals.zap_must_be_rejected_actual;
    let zap_must_be_rejected_expected = totals.zap_must_be_rejected_expected;
    let check_zap_must_be_rejected =
        test_results.mark(None, Column::Zapped, zap_must_be_rejected_actual, zap_must_be_rejected_expected);

    eprintln!();
    eprintln!("----------------------------------------------------------------------------");
    eprintln!(
        "SUMMARY for cbor dataset {} (protocol version {})",
        test_configuration.corpus(),
        test_configuration.protocol_version()
    );
    eprintln!("----------------------------------------------------------------------------");
    eprintln!();
    eprintln!("generated samples           {generated_total} ");
    eprintln!();
    eprintln!(
        "generated samples decoded   {generated_decoded_reencoded_actual}/{generated_decoded_reencoded_expected} {check_generated_decoded_reencoded}"
    );
    eprintln!("re-encoded as expected");
    eprintln!();
    eprintln!(
        "generated samples rejected  {generated_must_be_rejected_actual}/{generated_must_be_rejected_expected} {check_generated_must_be_rejected}"
    );
    eprintln!("as expected");
    eprintln!();
    eprintln!(
        "malformed samples rejected  {zap_must_be_rejected_actual}/{zap_must_be_rejected_expected} {check_zap_must_be_rejected}"
    );
    eprintln!("as expected ");
    eprintln!();
}

/// Print the outcome of every rule. It comes last in the report, after the failures.
pub fn report_by_rule(test_results: &TestResults) {
    if test_results.failures.is_empty() {
        return;
    }
    eprintln!();
    eprintln!("----------------------------------------------------------------------------");
    eprintln!("BY RULE ");
    eprintln!("----------------------------------------------------------------------------");
    eprintln!();
    let rule_column =
        test_results.per_rule.keys().map(|rule| rule.chars().count()).max().unwrap_or(0).max(RULE_HEADER.len());
    eprintln!(
        "{RULE_HEADER:<rule_column$}  {:^COUNT_COLUMN$}  {:^COUNT_COLUMN$}  {:^COUNT_COLUMN$}",
        "decoded and", "generated", "zapped"
    );
    eprintln!(
        "{:<rule_column$}  {:^COUNT_COLUMN$}  {:^COUNT_COLUMN$}  {:^COUNT_COLUMN$}",
        "", "re-encoded ok", "rejected ok", "rejected ok"
    );
    eprintln!();
    for (rule, t) in &test_results.per_rule {
        eprintln!(
            "{rule:<rule_column$}  {}  {}  {}",
            counts(
                test_results.mark(
                    Some(rule),
                    Column::Decoded,
                    t.generated_decoded_reencoded_actual,
                    t.generated_decoded_reencoded_expected
                ),
                t.generated_decoded_reencoded_actual,
                t.generated_decoded_reencoded_expected
            ),
            counts(
                test_results.mark(
                    Some(rule),
                    Column::Rejected,
                    t.generated_must_be_rejected_actual,
                    t.generated_must_be_rejected_expected
                ),
                t.generated_must_be_rejected_actual,
                t.generated_must_be_rejected_expected
            ),
            counts(
                test_results.mark(
                    Some(rule),
                    Column::Zapped,
                    t.zap_must_be_rejected_actual,
                    t.zap_must_be_rejected_expected
                ),
                t.zap_must_be_rejected_actual,
                t.zap_must_be_rejected_expected
            )
        );
    }
}

/// Heading of the column naming the rule, and the narrowest that column is ever printed.
const RULE_HEADER: &str = "rule";

/// Display width of a count column. One wider than the string `counts` builds, because the check mark
/// is a single character that the terminal gives two columns to.
const COUNT_COLUMN: usize = 14;

/// One `actual/expected ✅` cell of the by-rule table, padded so that every cell is the same width.
fn counts(mark: &str, actual: usize, expected: usize) -> String {
    format!("{actual:>5}/{expected:<5} {mark}")
}

/// The file the run writes its results to, named the way the dataset names a report of its own.
const REPORT_FILE: &str = "amaru-latest.json";

/// The version of the dataset's report format that `report_json` writes.
const REPORT_VERSION: &str = "2";

/// Write the report in the format of the dataset, `schema/report.schema.json` in
/// <https://github.com/r2rationality/cardano-cbor-dataset>: the era, commits and protocol version of the run, and the
/// outcome of every sample, `true` or the reason of its failure.
///
/// Acknowledged failures are reported as failures: the acknowledgements only keep the test green.
#[expect(clippy::expect_used)]
fn report_json(test_configuration: &TestConfiguration, test_results: &TestResults) -> anyhow::Result<()> {
    let Some(directory) = test_configuration.report_directory() else { return Ok(()) };

    let results: BTreeMap<String, serde_json::Value> = test_results
        .samples
        .iter()
        .map(|test_key| {
            let outcome = match test_results.failures.get(test_key) {
                Some(reason) => serde_json::Value::from(reason.as_str()),
                None => serde_json::Value::Bool(true),
            };
            (test_key.corpus_path(), outcome)
        })
        .collect();

    let report = serde_json::json!({
        "version": REPORT_VERSION,
        "generated_at": SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock is before Unix epoch")
            .as_millis() as u64,
        "protocol_version": test_configuration.protocol_version().to_string(),
        "dataset_commit": dataset_commit()?,
        "implementation_commit": implementation_commit()?,
        "results": results,
    });

    std::fs::create_dir_all(directory)?;
    std::fs::write(directory.join(REPORT_FILE), serde_json::to_string_pretty(&report)?)?;
    Ok(())
}

/// The commit of the Amaru code that ran the samples: the `HEAD` of the repository holding this crate.
fn implementation_commit() -> anyhow::Result<String> {
    let output = std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .context("run git rev-parse HEAD")?;
    if !output.status.success() {
        anyhow::bail!("git rev-parse HEAD failed: {}", String::from_utf8_lossy(&output.stderr).trim());
    }
    check_commit(String::from_utf8(output.stdout)?.trim())
}

/// Collapse a decode error into a class label so identical defects group together.
///
/// Only the first line is classified, so a reason that carries a payload on later lines groups with
/// its siblings instead of forming a class of its own. The byte offset is dropped, keeping whatever
/// detail follows it, and long literal values are replaced by `N`. Short digit runs survive so that
/// type widths such as `u64` stay legible. The result is truncated, since some messages embed whole
/// hex dumps that would otherwise swamp the summary.
pub fn error_class(reason: &str) -> String {
    const MAX_WIDTH: usize = 96;
    /// Digit runs at least this long are values (offsets, thresholds), not type widths.
    const LITERAL_DIGITS: usize = 4;
    const AT_POSITION: &str = " at position ";

    let reason = reason.lines().next().unwrap_or_default();

    let without_offset = match reason.find(AT_POSITION) {
        Some(start) => {
            let after = &reason[start + AT_POSITION.len()..];
            let detail = after.find(": ").map(|i| &after[i..]).unwrap_or("");
            format!("{}{}", &reason[..start], detail)
        }
        None => reason.to_string(),
    };

    let mut out = String::with_capacity(without_offset.len());
    let mut digits = String::new();
    for c in without_offset.chars() {
        if c.is_ascii_digit() {
            digits.push(c);
            continue;
        }
        if digits.len() >= LITERAL_DIGITS {
            out.push('N');
        } else {
            out.push_str(&digits);
        }
        digits.clear();
        out.push(c);
    }
    if digits.len() >= LITERAL_DIGITS {
        out.push('N');
    } else {
        out.push_str(&digits);
    }

    if out.chars().count() > MAX_WIDTH {
        out = out.chars().take(MAX_WIDTH).chain(std::iter::once('…')).collect();
    }
    out
}
