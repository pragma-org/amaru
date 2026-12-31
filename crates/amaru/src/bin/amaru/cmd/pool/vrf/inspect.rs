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

use std::path::PathBuf;

use amaru::lifecycle::{Runnable, RuntimeKind};
use amaru_kernel::{Hasher, protocol_version};
use amaru_ouroboros::{envelope::read_envelope, vrf::PublicKey};
use anyhow::Context;

/// Print the Blake2b-256 hash of a VRF verification key.
#[derive(Debug, clap::Args)]
pub struct InspectArgs {
    /// VRF verification key in a cardano-cli JSON text envelope.
    #[arg(long, value_name = amaru::value_names::FILEPATH)]
    verification_key: PathBuf,
}

impl InspectArgs {
    pub fn into_runnable(self) -> Runnable {
        Runnable::exit_on_signal(RuntimeKind::Simple, move || async move { self.run() })
    }

    #[expect(clippy::print_stdout)]
    pub fn run(self) -> anyhow::Result<()> {
        let mut ctx = protocol_version::DEFAULT;
        let key: PublicKey = read_envelope(&self.verification_key, &mut ctx)
            .with_context(|| format!("failed to load VRF verification key: {}", self.verification_key.display()))?;

        println!("{}", Hasher::<{ 8 * PublicKey::HASH_SIZE }>::hash(key.as_ref()));

        Ok(())
    }
}
