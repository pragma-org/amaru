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
    fs::{self, File, OpenOptions},
    path::{Path, PathBuf},
};

use amaru::lifecycle::{Runnable, RuntimeKind};
use amaru_kernel::{KesPeriod, OperationalCert, VerificationKey, cbor, protocol_version::PROTOCOL_VERSION_12};
use amaru_ouroboros::{
    credentials::{ColdSigningKey, load_cold_signing_key},
    envelope, kes,
};
use anyhow::{Context, ensure};
use tempfile::NamedTempFile;

use super::super::{
    cold::{IssueCounter, check_counter_lock, prepare_counter, recovery_path},
    ensure_absent, prepare_file, sync_parent,
};

/// Create an operational certificate offline and advance its cold key's issue counter.
///
/// Keys, certificates and counters use cardano-cli JSON text envelopes.
/// Existing certificates are never replaced.
/// A persistent COUNTER.lock file serializes Amaru issuers; do not remove it or issue with other
/// tools concurrently. The counter is advanced before publishing the certificate so an interrupted
/// issuance cannot reuse its number. A durable COUNTER.cert-recovery copy is saved first and removed
/// after publication. If it remains after an interruption, recover the certificate and check the
/// counter before removing it and issuing again. Use a directory only you can modify.
#[derive(Debug, clap::Args)]
pub struct CreateArgs {
    /// Destination for the operational certificate.
    #[arg(long, env = "AMARU_POOL_CERT", value_name = amaru::value_names::FILEPATH, display_order = 0)]
    cert: PathBuf,

    /// Unencrypted cold signing key.
    #[arg(long, env = "AMARU_POOL_COLD_SIGNING_KEY", value_name = amaru::value_names::FILEPATH, display_order = 0)]
    cold_signing_key: PathBuf,

    /// Issue counter belonging to the cold key. Updated atomically on issuance.
    #[arg(long, env = "AMARU_POOL_COUNTER", value_name = amaru::value_names::FILEPATH, display_order = 0)]
    counter: PathBuf,

    /// Absolute KES period at which the certificate starts; obtain it from the online node.
    #[arg(long, env = "AMARU_POOL_KES_PERIOD", value_name = amaru::value_names::UINT, display_order = 0)]
    kes_period: u64,

    /// KES verification key.
    #[arg(long, env = "AMARU_POOL_KES_VERIFICATION_KEY", value_name = amaru::value_names::FILEPATH, display_order = 0)]
    kes_verification_key: PathBuf,
}

impl CreateArgs {
    pub fn into_runnable(self) -> Runnable {
        Runnable::exit_on_signal(RuntimeKind::Simple, move || async move { self.run() })
    }

    pub fn run(self) -> anyhow::Result<()> {
        ensure_absent(&self.cert)?;
        let counter_path = self
            .counter
            .canonicalize()
            .with_context(|| format!("could not locate issue counter {}", self.counter.display()))?;
        let _lock = lock_counter(&counter_path)?;
        let recovery = recovery_path(&counter_path);
        ensure_absent(&recovery).with_context(|| {
            format!(
                "unfinished certificate issuance at {}; recover the certificate and check the issue counter before removing it and issuing again",
                recovery.display(),
            )
        })?;
        let mut ctx = PROTOCOL_VERSION_12;
        let counter = envelope::read_envelope(&counter_path, &mut ctx)
            .with_context(|| format!("could not read issue counter {}", counter_path.display()))?;
        let cold = load_cold_signing_key(&self.cold_signing_key)
            .with_context(|| format!("could not read cold signing key {}", self.cold_signing_key.display()))?;
        let hot: kes::PublicKey = envelope::read_envelope(&self.kes_verification_key, &mut ctx)
            .with_context(|| format!("could not read KES verification key {}", self.kes_verification_key.display()))?;
        let (payload, next_counter) =
            issue_certificate(&cold, counter, VerificationKey::from(*hot), KesPeriod::from(self.kes_period))?;
        let certificate = envelope::encode_envelope(envelope::OPERATIONAL_CERTIFICATE, "", &payload)?;
        let staged_cert = prepare_file(&self.cert, &certificate)?;
        let staged_counter = prepare_counter(&next_counter, &counter_path)?;
        ensure_absent(&self.cert)?;
        advance_counter(&certificate, staged_counter, &counter_path, &recovery)?;
        publish_certificate(staged_cert, &self.cert, &recovery)
    }
}

/// Validate ownership and derive the certificate and next counter without changing either input.
fn issue_certificate(
    cold: &ColdSigningKey,
    counter: IssueCounter,
    hot: VerificationKey,
    period: KesPeriod,
) -> anyhow::Result<(Vec<u8>, IssueCounter)> {
    let public = cold.verification_key();
    ensure!(counter.cold == public, "issue counter does not belong to the cold signing key");
    let next = counter.next.checked_add(1).context("issue counter is exhausted")?;
    let message = [hot.as_slice(), &counter.next.to_be_bytes(), &u64::from(period).to_be_bytes()].concat();
    let certificate = OperationalCert {
        operational_cert_kes_verification_key: hot,
        operational_cert_sequence_number: counter.next,
        operational_cert_kes_period: period,
        operational_cert_sigma: cold.sign(&message),
    };
    let mut encoder = cbor::Encoder::new(Vec::new());
    let mut ctx = PROTOCOL_VERSION_12;
    encoder.array(2)?.encode_with(&certificate, &mut ctx)?.encode_with(public, &mut ctx)?;
    Ok((encoder.into_writer(), IssueCounter { next, cold: public }))
}

/// Make the certificate recoverable independently of its temporary file before replacing the counter.
fn advance_counter(
    certificate: &[u8],
    counter: NamedTempFile,
    counter_path: &Path,
    recovery: &Path,
) -> anyhow::Result<()> {
    prepare_file(recovery, certificate)?
        .persist_noclobber(recovery)
        .with_context(|| format!("could not save recovery certificate at {}; counter unchanged", recovery.display()))?;
    sync_parent(recovery).with_context(|| {
        format!("could not synchronize recovery certificate at {}; counter unchanged", recovery.display())
    })?;
    counter.persist(counter_path).with_context(|| {
        format!(
            "could not advance issue counter {}; signed certificate retained at {}",
            counter_path.display(),
            recovery.display(),
        )
    })?;
    sync_parent(counter_path).with_context(|| {
        format!(
            "could not synchronize issue counter; signed certificate retained at {}. Check the counter before issuing again",
            recovery.display(),
        )
    })
}

fn publish_certificate(file: NamedTempFile, destination: &Path, recovery: &Path) -> anyhow::Result<()> {
    file.persist_noclobber(destination)
        .map_err(|error| anyhow::Error::from(error.error))
        .and_then(|_| sync_parent(destination))
        .with_context(|| format!(
            "counter advanced; signed certificate retained at {}. Recover it to the intended destination instead of issuing again",
            recovery.display(),
        ))?;
    fs::remove_file(recovery)
        .with_context(|| format!("certificate published, but could not remove recovery file {}", recovery.display()))?;
    sync_parent(recovery).context("certificate published, but could not synchronize recovery file removal")
}

/// The lock lives beside the counter, because atomic counter replacement changes its inode.
fn lock_counter(counter: &Path) -> anyhow::Result<File> {
    let path = check_counter_lock(counter)?;
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(&path).with_context(|| format!("could not open counter lock {}", path.display()))?;
    file.try_lock().with_context(|| {
        format!("could not lock issue counter at {}; another issuer may be running", path.display())
    })?;
    Ok(file)
}
