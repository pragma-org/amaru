// Copyright 2025 PRAGMA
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
    fs,
    path::{Path, PathBuf},
};

use amaru::{
    DEFAULT_LOCAL_PEER_ADDRESS,
    bootstrap::{BOOTSTRAP_HEADERS_PER_POINT, fetch_headers_from_points},
    lifecycle::{Runnable, RuntimeKind},
};
use amaru_kernel::{Header, IsHeader, NetworkName, NetworkPoint, cbor::WithOriginalBytes};
use amaru_observability::info;
use clap::{ArgAction, Parser};

#[derive(Debug, Parser)]
pub struct Args {
    /// Path where to store fetched headers.
    #[arg(
        long,
        value_name = amaru::value_names::DIRECTORY,
        env = amaru::env_vars::HEADERS,
        default_value = ".",
        alias = "headers-dir",
    )]
    headers: PathBuf,

    #[command(flatten)]
    network: amaru::args::Network,

    /// Parent point of the header to fetch.
    ///
    /// Headers are currently fetched using the (client) chain-sync protocol, which fetches data
    /// from a given point onward.
    ///
    /// To fetch point at slot `s`, we therefore need the parent at `s-1`.
    #[arg(
        long,
        value_name = amaru::value_names::POINT,
        env = amaru::env_vars::PARENT,
        action = ArgAction::Append,
        value_delimiter = ',',
        num_args(1..),
        required = true,
    )]
    parent: Vec<String>,

    /// Address of the node to connect to for retrieving chain data.
    ///
    /// The node should be accessible via the node-2-node protocol, which
    /// means the remote node should be running as a validator and not
    /// as a client node.
    #[arg(
        long,
        value_name = amaru::value_names::ENDPOINT,
        env = amaru::env_vars::PEER,
        default_value = DEFAULT_LOCAL_PEER_ADDRESS,
        alias = "peer-address",
    )]
    peer: String,
}

pub(crate) fn runnable(args: Args) -> Runnable {
    Runnable::exit_on_signal(RuntimeKind::Io, move || run(args))
}

async fn run(args: Args) -> anyhow::Result<()> {
    let network = NetworkName::from(args.network);

    info!(
        cli::dev::chain::FETCH,
        headers = args.headers.to_string_lossy(),
        network,
        parent = args.parent.join(", "),
        peer = &args.peer
    );

    let points = args
        .parent
        .iter()
        .map(|point| NetworkPoint::try_from(point.as_str()).map_err(anyhow::Error::msg))
        .collect::<anyhow::Result<Vec<_>>>()?;

    fetch_headers_for_network(network, &args.headers, &args.peer, &points).await?;

    Ok(())
}

async fn fetch_headers_for_network(
    network: NetworkName,
    headers_dir: &Path,
    peer_address: &str,
    points: &[NetworkPoint],
) -> anyhow::Result<()> {
    let headers = fetch_headers_from_points(peer_address, network, points, BOOTSTRAP_HEADERS_PER_POINT).await?;
    write_headers(headers_dir, headers)
}

fn write_headers(headers_dir: &Path, headers: Vec<WithOriginalBytes<Header>>) -> anyhow::Result<()> {
    fs::create_dir_all(headers_dir)?;

    for header in headers {
        let filename = format!("header.{}.{}.cbor", header.slot(), hex::encode(header.hash()));
        fs::write(headers_dir.join(filename), header.as_bytes())?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use amaru_kernel::{
        BytesExt, Hasher, ToVersionedCbor, cardano::vrf_cert::VRF_OUTPUT, make_header,
        protocol_version::PROTOCOL_VERSION_12,
    };

    use super::write_headers;

    #[test]
    fn writes_original_header_bytes_with_their_slot_and_hash() {
        let dir = tempfile::tempdir().unwrap();
        let mut header = make_header(1, 42, None);
        header.body_mut().set_vrf_output(vec![0; VRF_OUTPUT].into());
        let mut bytes = header.encode_versioned(&PROTOCOL_VERSION_12);
        // An indefinite-length array would change if the header were re-encoded.
        assert_eq!(bytes[0], 0x82);
        bytes[0] = 0x9f;
        bytes.push(0xff);
        let header = bytes.decode_versioned_no_leftovers(&PROTOCOL_VERSION_12).unwrap();
        write_headers(dir.path(), vec![header]).unwrap();

        let hash = hex::encode(Hasher::<256>::hash(&bytes));
        assert_eq!(std::fs::read(dir.path().join(format!("header.42.{hash}.cbor"))).unwrap(), bytes);
    }
}
