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
use amaru_ouroboros::{credentials::encode_vrf_signing_key, envelope, vrf};
use anyhow::Context;

use super::super::write_key_pair;

/// Generate a VRF key pair as cardano-cli JSON text envelopes.
///
/// Signing keys are unencrypted. Use directories only you can modify, with access restricted
/// to your account.
#[derive(Debug, clap::Args)]
pub struct CreateArgs {
    /// Destination for the VRF signing key. Must not already exist.
    #[arg(long, value_name = amaru::value_names::FILEPATH)]
    signing_key: PathBuf,

    /// Destination for the VRF verification key. Must not already exist.
    #[arg(long, value_name = amaru::value_names::FILEPATH)]
    verification_key: PathBuf,
}

impl CreateArgs {
    pub fn into_runnable(self) -> Runnable {
        Runnable::exit_on_signal(RuntimeKind::Simple, move || async move { self.run() })
    }

    pub fn run(self) -> anyhow::Result<()> {
        let Self { signing_key, verification_key } = self;
        let (secret, public) = vrf::SecretKey::generate().context("could not generate VRF key")?;
        write_key_pair(
            &signing_key,
            Some(&verification_key),
            &encode_vrf_signing_key(&secret)?,
            &envelope::VRF_VERIFICATION_KEY.encode(public.as_ref())?,
        )
    }
}

#[cfg(test)]
mod tests {
    use amaru_kernel::protocol_version;
    use amaru_ouroboros::{
        credentials::load_vrf_signing_key,
        envelope::read_envelope,
        vrf::{Input, PublicKey},
    };
    use tempfile::TempDir;

    #[test]
    fn generated_key_files_prove_and_verify() {
        let directory = TempDir::new().unwrap();
        let signing_key = directory.path().join("vrf.skey");
        let verification_key = directory.path().join("vrf.vkey");
        super::CreateArgs { signing_key: signing_key.clone(), verification_key: verification_key.clone() }
            .run()
            .unwrap();
        let secret = load_vrf_signing_key(signing_key).unwrap();
        let mut ctx = protocol_version::DEFAULT;
        let public: PublicKey = read_envelope(verification_key, &mut ctx).unwrap();
        assert_eq!(public, PublicKey::from(&secret));
        let input = Input::from(&[11u8; Input::SIZE]);
        secret.prove(&input).verify(&public, &input).unwrap();
    }
}
