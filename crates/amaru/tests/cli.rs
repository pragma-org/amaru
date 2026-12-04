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

#![cfg(unix)]

use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, TcpListener},
    process::Output,
    thread,
    time::Duration,
};

use amaru_kernel::{ProtocolVersion, Transaction, cbor};
use assert_cmd::{Command, cargo::cargo_bin};
use tempfile::TempDir;

fn run_under_low_fd_limit(color: &str) -> anyhow::Result<Output> {
    let root = TempDir::new()?;
    let ledger_dir = root.path().join("ledger.preprod.db");
    std::fs::create_dir(&ledger_dir)?;
    let chain_dir = root.path().join("chain.preprod.db");
    std::fs::create_dir(&chain_dir)?;
    let amaru = cargo_bin("amaru");

    let mut command = Command::new("sh");
    command
        .arg("-c")
        .arg("ulimit -n 256; exec \"$@\"")
        .arg("sh")
        .arg(amaru)
        .arg("--color")
        .arg(color)
        .arg("node")
        .arg("run")
        .arg("--peer")
        .arg("127.0.0.1:65532")
        .arg("--db-ledger")
        .arg(&ledger_dir)
        .arg("--db-chain")
        .arg(&chain_dir)
        .env("AMARU_NETWORK", "preprod")
        .timeout(Duration::from_secs(15));

    Ok(command.output()?)
}

fn combined_output(output: &Output) -> Vec<u8> {
    let mut bytes = output.stdout.clone();
    bytes.extend_from_slice(&output.stderr);
    bytes
}

fn contains_ansi_escape(bytes: &[u8]) -> bool {
    bytes.windows(2).any(|window| window == b"\x1b[")
}

#[test]
fn explains_fd_limit_is_too_low() -> anyhow::Result<()> {
    let output = run_under_low_fd_limit("never")?;
    let rendered = combined_output(&output);
    let rendered = String::from_utf8_lossy(&rendered);

    assert!(!output.status.success());
    assert!(rendered.contains("Increase the limit for open files before starting Amaru"), "got {}", rendered);

    Ok(())
}

#[test]
fn no_color_when_color_is_never() -> anyhow::Result<()> {
    let output = run_under_low_fd_limit("never")?;
    let rendered = combined_output(&output);

    assert!(!output.status.success());
    assert!(
        !contains_ansi_escape(&rendered),
        "found ANSI escape codes in output:\n{}",
        String::from_utf8_lossy(&rendered)
    );

    Ok(())
}

#[test]
fn color_when_color_is_always() -> anyhow::Result<()> {
    let output = run_under_low_fd_limit("always")?;
    let rendered = combined_output(&output);

    assert!(!output.status.success());
    assert!(
        contains_ansi_escape(&rendered),
        "expected ANSI escape codes in output but found none:\n{}",
        String::from_utf8_lossy(&rendered)
    );

    Ok(())
}

fn amaru_help(args: &[&str]) -> anyhow::Result<String> {
    let amaru = cargo_bin("amaru");
    let mut command = Command::new(amaru);
    for arg in args {
        command.arg(arg);
    }
    command.arg("--help");
    command.env("NO_COLOR", "true");
    let output = command.output()?;
    assert!(output.status.success(), "amaru {} --help failed", args.join(" "));
    Ok(String::from_utf8(output.stdout)?)
}

#[test]
fn top_level_help_shows_visible_commands() -> anyhow::Result<()> {
    let help = amaru_help(&[])?;
    assert!(help.contains("node"), "top-level help should show 'node'");
    assert!(help.contains("pool"), "top-level help should show 'pool'");
    assert!(help.contains("snapshot"), "top-level help should show 'snapshot'");
    assert_eq!(help.contains("mithril"), cfg!(feature = "mithril"));
    assert!(!help.contains("dev"), "top-level help should NOT show hidden 'dev'");
    assert!(!help.contains("dump-chain-db"), "top-level help should NOT show legacy commands");
    assert!(!help.contains("remove-validation-status"), "top-level help should NOT show legacy commands");
    Ok(())
}

#[test]
fn transaction_submit_without_wait_uses_the_submit_url() -> anyhow::Result<()> {
    let dir = TempDir::new()?;
    let transaction = dir.path().join("signed.cbor");
    let bytes = hex::decode("84a3008001800200a0f5f6")?;
    std::fs::write(&transaction, &bytes)?;
    let tx: Transaction = cbor::from_cbor_no_leftovers_with(&bytes, &mut ProtocolVersion::default())?;
    let id = tx.tx_id();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let url = format!("http://{}/api/submit/tx", listener.local_addr()?);
    let server = thread::spawn(move || -> std::io::Result<()> {
        let (socket, _) = listener.accept()?;
        socket.set_read_timeout(Some(Duration::from_secs(5)))?;
        let mut socket = BufReader::new(socket);
        let mut headers = String::new();
        while !headers.ends_with("\r\n\r\n") {
            assert_ne!(socket.read_line(&mut headers)?, 0);
        }
        assert!(headers.starts_with("POST /api/submit/tx "));
        assert!(headers.to_ascii_lowercase().contains("content-type: application/cbor\r\n"));
        let mut received = vec![0; bytes.len()];
        socket.read_exact(&mut received)?;
        assert_eq!(received, bytes);
        let body = format!("\"{id}\"");
        write!(
            socket.get_mut(),
            "HTTP/1.1 202 Accepted\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )?;
        Ok(())
    });
    let output = Command::new(cargo_bin("amaru"))
        .args(["transaction", "submit", "--submit-url", &url, "--transaction"])
        .arg(&transaction)
        .arg("--db-chain")
        .arg(dir.path().join("missing-chain"))
        .arg("--db-ledger")
        .arg(dir.path().join("missing-ledger"))
        .env_remove("AMARU_NETWORK")
        .env_remove("AMARU_SUBMIT_WAIT")
        .timeout(Duration::from_secs(5))
        .assert()
        .success();
    let confirmation: serde_json::Value = serde_json::from_slice(&output.get_output().stdout)?;
    assert_eq!(confirmation, serde_json::json!({ "transaction_id": id }));
    assert!(!dir.path().join("missing-chain").exists());
    assert!(!dir.path().join("missing-ledger").exists());
    server.join().unwrap()?;
    Ok(())
}

#[test]
#[cfg(feature = "mithril")]
fn mithril_sync_help_shows_all_options() -> anyhow::Result<()> {
    let help = amaru_help(&["mithril", "sync"])?;
    assert!(help.contains("--network"), "mithril sync should accept --network");
    assert!(help.contains("--db-ledger"), "mithril sync should accept --db-ledger");
    assert!(help.contains("--db-chain"), "mithril sync should accept --db-chain");
    assert!(help.contains("--snapshots"), "mithril sync should accept --snapshots");
    assert!(help.contains("--until-slot"), "mithril sync should accept --until-slot");
    assert!(help.contains("--max-blocks"), "mithril sync should accept --max-blocks");
    Ok(())
}

#[test]
fn removed_dev_ledger_command_is_rejected() -> anyhow::Result<()> {
    let amaru = cargo_bin("amaru");
    let output = Command::new(amaru).args(["dev", "ledger", "--help"]).env("NO_COLOR", "true").output()?;
    assert!(!output.status.success(), "removed 'dev ledger' command should be rejected");
    let stderr = String::from_utf8(output.stderr)?;
    assert!(stderr.contains("unrecognized subcommand 'ledger'"), "got {stderr}");
    Ok(())
}

#[test]
fn node_help_shows_subcommands() -> anyhow::Result<()> {
    let help = amaru_help(&["node"])?;
    assert!(help.contains("run"), "node help should show 'run'");
    assert!(help.contains("bootstrap"), "node help should show 'bootstrap'");
    assert!(help.contains("rollback"), "node help should show 'rollback'");
    assert!(help.contains("rm"), "node help should show 'rm'");
    Ok(())
}

#[test]
fn node_rollback_help_shows_targets() -> anyhow::Result<()> {
    let help = amaru_help(&["node", "rollback"])?;
    assert!(help.contains("--immutable-tip"), "rollback should accept --immutable-tip");
    assert!(help.contains("--epoch"), "rollback should accept --epoch");
    assert!(help.contains("--network"), "rollback should accept --network");
    assert!(help.contains("--db-chain"), "rollback should accept --db-chain");
    assert!(help.contains("--db-ledger"), "rollback should accept --db-ledger");
    Ok(())
}

#[test]
fn snapshot_help_shows_subcommands() -> anyhow::Result<()> {
    let help = amaru_help(&["snapshot"])?;
    let has_create = help.lines().any(|line| line.split_whitespace().next() == Some("create"));
    assert_eq!(has_create, cfg!(feature = "mithril"));
    Ok(())
}

#[test]
fn dev_help_shows_subcommands() -> anyhow::Result<()> {
    let help = amaru_help(&["dev"])?;
    assert!(help.contains("chain"), "dev help should show 'chain'");
    assert!(help.contains("env"), "dev help should show 'env'");
    assert!(!help.contains("ledger"), "dev help should NOT show removed 'ledger'");
    assert!(help.contains("traces"), "dev help should show 'traces'");
    Ok(())
}

#[test]
fn dev_chain_help_shows_subcommands() -> anyhow::Result<()> {
    let help = amaru_help(&["dev", "chain"])?;
    assert!(help.contains("dump"), "dev chain help should show 'dump'");
    assert!(help.contains("clear-invalid"), "dev chain help should show 'clear-invalid'");
    assert!(help.contains("fetch"), "dev chain help should show 'fetch'");
    assert!(help.contains("migrate"), "dev chain help should show 'migrate'");
    assert!(help.contains("remove"), "dev chain help should show 'remove'");
    Ok(())
}

#[test]
fn dev_traces_help_shows_subcommands() -> anyhow::Result<()> {
    let help = amaru_help(&["dev", "traces"])?;
    assert!(help.contains("dump"), "dev traces help should show 'dump'");
    Ok(())
}

#[test]
fn node_run_help_uses_canonical_option_names() -> anyhow::Result<()> {
    let node_run_help = amaru_help(&["node", "run"])?;
    assert!(node_run_help.contains("--network"), "node run should accept --network");
    assert!(node_run_help.contains("--peers-listen-on"), "node run should accept --peers-listen-on");
    assert!(
        node_run_help.contains("--peers-ephemeral-outbound-port"),
        "node run should accept --peers-ephemeral-outbound-port"
    );
    assert!(node_run_help.contains("--peer"), "node run should accept --peer");
    assert!(node_run_help.contains("--peers-snapshot"), "node run should accept --peers-snapshot");
    assert!(node_run_help.contains("AMARU_PEERS_SNAPSHOT"), "node run should show AMARU_PEERS_SNAPSHOT");
    assert!(node_run_help.contains("--software-tag"), "node run should accept --software-tag");
    assert!(!node_run_help.contains("--software-tag-off"), "node run help should hide --software-tag-off");
    assert!(!node_run_help.contains("--listen-address"), "node run help should hide deprecated aliases");
    assert!(!node_run_help.contains("--peer-address"), "node run help should hide deprecated aliases");
    assert!(!node_run_help.contains("--peer-snapshot"), "node run help should hide deprecated aliases");
    Ok(())
}

#[test]
fn removed_legacy_commands_are_rejected() -> anyhow::Result<()> {
    let amaru = cargo_bin("amaru");
    for command in [
        "run",
        "daemon",
        "bootstrap",
        "reset-to-epoch",
        "create-snapshots",
        "dump-chain-db",
        "remove-validation-status",
        "fetch-chain-headers",
        "migrate-chain-db",
        "remove-chain",
        "dump-traces-schema",
    ] {
        let output = Command::new(&amaru).args([command, "--help"]).output()?;
        assert!(!output.status.success(), "legacy `{command}` command should be rejected");
    }
    Ok(())
}

#[test]
fn renamed_environment_variables_are_mapped_without_overriding_canonical_values() -> anyhow::Result<()> {
    let amaru = cargo_bin("amaru");
    let legacy_ledger = "/tmp/amaru-legacy-ledger";
    let canonical_ledger = "/tmp/amaru-canonical-ledger";

    let output = Command::new(&amaru)
        .args(["node", "run"])
        .env("AMARU_NETWORK", "preprod")
        .env("AMARU_LEDGER_DIR", legacy_ledger)
        .env_remove("AMARU_DB_LEDGER")
        .output()?;
    let rendered_bytes = combined_output(&output);
    let rendered = String::from_utf8_lossy(&rendered_bytes);
    assert!(!output.status.success());
    assert!(rendered.contains(legacy_ledger), "legacy environment variable was not mapped: {rendered}");

    let output = Command::new(&amaru)
        .args(["node", "run"])
        .env("AMARU_NETWORK", "preprod")
        .env("AMARU_LEDGER_DIR", legacy_ledger)
        .env("AMARU_DB_LEDGER", canonical_ledger)
        .output()?;
    let rendered_bytes = combined_output(&output);
    let rendered = String::from_utf8_lossy(&rendered_bytes);
    assert!(!output.status.success());
    assert!(rendered.contains(canonical_ledger), "canonical environment variable did not win: {rendered}");
    assert!(!rendered.contains(legacy_ledger), "legacy environment variable unexpectedly won: {rendered}");

    Ok(())
}

#[test]
fn color_option_accepts_all_variants() -> anyhow::Result<()> {
    let amaru = cargo_bin("amaru");
    for variant in &["auto", "always", "never", "on", "off"] {
        let mut command = Command::new(&amaru);
        command.arg("--color").arg(variant).arg("--help");
        let output = command.output()?;
        assert!(output.status.success(), "amaru --color {variant} --help should succeed");
    }
    Ok(())
}

#[test]
fn legacy_global_log_otlp_option_accepts_signals() -> anyhow::Result<()> {
    let amaru = cargo_bin("amaru");
    let output = Command::new(amaru).args(["--with-open-telemetry=traces,logs", "node", "run", "--help"]).output()?;

    assert!(output.status.success(), "legacy global --with-open-telemetry should accept signals");
    Ok(())
}

#[test]
fn node_run_log_otlp_option_accepts_signals() -> anyhow::Result<()> {
    let amaru = cargo_bin("amaru");
    let output = Command::new(amaru).args(["node", "run", "--log-otlp=traces,logs", "--help"]).output()?;

    assert!(output.status.success(), "node run --log-otlp should accept signals");
    Ok(())
}

#[test]
fn node_run_log_otlp_keeps_boolean_environment_values() -> anyhow::Result<()> {
    let amaru = cargo_bin("amaru");
    for value in ["true", "false"] {
        let output =
            Command::new(&amaru).args(["node", "run", "--help"]).env("AMARU_WITH_OPEN_TELEMETRY", value).output()?;

        assert!(output.status.success(), "AMARU_WITH_OPEN_TELEMETRY={value} should be accepted by node run");
    }
    Ok(())
}

#[test]
fn no_short_options_on_dump_chain_db() -> anyhow::Result<()> {
    let help = amaru_help(&["dev", "chain", "dump"])?;
    assert!(!help.contains("  -H"), "dump should not have -H short option");
    assert!(!help.contains("  -B"), "dump should not have -B short option");
    assert!(help.contains("--headers"), "dump should have --headers long option");
    assert!(help.contains("--blocks"), "dump should have --blocks long option");
    Ok(())
}
