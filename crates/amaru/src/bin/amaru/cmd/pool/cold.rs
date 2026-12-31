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
    fs, io,
    path::{Path, PathBuf},
};

use amaru::lifecycle::{Runnable, RuntimeKind};
use amaru_kernel::{VerificationKey, cbor};
use amaru_ouroboros::{
    credentials::generate_cold_key_pair,
    envelope::{self, HasEnvelope},
};
use anyhow::{Context, ensure};
use tempfile::NamedTempFile;

use super::{ensure_absent, prepare_file, prepare_key, publish_new};

/// Manage pool cold keys and certificate issue counters offline.
#[derive(Debug, clap::Subcommand)]
pub enum ColdCommand {
    Create(CreateArgs),
}

impl ColdCommand {
    pub fn into_runnable(self) -> Runnable {
        match self {
            Self::Create(cmd) => cmd.into_runnable(),
        }
    }
}

/// The next certificate number, bound to the cold verification key that owns it.
pub(super) struct IssueCounter {
    pub next: u64,
    pub cold: VerificationKey,
}

impl HasEnvelope for IssueCounter {
    const ACCEPTED_TYPES: &'static [&'static str] = &[envelope::ISSUE_COUNTER];
}

impl<'d, C: cbor::HasProtocolVersion> cbor::Decode<'d, C> for IssueCounter {
    fn decode(d: &mut cbor::Decoder<'d>, ctx: &mut C) -> Result<Self, cbor::decode::Error> {
        cbor::heterogeneous_array(d, |d, assert_len| {
            assert_len(2)?;
            Ok(Self { next: d.u64()?, cold: d.decode_with(ctx)? })
        })
    }
}

pub(super) fn prepare_counter(counter: &IssueCounter, path: &Path) -> anyhow::Result<NamedTempFile> {
    let mut encoder = cbor::Encoder::new(Vec::new());
    encoder.array(2)?.u64(counter.next)?.bytes(counter.cold.as_slice())?;
    let description = format!("Next certificate issue number: {}", counter.next);
    prepare_file(path, &envelope::encode_envelope(envelope::ISSUE_COUNTER, &description, &encoder.into_writer())?)
}

pub(super) fn recovery_path(counter: &Path) -> PathBuf {
    let mut path = counter.as_os_str().to_owned();
    path.push(".cert-recovery");
    PathBuf::from(path)
}

/// Return the lock path, checking that any existing entry is a regular file accessible for reading and writing.
pub(super) fn check_counter_lock(counter: &Path) -> anyhow::Result<PathBuf> {
    let mut path = counter.as_os_str().to_owned();
    path.push(".lock");
    let path = PathBuf::from(path);
    match fs::symlink_metadata(&path) {
        Ok(metadata) => {
            ensure!(metadata.is_file(), "counter lock must be a regular file: {}", path.display());
            fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&path)
                .with_context(|| format!("could not open counter lock {} for reading and writing", path.display()))?;
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error).with_context(|| format!("could not check counter lock {}", path.display())),
    }
    Ok(path)
}

/// Generate cold keys and an issue counter starting at zero as cardano-cli JSON text envelopes.
///
/// Run offline. The signing key is unencrypted; keep it and the counter on the cold machine.
/// Existing files are never replaced.
#[derive(Debug, clap::Args)]
pub struct CreateArgs {
    /// Destination for the issue counter.
    #[arg(long, env = "AMARU_POOL_COUNTER", value_name = amaru::value_names::FILEPATH, display_order = 0)]
    counter: PathBuf,

    /// Destination for the cold signing key.
    #[arg(long, env = "AMARU_POOL_COLD_SIGNING_KEY", value_name = amaru::value_names::FILEPATH, display_order = 0)]
    signing_key: PathBuf,

    /// Destination for the cold verification key.
    #[arg(long, env = "AMARU_POOL_COLD_VERIFICATION_KEY", value_name = amaru::value_names::FILEPATH, display_order = 0)]
    verification_key: PathBuf,
}

impl CreateArgs {
    pub fn into_runnable(self) -> Runnable {
        Runnable::exit_on_signal(RuntimeKind::Simple, move || async move { self.run() })
    }

    pub fn run(self) -> anyhow::Result<()> {
        let paths = [self.signing_key.as_path(), self.verification_key.as_path(), self.counter.as_path()];
        paths.into_iter().try_for_each(ensure_absent)?;
        let (secret, public) = generate_cold_key_pair().context("could not generate cold key")?;
        let signing = prepare_key(&self.signing_key, envelope::COLD_SIGNING_KEY, secret.as_bytes())?;
        let verification = prepare_key(&self.verification_key, envelope::COLD_VERIFICATION_KEY, public.as_slice())?;
        let counter = prepare_counter(&IssueCounter { next: 0, cold: public }, &self.counter)?;
        publish_new([signing, verification, (&self.counter, counter)])
    }
}
