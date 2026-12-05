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
    fmt::{self, Display},
    net::SocketAddr,
    num::NonZeroUsize,
    pin::Pin,
    sync::Arc,
    time::Duration,
};

use amaru_kernel::{NonEmptyBytes, Peer};

/// A trait for providing network connections.
/// This is used to abstract over different network implementations, such as TCP,
/// or in-memory connections for testing.
pub trait ConnectionProvider: Send + Sync + 'static {
    fn listen(&self, addr: SocketAddr) -> BoxFuture<'static, std::io::Result<SocketAddr>>;

    fn accept(&self, listener_addr: SocketAddr) -> BoxFuture<'static, std::io::Result<(Peer, ConnectionId)>>;

    fn connect(&self, peer: Peer, timeout: Duration) -> BoxFuture<'static, std::io::Result<ConnectionId>>;

    fn send(&self, conn: ConnectionId, data: NonEmptyBytes) -> BoxFuture<'static, std::io::Result<()>>;

    fn recv(&self, conn: ConnectionId, bytes: NonZeroUsize) -> BoxFuture<'static, std::io::Result<NonEmptyBytes>>;

    fn close(&self, conn: ConnectionId) -> BoxFuture<'static, std::io::Result<()>>;

    /// Drop the bearer with `SO_LINGER` 0 so the kernel sends RST instead of a FIN.
    ///
    /// The default is [`close`](Self::close). TCP providers override it.
    fn reset(&self, conn: ConnectionId) -> BoxFuture<'static, std::io::Result<()>> {
        self.close(conn)
    }

    /// Local socket address of an open bearer.
    ///
    /// The IP is the one the kernel chose for this connection. The port is the listen port
    /// when outbound sockets bind to it, and an ephemeral source port otherwise.
    fn local_addr(&self, conn: ConnectionId) -> BoxFuture<'static, std::io::Result<SocketAddr>>;
}

/// This type alias makes the signatures above easier to write.
pub(crate) type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Unique identifier for a connection to a peer.
/// Note that the same connection can be used both as an initiator and a responder.
#[derive(Debug, PartialEq, Eq, Hash, Clone, Copy, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub struct ConnectionId(u64);

impl ConnectionId {
    /// Get the next ConnectionId, wrapping on overflow (which should not happen given we are using u64)
    pub fn get_and_increment(&mut self) -> Self {
        let ret = *self;
        self.0 = self.0.wrapping_add(1);
        ret
    }

    pub fn initial() -> Self {
        Self(0)
    }

    pub fn as_u64(self) -> u64 {
        self.0
    }
}

impl fmt::Display for ConnectionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum ConnectionDirection {
    Inbound,
    Outbound,
}

impl Display for ConnectionDirection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_ref())
    }
}

impl AsRef<str> for ConnectionDirection {
    fn as_ref(&self) -> &str {
        match self {
            ConnectionDirection::Inbound => "Inbound",
            ConnectionDirection::Outbound => "Outbound",
        }
    }
}

pub type ConnectionsResource = Arc<dyn ConnectionProvider>;
