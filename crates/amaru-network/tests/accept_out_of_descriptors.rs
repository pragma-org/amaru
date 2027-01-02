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

//! A listener keeps accepting after its accept failed for lack of file descriptors (EMFILE).
//!
//! Linux leaves that pending connection queued, so both the first client and a later one can be
//! accepted once descriptors are free. Darwin drops the pending connection, so only the later
//! client remains.
//!
//! This test binary holds only this test, so lowering its descriptor limit affects no other test.
#![cfg(unix)]

use std::{net::SocketAddr, time::Duration};

use amaru_network::connection::TokioConnections;
use amaru_ouroboros::ConnectionProvider;

#[tokio::test(flavor = "multi_thread")]
async fn listener_accepts_again_after_running_out_of_descriptors() -> anyhow::Result<()> {
    lower_descriptor_limit(256)?;
    let connections = TokioConnections::new(1024);
    let addr = connections.listen(SocketAddr::from(([127, 0, 0, 1], 0))).await?;

    // Fill the descriptor table, leaving one descriptor for the client socket, so the listener
    // has none left to accept the connection with.
    let mut hogs = Vec::new();
    while let Ok(file) = std::fs::File::open("/dev/null") {
        hogs.push(file);
    }
    hogs.pop();
    #[cfg(target_os = "macos")]
    let mut first = std::net::TcpStream::connect(addr)?;
    #[cfg(not(target_os = "macos"))]
    let first = std::net::TcpStream::connect(addr)?;
    tokio::time::sleep(Duration::from_millis(200)).await;

    drop(hogs);
    #[cfg(target_os = "macos")]
    {
        use std::io::Read;
        first.set_read_timeout(Some(Duration::from_secs(1)))?;
        let mut buf = [0u8; 1];
        assert_eq!(first.read(&mut buf)?, 0, "Darwin drops the connection that accept could not take");
    }

    let second = std::net::TcpStream::connect(addr)?;
    let expected_accepts = if cfg!(target_os = "macos") { 1 } else { 2 };
    let mut accepted = Vec::new();
    for _ in 0..expected_accepts {
        let (peer, _) = tokio::time::timeout(Duration::from_secs(5), connections.accept(addr)).await??;
        accepted.push(SocketAddr::from(peer));
    }
    assert!(accepted.contains(&second.local_addr()?), "{accepted:?}");
    #[cfg(not(target_os = "macos"))]
    assert!(accepted.contains(&first.local_addr()?), "{accepted:?}");
    Ok(())
}

fn lower_descriptor_limit(soft: libc::rlim_t) -> std::io::Result<()> {
    let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: `limit` is a valid, writable `rlimit`.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    limit.rlim_cur = soft.min(limit.rlim_max);
    // SAFETY: `limit` is a valid `rlimit`.
    if unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limit) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}
