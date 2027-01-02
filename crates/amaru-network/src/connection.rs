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

use std::{collections::BTreeMap, net::SocketAddr, num::NonZeroUsize, sync::Arc, time::Duration};

use amaru_kernel::{NonEmptyBytes, Peer};
use amaru_observability::{Instrument, debug, debug_span, error, info, warn};
use amaru_ouroboros::{ConnectionId, ConnectionProvider};
use amaru_pure_stage::BoxFuture;
use bytes::{Buf, BytesMut};
use futures_util::{FutureExt, future::join_all};
use parking_lot::Mutex;
use socket2::{Domain, Socket, Type};
use thiserror::Error;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{
        TcpListener, TcpStream,
        tcp::{OwnedReadHalf, OwnedWriteHalf},
    },
    sync::{Mutex as AsyncMutex, mpsc, watch},
    task::{JoinError, JoinHandle},
};
use tokio_util::sync::CancellationToken;

pub struct Connection {
    peer_addr: SocketAddr,
    /// `getsockname` after the handshake. The IP is concrete. The port is the listen port
    /// when outbound sockets bind to it, and an ephemeral source port otherwise.
    local_addr: SocketAddr,
    reader: Arc<AsyncMutex<(OwnedReadHalf, BytesMut)>>,
    writer: Arc<AsyncMutex<OwnedWriteHalf>>,
    /// Cumulative application bytes written via [`ConnectionProvider::send`].
    /// Mutated only while holding the connections map lock.
    bytes_sent: u64,
    /// Cumulative application bytes delivered via [`ConnectionProvider::recv`].
    /// Mutated only while holding the connections map lock.
    bytes_recv: u64,
    /// Duplicate of the TCP socket, used to set `SO_LINGER` 0 on reset. The option applies to
    /// the underlying connection, including the split halves.
    linger: Mutex<Option<socket2::Socket>>,
    /// Tripped by close and reset. In-flight send and recv select on it and drop their socket lock.
    cancel: CancellationToken,
}

impl Connection {
    pub fn new(tcp_stream: TcpStream, read_buf_size: usize) -> std::io::Result<Self> {
        tcp_stream.set_nodelay(true)?;
        // Windows loopback accepts many megabytes into the default send buffer, so a peer that
        // stops reading never stalls `write_all`. Tests cap the buffer so that case can be reached.
        #[cfg(test)]
        socket2::SockRef::from(&tcp_stream).set_send_buffer_size(8 * 1024)?;
        let peer_addr = tcp_stream.peer_addr()?;
        let local_addr = tcp_stream.local_addr()?;
        let linger = socket2::SockRef::from(&tcp_stream).try_clone().ok();
        let (reader, writer) = tcp_stream.into_split();
        Ok(Self {
            peer_addr,
            local_addr,
            reader: Arc::new(AsyncMutex::new((reader, BytesMut::with_capacity(read_buf_size)))),
            writer: Arc::new(AsyncMutex::new(writer)),
            bytes_sent: 0,
            bytes_recv: 0,
            linger: Mutex::new(linger),
            cancel: CancellationToken::new(),
        })
    }

    pub fn peer_addr(&self) -> SocketAddr {
        self.peer_addr
    }

    fn byte_counts(&self) -> (u64, u64) {
        (self.bytes_sent, self.bytes_recv)
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }
}

struct Connections {
    connections: BTreeMap<ConnectionId, Connection>,
    next_id: ConnectionId,
}

impl Connections {
    fn new() -> Self {
        Self { connections: BTreeMap::new(), next_id: ConnectionId::initial() }
    }

    fn add_connection(&mut self, connection: Connection) -> ConnectionId {
        let id = self.next_id.get_and_increment();
        self.insert(id, connection);
        id
    }

    fn insert(&mut self, id: ConnectionId, connection: Connection) {
        self.connections.insert(id, connection);
    }

    fn get(&self, id: &ConnectionId) -> Option<&Connection> {
        self.connections.get(id)
    }

    fn get_mut(&mut self, id: &ConnectionId) -> Option<&mut Connection> {
        self.connections.get_mut(id)
    }

    fn remove(&mut self, id: &ConnectionId) -> Option<Connection> {
        self.connections.remove(id)
    }
}

#[derive(Clone)]
pub struct TokioConnections {
    inner: Arc<Inner>,
}

/// A listener failure reported during shutdown.
#[derive(Debug, Error)]
pub enum ListenerError {
    #[error("listener accept failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("listener task failed: {0}")]
    Join(#[from] JoinError),
}

struct Inner {
    connections: Mutex<Connections>,
    read_buf_size: usize,
    incoming_tx: mpsc::Sender<PendingAccept>,
    incoming_rx: AsyncMutex<mpsc::Receiver<PendingAccept>>,
    shutdown: CancellationToken,
    tasks: AsyncMutex<BTreeMap<SocketAddr, JoinHandle<std::io::Result<()>>>>,
    first_listener: watch::Sender<Option<Result<SocketAddr, Arc<std::io::Error>>>>,
    /// Outbound sockets bind to [`Self::outbound_bind`] when this is set.
    ///
    /// Fixed when the provider is built.
    bind_outbound_to_listen_port: bool,
    /// Local address of the most recent successful listen, including a kernel-assigned port.
    outbound_bind: Mutex<Option<SocketAddr>>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        for task in self.tasks.get_mut().values() {
            task.abort();
        }
    }
}

impl TokioConnections {
    /// Outbound sockets bind to the listen port. [`Self::new`] uses that default.
    pub fn with_bind_outbound_to_listen_port(read_buf_size: usize, bind_outbound_to_listen_port: bool) -> Self {
        let (incoming_tx, incoming_rx) = mpsc::channel(128);
        let inner = Arc::new(Inner {
            connections: Mutex::new(Connections::new()),
            read_buf_size,
            incoming_tx,
            incoming_rx: AsyncMutex::new(incoming_rx),
            shutdown: CancellationToken::new(),
            tasks: AsyncMutex::new(BTreeMap::new()),
            first_listener: watch::channel(None).0,
            bind_outbound_to_listen_port,
            outbound_bind: Mutex::new(None),
        });
        Self { inner }
    }

    /// Cumulative TCP application bytes `(sent, received)` for an open connection.
    ///
    /// Counts payload delivered through [`ConnectionProvider::send`] /
    /// [`ConnectionProvider::recv`] (mux SDUs), not pure TCP/IP headers.
    pub fn byte_counts(&self, conn: ConnectionId) -> Option<(u64, u64)> {
        self.inner.connections.lock().get(&conn).map(Connection::byte_counts)
    }

    pub fn new(read_buf_size: usize) -> Self {
        Self::with_bind_outbound_to_listen_port(read_buf_size, true)
    }

    /// Wait for the first listen attempt to finish, retaining its address or original I/O error.
    ///
    /// Later listener restarts do not change this result. If no listen attempt completes,
    /// the caller must cancel this wait when its network manager terminates.
    pub async fn wait_for_listener(&self) -> Result<SocketAddr, Arc<std::io::Error>> {
        let mut receiver = self.inner.first_listener.subscribe();
        loop {
            if let Some(result) = receiver.borrow_and_update().clone() {
                return result;
            }
            receiver.changed().await.map_err(|error| Arc::new(std::io::Error::other(error)))?;
        }
    }

    /// Cancel pending accepts, stop and join all listener tasks, then close every active connection.
    ///
    /// New listeners are rejected once shutdown begins.
    ///
    /// Return every listener I/O and task failure, excluding expected task cancellations.
    pub async fn shutdown(&self) -> Vec<ListenerError> {
        self.inner.shutdown.cancel();
        let tasks = std::mem::take(&mut *self.inner.tasks.lock().await);
        tasks.values().for_each(JoinHandle::abort);
        let failures = join_all(tasks.into_values())
            .await
            .into_iter()
            .filter_map(|result| match result {
                Ok(Err(error)) => Some(ListenerError::Io(error)),
                Err(error) if !error.is_cancelled() => Some(ListenerError::Join(error)),
                Ok(Ok(())) | Err(_) => None,
            })
            .collect();

        self.inner.connections.lock().connections.clear();
        let mut incoming = self.inner.incoming_rx.lock().await;
        incoming.close();
        while let Some(pending) = incoming.recv().await {
            drop(pending);
        }

        failures
    }
}

async fn connect(peer: Peer, resource: Arc<Inner>, timeout: Duration) -> std::io::Result<ConnectionId> {
    let addr = SocketAddr::from(peer);
    let stream = tokio::time::timeout(timeout, connect_stream(&resource, addr)).await??;
    debug!(network::connection::CONNECTED, peer);
    let mut connections = resource.connections.lock();
    let id = connections.add_connection(Connection::new(stream, resource.read_buf_size)?);
    Ok(id)
}

impl ConnectionProvider for TokioConnections {
    fn listen(&self, address: SocketAddr) -> BoxFuture<'static, std::io::Result<SocketAddr>> {
        let inner = self.inner.clone();
        let first_listener = inner.first_listener.clone();

        Box::pin(
            async move {
                let mut tasks = inner.tasks.lock().await;
                if inner.shutdown.is_cancelled() {
                    return Err(std::io::Error::new(std::io::ErrorKind::BrokenPipe, "connection listener shut down"));
                }

                // If a listener already exists for this address, abort and join it.
                // This allows supervised restarts to work correctly.
                if let Some(task) = tasks.get_mut(&address) {
                    info!(network::connection::LISTENER_RESTART, address = address.to_string());
                    task.abort();
                    // Wait for the task to complete so the TcpListener is dropped and the port is released.
                    let _ = task.await;
                    tasks.remove(&address);
                }

                if inner.shutdown.is_cancelled() {
                    return Err(std::io::Error::new(std::io::ErrorKind::BrokenPipe, "connection listener shut down"));
                }

                // Bind the listener with SO_REUSEADDR
                let listener = bind_address(address)?;
                let local = listener.local_addr()?;
                *inner.outbound_bind.lock() = Some(local);
                debug!(network::connection::LISTENING, local = local.to_string());

                // Accept incoming connections and send them into the channel.
                let incoming_tx = inner.incoming_tx.clone();
                let task = tokio::spawn(
                    // this task contains the listener and the sender, dropping them upon abort()
                    async move {
                        let result = loop {
                            let (stream, peer_addr) = match listener.accept().await {
                                Ok(connection) => connection,
                                // A failed accept rarely ends the listener, see `accept_failure`.
                                Err(error) => {
                                    let failure = accept_failure(&error);
                                    let Some(pause) = failure.pause() else {
                                        error!(
                                            network::connection::ACCEPT_LOOP_FAILED,
                                            local = local.to_string(),
                                            error = error.to_string()
                                        );
                                        break Err(error);
                                    };
                                    let (local, error, pause_ms) =
                                        (local.to_string(), error.to_string(), pause.as_millis() as u64);
                                    if failure == AcceptFailure::Connection {
                                        debug!(network::connection::ACCEPT_RETRY, local, error, pause_ms);
                                    } else {
                                        warn!(network::connection::ACCEPT_RETRY, local, error, pause_ms);
                                    }
                                    if !pause.is_zero() {
                                        tokio::time::sleep(pause).await;
                                    }
                                    continue;
                                }
                            };
                            let Ok(_) = incoming_tx.send(PendingAccept { stream, peer_addr }).await else {
                                break Ok(());
                            };
                        };
                        info!(network::connection::ACCEPT_LOOP_STOPPED, local = local.to_string());
                        result
                    }
                    .instrument(debug_span!(network::connection::ACCEPT_LOOP,).into()),
                );

                tasks.insert(local, task);

                Ok(local)
            }
            .map(move |result| {
                let result = result.map_err(Arc::new);
                first_listener.send_if_modified(|first| {
                    if first.is_some() {
                        return false;
                    }
                    *first = Some(result.clone());
                    true
                });
                result.map_err(|error| std::io::Error::new(error.kind(), error))
            })
            .instrument(debug_span!(network::connection::LISTEN,).into()),
        )
    }

    /// NOTE: For now there is only one listener used in the tokio implementation so we don't need
    /// to use the _listener_addr.
    fn accept(&self, _listener_addr: SocketAddr) -> BoxFuture<'static, std::io::Result<(Peer, ConnectionId)>> {
        let inner = self.inner.clone();

        Box::pin(
            async move {
                let pending = tokio::select! {
                    biased;
                    _ = inner.shutdown.cancelled() => None,
                    pending = async {
                        let mut rx = inner.incoming_rx.lock().await;
                        rx.recv().await
                    } => pending,
                };
                let PendingAccept { stream, peer_addr } = pending.ok_or_else(|| {
                    std::io::Error::new(std::io::ErrorKind::BrokenPipe, "connection listener shut down")
                })?;

                debug!(network::connection::ACCEPTED, peer_addr = peer_addr.to_string());
                // A dual-stack listener on `[::]` reports IPv4 clients as IPv4-mapped IPv6 addresses, which `Peer`
                // does not accept; the client is the IPv4 peer.
                let peer_addr = SocketAddr::new(peer_addr.ip().to_canonical(), peer_addr.port());
                let peer = Peer::try_from(peer_addr)
                    .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidInput, err))?;
                let id = inner.connections.lock().add_connection(Connection::new(stream, inner.read_buf_size)?);
                Ok((peer, id))
            }
            .instrument(debug_span!(network::connection::ACCEPT,).into()),
        )
    }

    fn connect(&self, peer: Peer, timeout: Duration) -> BoxFuture<'static, std::io::Result<ConnectionId>> {
        Box::pin(
            connect(peer, self.inner.clone(), timeout).instrument(debug_span!(network::connection::CONNECT,).into()),
        )
    }

    fn send(&self, conn: ConnectionId, data: NonEmptyBytes) -> BoxFuture<'static, std::io::Result<()>> {
        let resource = self.inner.clone();
        Box::pin(
            async move {
                let len = data.len().get() as u64;
                let (writer, cancel) = {
                    let connections = resource.connections.lock();
                    let connection = connections
                        .get(&conn)
                        .ok_or_else(|| std::io::Error::other(format!("connection {conn} not found for send")))?;
                    (connection.writer.clone(), connection.cancel.clone())
                };
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => Err(connection_closed()),
                    result = tokio::time::timeout(Duration::from_secs(100), async {
                        let mut guard = writer.lock().await;
                        guard.write_all(&data).await?;
                        Ok::<(), std::io::Error>(())
                    }) => result?,
                }?;
                if let Some(connection) = resource.connections.lock().get_mut(&conn) {
                    connection.bytes_sent += len;
                }
                Ok(())
            }
            .instrument(debug_span!(network::connection::SEND,).into()),
        )
    }

    fn recv(&self, conn: ConnectionId, bytes: NonZeroUsize) -> BoxFuture<'static, std::io::Result<NonEmptyBytes>> {
        let resource = self.inner.clone();
        Box::pin(
            async move {
                let (reader, cancel) = {
                    let connections = resource.connections.lock();
                    let connection = connections
                        .get(&conn)
                        .ok_or_else(|| std::io::Error::other(format!("connection {conn} not found for recv")))?;
                    (connection.reader.clone(), connection.cancel.clone())
                };
                let out = tokio::select! {
                    biased;
                    _ = cancel.cancelled() => Err(connection_closed()),
                    result = async {
                        let mut guard = reader.lock().await;
                        let (socket, buf) = &mut *guard;
                        buf.reserve(bytes.get() - buf.remaining().min(bytes.get()));
                        while buf.remaining() < bytes.get() {
                            if socket.read_buf(buf).await? == 0 {
                                return Err(std::io::ErrorKind::UnexpectedEof.into());
                            };
                        }
                        #[expect(clippy::expect_used)]
                        let out: NonEmptyBytes =
                            buf.copy_to_bytes(bytes.get()).try_into().expect("guaranteed by NonZeroUsize");
                        drop(guard);
                        Ok(out)
                    } => result,
                }?;
                if let Some(connection) = resource.connections.lock().get_mut(&conn) {
                    connection.bytes_recv += out.len().get() as u64;
                }
                Ok(out)
            }
            .instrument(debug_span!(network::connection::RECV,).into()),
        )
    }

    fn local_addr(&self, conn: ConnectionId) -> BoxFuture<'static, std::io::Result<SocketAddr>> {
        let resource = self.inner.clone();
        Box::pin(async move {
            resource
                .connections
                .lock()
                .get(&conn)
                .map(|connection| connection.local_addr())
                .ok_or_else(|| std::io::Error::other(format!("connection {conn} not found for local_addr")))
        })
    }

    fn close(&self, conn: ConnectionId) -> BoxFuture<'static, std::io::Result<()>> {
        let resource = self.inner.clone();
        Box::pin(
            async move {
                let connection = resource.connections.lock().remove(&conn).ok_or_else(|| {
                    // TODO: figure out how to not raise an error for a connection that has simply been closed already
                    std::io::Error::other(format!("connection {conn} not found for close"))
                })?;
                connection.cancel.cancel();
                {
                    // Send or recv drops its guard when it observes the cancel.
                    let mut writer = connection.writer.lock().await;
                    writer.shutdown().await?;
                    let _reader = connection.reader.lock().await;
                }
                Ok(())
            }
            .instrument(debug_span!(network::connection::CLOSE,).into()),
        )
    }

    fn reset(&self, conn: ConnectionId) -> BoxFuture<'static, std::io::Result<()>> {
        let resource = self.inner.clone();
        Box::pin(
            async move {
                let connection = resource
                    .connections
                    .lock()
                    .remove(&conn)
                    .ok_or_else(|| std::io::Error::other(format!("connection {conn} not found for reset")))?;
                connection.cancel.cancel();
                if let Some(sock) = connection.linger.lock().take() {
                    sock.set_linger(Some(Duration::ZERO))?;
                }
                {
                    let _writer = connection.writer.lock().await;
                    let _reader = connection.reader.lock().await;
                }
                drop(connection);
                Ok(())
            }
            .instrument(debug_span!(network::connection::CLOSE,).into()),
        )
    }
}

/// Local sruct holding a pending accepted connection
/// until it is picked up by and accept call and added to the list of connections.
struct PendingAccept {
    stream: TcpStream,
    peer_addr: SocketAddr,
}

/// Dial `addr`, binding to the listen port when that is enabled.
///
/// A bind the listen socket will not share falls back to an ephemeral port.
async fn connect_stream(resource: &Inner, addr: SocketAddr) -> std::io::Result<TcpStream> {
    // A socket of the listen address's family cannot reach a peer of the other family, so those connections use an
    // ephemeral port.
    if let Some(local) = resource
        .bind_outbound_to_listen_port
        .then(|| *resource.outbound_bind.lock())
        .flatten()
        .filter(|local| local.is_ipv4() == addr.is_ipv4())
    {
        match connect_bound(local, addr).await {
            Ok(stream) => return Ok(stream),
            Err(err) if local_bind_rejected(&err) => {}
            Err(err) => return Err(err),
        }
    }
    dial(addr).await
}

#[cfg(not(test))]
async fn dial(addr: SocketAddr) -> std::io::Result<TcpStream> {
    TcpStream::connect(addr).await
}

/// Dial `addr` with a small `SO_SNDBUF`, set before connect so Windows honors it.
#[cfg(test)]
async fn dial(addr: SocketAddr) -> std::io::Result<TcpStream> {
    let socket = match addr {
        SocketAddr::V4(_) => tokio::net::TcpSocket::new_v4()?,
        SocketAddr::V6(_) => tokio::net::TcpSocket::new_v6()?,
    };
    socket2::SockRef::from(&socket).set_send_buffer_size(8 * 1024)?;
    socket.connect(addr).await
}

fn local_bind_rejected(err: &std::io::Error) -> bool {
    matches!(
        err.kind(),
        std::io::ErrorKind::AddrInUse | std::io::ErrorKind::AddrNotAvailable | std::io::ErrorKind::PermissionDenied
    )
}

/// Connect `remote` from a socket bound to `local`.
///
/// Both this socket and the listener set `SO_REUSEADDR` before bind, which is what lets
/// Windows share the listen port. Unix also sets `SO_REUSEPORT`; Windows has no such option.
async fn connect_bound(local: SocketAddr, remote: SocketAddr) -> std::io::Result<TcpStream> {
    let socket = match local {
        SocketAddr::V4(_) => tokio::net::TcpSocket::new_v4()?,
        SocketAddr::V6(_) => tokio::net::TcpSocket::new_v6()?,
    };
    socket.set_reuseaddr(true)?;
    #[cfg(unix)]
    socket.set_reuseport(true)?;
    #[cfg(test)]
    socket2::SockRef::from(&socket).set_send_buffer_size(8 * 1024)?;
    socket.bind(local)?;
    socket.connect(remote).await
}

fn connection_closed() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::BrokenPipe, "connection closed")
}

/// Why a listener's accept failed, which decides whether and when to accept again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AcceptFailure {
    /// Only the pending connection is lost: accept again at once.
    Connection,
    /// Out of descriptors, buffers or memory. The listener stays readable, so accepting again at
    /// once would spin until something is freed.
    Resources,
    /// The listening socket is unusable (EBADF, ENOTSOCK, EINVAL): stop accepting.
    Listener,
    /// Anything else, e.g. network down, which lasts on Windows.
    Other,
}

impl AcceptFailure {
    /// Pause before accepting again, or `None` to stop.
    fn pause(self) -> Option<Duration> {
        match self {
            AcceptFailure::Connection => Some(Duration::ZERO),
            AcceptFailure::Resources => Some(Duration::from_millis(50)),
            AcceptFailure::Listener => None,
            AcceptFailure::Other => Some(Duration::from_secs(1)),
        }
    }
}

/// Classifies an error from `accept`, per accept(2) on Linux and macOS and Winsock's `accept`.
fn accept_failure(error: &std::io::Error) -> AcceptFailure {
    use std::io::ErrorKind;

    #[cfg(unix)]
    match error.raw_os_error() {
        // Darwin drops the pending connection when it cannot allocate a descriptor or socket.
        #[cfg(target_os = "macos")]
        Some(libc::EMFILE | libc::ENFILE | libc::ENOMEM) => return AcceptFailure::Connection,
        #[cfg(not(target_os = "macos"))]
        Some(libc::EMFILE | libc::ENFILE | libc::ENOMEM) => return AcceptFailure::Resources,
        Some(libc::ENOBUFS) => return AcceptFailure::Resources,
        Some(libc::EBADF | libc::ENOTSOCK | libc::EINVAL) => return AcceptFailure::Listener,
        // Linux passes network errors of the pending connection on from accept.
        #[cfg(target_os = "linux")]
        Some(libc::EPROTO | libc::ENOPROTOOPT | libc::EHOSTDOWN | libc::ENONET | libc::EOPNOTSUPP) => {
            return AcceptFailure::Connection;
        }
        _ => {}
    }
    #[cfg(windows)]
    match error.raw_os_error() {
        // WSAEMFILE, WSAENOBUFS
        Some(10024 | 10055) => return AcceptFailure::Resources,
        // WSAEINVAL, WSAENOTSOCK
        Some(10022 | 10038) => return AcceptFailure::Listener,
        _ => {}
    }

    #[expect(clippy::wildcard_enum_match_arm)]
    match error.kind() {
        // ECONNRESET only on Windows (WSAECONNRESET). EPERM: on Linux a firewall rule refused that
        // one connection.
        ErrorKind::ConnectionAborted
        | ErrorKind::ConnectionReset
        | ErrorKind::HostUnreachable
        | ErrorKind::NetworkUnreachable
        | ErrorKind::PermissionDenied
        | ErrorKind::Interrupted
        | ErrorKind::WouldBlock => AcceptFailure::Connection,
        ErrorKind::OutOfMemory => AcceptFailure::Resources,
        _ => AcceptFailure::Other,
    }
}

/// Binds a TCP listener to the specified address with
/// `SO_REUSEADDR` enabled.
fn bind_address(addr: SocketAddr) -> std::io::Result<TcpListener> {
    let domain = match addr {
        SocketAddr::V4(_) => Domain::IPV4,
        SocketAddr::V6(_) => Domain::IPV6,
    };

    let socket = Socket::new(domain, Type::STREAM, None)?;

    // Allow rebinding to a port that was recently used (e.g., still in TIME_WAIT).
    // On Windows this is also what lets an outbound socket bind to the same port.
    socket.set_reuse_address(true)?;
    #[cfg(unix)]
    socket.set_reuse_port(true)?;

    socket.bind(&addr.into())?;
    socket.listen(1024)?;

    socket.set_nonblocking(true)?;
    TcpListener::from_std(socket.into())
}

#[cfg(test)]
mod tests {
    use std::net::IpAddr;

    use bytes::Bytes;
    use tokio::{task::JoinHandle, time::timeout};

    use super::*;

    #[tokio::test]
    async fn connect_to_a_server() -> anyhow::Result<()> {
        // Start a TCP listener that echoes "pong" when it receives "ping".
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let addr = listener.local_addr()?;
        let server: JoinHandle<std::io::Result<()>> = tokio::spawn(async move {
            let (mut stream, _peer) = listener.accept().await?;

            let mut buf = [0u8; 4];
            stream.read_exact(&mut buf).await?;
            assert_eq!(&buf, b"ping");

            stream.write_all(b"pong").await?;
            Ok(())
        });

        // Use TokioConnections to connect to the listener.
        let connections = TokioConnections::new(1024);
        let connection_id = connections.connect(Peer::try_from(addr)?, Duration::from_secs(1)).await?;
        connections.send(connection_id, non_empty(b"ping")).await?;
        let reply = connections.recv(connection_id, const { NonZeroUsize::new(4).unwrap() }).await?;
        assert_eq!(reply.as_ref(), b"pong");

        connections.close(connection_id).await?;
        server.await.expect("server task panicked")?;

        Ok(())
    }

    /// A peer that stops reading must not keep `close` behind `write_all` for the send budget.
    ///
    /// Windows overlapped loopback completes the write without `SO_SNDBUF` backpressure, so
    /// `write_all` does not block there. `close_interrupts_a_blocked_recv` covers that case.
    #[cfg(not(windows))]
    #[tokio::test]
    async fn close_interrupts_a_blocked_send() -> anyhow::Result<()> {
        // The receive window is fixed at listen time. Setting it on the accepted socket is too
        // late: Windows has already advertised the default window and will take the whole write.
        let listener = listener_with_small_recv_window()?;
        let addr = listener.local_addr()?;
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await?;
            let _held = stream;
            std::future::pending::<std::io::Result<()>>().await
        });

        let connections = TokioConnections::new(1024);
        let id = connections.connect(Peer::try_from(addr)?, Duration::from_secs(1)).await?;
        let sending = connections.clone();
        let payload: NonEmptyBytes = Bytes::from(vec![0u8; 1024 * 1024]).try_into().expect("non-empty");
        let send = tokio::spawn(async move { sending.send(id, payload).await });

        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!send.is_finished(), "send should block once the peer stops reading");

        timeout(Duration::from_secs(1), connections.close(id)).await??;
        let send_result = timeout(Duration::from_secs(1), send).await??;
        assert_eq!(send_result.unwrap_err().kind(), std::io::ErrorKind::BrokenPipe);

        server.abort();
        Ok(())
    }

    /// A peer that sends nothing must not keep `close` behind a blocked read.
    ///
    /// This is the Windows stand-in for `close_interrupts_a_blocked_send`: a loopback read with
    /// no payload does block, and `close` must still return.
    #[tokio::test]
    async fn close_interrupts_a_blocked_recv() -> anyhow::Result<()> {
        let (connections, id, server) = peer_that_sends_nothing().await?;
        let reading = connections.clone();
        let recv = tokio::spawn(async move { reading.recv(id, const { NonZeroUsize::new(1).unwrap() }).await });

        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(!recv.is_finished(), "recv should wait for a byte that never arrives");

        timeout(Duration::from_secs(1), connections.close(id)).await??;
        let recv_result = timeout(Duration::from_secs(1), recv).await??;
        assert_eq!(recv_result.unwrap_err().kind(), std::io::ErrorKind::BrokenPipe);

        server.abort();
        Ok(())
    }

    /// A peer that sends nothing must not keep `reset` behind a blocked read.
    #[tokio::test]
    async fn reset_interrupts_a_blocked_recv() -> anyhow::Result<()> {
        let (connections, id, server) = peer_that_sends_nothing().await?;
        let reading = connections.clone();
        let recv = tokio::spawn(async move { reading.recv(id, const { NonZeroUsize::new(1).unwrap() }).await });

        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(!recv.is_finished(), "recv should wait for a byte that never arrives");

        timeout(Duration::from_secs(1), connections.reset(id)).await??;
        let recv_result = timeout(Duration::from_secs(1), recv).await??;
        assert_eq!(recv_result.unwrap_err().kind(), std::io::ErrorKind::BrokenPipe);

        server.abort();
        Ok(())
    }

    #[tokio::test]
    async fn outbound_connect_binds_the_listen_port() -> anyhow::Result<()> {
        let connections = TokioConnections::new(1024);
        let listen = connections.listen(SocketAddr::from(([127, 0, 0, 1], 0))).await?;
        let (id, _accepted) = connect_elsewhere(&connections).await?;
        let local = connections.local_addr(id).await?;
        assert_eq!(local, SocketAddr::new(listen.ip(), listen.port()));
        connections.close(id).await?;
        Ok(())
    }

    #[tokio::test]
    async fn outbound_connect_can_use_an_ephemeral_port() -> anyhow::Result<()> {
        let connections = TokioConnections::with_bind_outbound_to_listen_port(1024, false);
        let listen = connections.listen(SocketAddr::from(([127, 0, 0, 1], 0))).await?;
        let (id, _accepted) = connect_elsewhere(&connections).await?;
        let local = connections.local_addr(id).await?;
        assert_ne!(local.port(), listen.port());
        connections.close(id).await?;
        Ok(())
    }

    #[tokio::test]
    async fn outbound_connect_reaches_the_other_address_family() -> anyhow::Result<()> {
        let Ok(v6_listener) = TcpListener::bind(("::1", 0)).await else {
            eprintln!("skipping address family test; no IPv6 loopback");
            return Ok(());
        };
        let v6_remote = v6_listener.local_addr()?;
        let v4_listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let v4_remote = v4_listener.local_addr()?;

        for (listen, listener, remote) in [
            (SocketAddr::from(([127, 0, 0, 1], 0)), v6_listener, v6_remote),
            (SocketAddr::from((std::net::Ipv6Addr::LOCALHOST, 0)), v4_listener, v4_remote),
        ] {
            let connections = TokioConnections::new(1024);
            connections.listen(listen).await?;
            let accept = tokio::spawn(async move { listener.accept().await.map(|(stream, _)| stream) });
            let id = connections.connect(Peer::try_from(remote)?, Duration::from_secs(1)).await?;
            accept.await??;
            assert_eq!(connections.local_addr(id).await?.is_ipv4(), remote.is_ipv4());
            connections.close(id).await?;
        }
        Ok(())
    }

    #[tokio::test]
    async fn dual_stack_listener_accepts_an_ipv4_client() -> anyhow::Result<()> {
        let connections = TokioConnections::new(1024);
        let listen_addr = SocketAddr::from((std::net::Ipv6Addr::UNSPECIFIED, 0));
        let Ok(addr) = connections.listen(listen_addr).await else {
            eprintln!("skipping dual-stack test; cannot listen on [::]");
            return Ok(());
        };
        let client = TcpStream::connect(("127.0.0.1", addr.port())).await;
        // `[::]` is IPv6-only where net.ipv6.bindv6only=1, and on Windows.
        let Ok(client) = client else {
            eprintln!("skipping dual-stack test; the [::] listener does not accept IPv4");
            return Ok(());
        };
        let (peer, id) = timeout(Duration::from_secs(1), connections.accept(listen_addr)).await??;
        assert_eq!(peer, Peer::try_from(client.local_addr()?)?);
        connections.close(id).await?;
        Ok(())
    }

    async fn connect_elsewhere(connections: &TokioConnections) -> anyhow::Result<(ConnectionId, TcpStream)> {
        let remote_listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let remote = remote_listener.local_addr()?;
        let accept = tokio::spawn(async move { remote_listener.accept().await.map(|(stream, _)| stream) });
        let id = connections.connect(Peer::try_from(remote)?, Duration::from_secs(1)).await?;
        let accepted = accept.await??;
        Ok((id, accepted))
    }

    #[tokio::test]
    async fn wildcard_listen() -> anyhow::Result<()> {
        let connections = TokioConnections::new(1024);
        let listen_addr = SocketAddr::from(([0, 0, 0, 0], 0));
        let addr = connections.listen(listen_addr).await?;
        // this is needed because we’ll want to bind to wildcard, not to some interface address, for outgoing
        assert_eq!(addr.ip(), IpAddr::from([0, 0, 0, 0]));
        Ok(())
    }

    #[tokio::test]
    async fn bind_and_accept_a_client_connection() -> anyhow::Result<()> {
        // Create a TokioConnections instance and bind a TCP listener
        // to an ephemeral port.
        let connections = TokioConnections::new(1024);

        let listen_addr = SocketAddr::from(([127, 0, 0, 1], 0));
        let addr = connections.listen(listen_addr).await?;

        // Start a client that connects to the listener and
        // sends "hello", expecting "world" in response.
        let client: JoinHandle<std::io::Result<()>> = tokio::spawn(async move {
            let mut stream = TcpStream::connect(addr).await?;
            stream.write_all(b"hello").await?;

            let mut buf = String::new();
            stream.read_to_string(&mut buf).await?;
            assert_eq!(&buf, "world");

            Ok(())
        });

        // Receive "hello" from the client and respond with "world".
        let connection_id = timeout(Duration::from_secs(1), connections.accept(listen_addr)).await??.1;
        let result = connections.recv(connection_id, const { NonZeroUsize::new(5).unwrap() }).await?;
        assert_eq!(result.as_ref(), b"hello");

        connections.send(connection_id, non_empty(b"world")).await?;
        connections.close(connection_id).await?;

        client.await.expect("client task panicked")?;
        Ok(())
    }

    #[tokio::test]
    async fn shutdown_releases_listener() -> anyhow::Result<()> {
        let connections = TokioConnections::new(1024);
        let addr = connections.listen(SocketAddr::from(([127, 0, 0, 1], 0))).await?;

        assert!(connections.shutdown().await.is_empty());

        let listener = TcpListener::bind(addr).await?;
        assert_eq!(listener.local_addr()?, addr);
        Ok(())
    }

    #[tokio::test]
    async fn shutdown_rejects_new_listeners() -> anyhow::Result<()> {
        let connections = TokioConnections::new(1024);
        let address = SocketAddr::from(([127, 0, 0, 1], 0));
        let listening = connections.listen(address);

        assert!(connections.shutdown().await.is_empty());

        assert_eq!(listening.await.unwrap_err().kind(), std::io::ErrorKind::BrokenPipe);
        assert_eq!(connections.listen(address).await.unwrap_err().kind(), std::io::ErrorKind::BrokenPipe);
        assert!(connections.inner.tasks.lock().await.is_empty());
        Ok(())
    }

    #[test]
    fn accept_failure_only_stops_when_the_listener_is_unusable() {
        use std::io::{Error, ErrorKind};
        for kind in [ErrorKind::ConnectionAborted, ErrorKind::HostUnreachable, ErrorKind::PermissionDenied] {
            assert_eq!(accept_failure(&Error::from(kind)), AcceptFailure::Connection, "{kind:?}");
        }
        assert_eq!(accept_failure(&Error::from(ErrorKind::NetworkDown)), AcceptFailure::Other);
        #[cfg(unix)]
        {
            let exhausted =
                if cfg!(target_os = "macos") { AcceptFailure::Connection } else { AcceptFailure::Resources };
            assert_eq!(accept_failure(&Error::from_raw_os_error(libc::EMFILE)), exhausted);
            assert_eq!(accept_failure(&Error::from_raw_os_error(libc::ENFILE)), exhausted);
            assert_eq!(accept_failure(&Error::from_raw_os_error(libc::ENOMEM)), exhausted);
            assert_eq!(accept_failure(&Error::from_raw_os_error(libc::ENOTSOCK)), AcceptFailure::Listener);
            assert_eq!(AcceptFailure::Listener.pause(), None);
        }
        #[cfg(target_os = "linux")]
        assert_eq!(accept_failure(&Error::from_raw_os_error(libc::EPROTO)), AcceptFailure::Connection);
    }

    #[tokio::test]
    async fn shutdown_unblocks_pending_accepts() -> anyhow::Result<()> {
        let connections = TokioConnections::new(1024);
        let addr = connections.listen(SocketAddr::from(([127, 0, 0, 1], 0))).await?;
        let mut accepting = connections.accept(addr);
        let mut waiting = connections.accept(addr);
        assert!(futures_util::poll!(&mut accepting).is_pending());
        assert!(futures_util::poll!(&mut waiting).is_pending());

        let (shutdown, accepted, waited) =
            timeout(Duration::from_secs(1), async { tokio::join!(connections.shutdown(), accepting, waiting) }).await?;
        assert!(shutdown.is_empty());
        assert_eq!(accepted.unwrap_err().kind(), std::io::ErrorKind::BrokenPipe);
        assert_eq!(waited.unwrap_err().kind(), std::io::ErrorKind::BrokenPipe);

        let error = timeout(Duration::from_secs(1), connections.accept(addr)).await?.unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe);
        let listener = TcpListener::bind(addr).await?;
        assert_eq!(listener.local_addr()?, addr);
        Ok(())
    }

    #[tokio::test]
    async fn shutdown_reports_all_listener_failures() -> anyhow::Result<()> {
        let connections = TokioConnections::new(1024);
        let messages = ["first listener failed", "second listener failed"];
        let tasks = [
            tokio::spawn(async move { panic!("{}", messages[0]) }),
            tokio::spawn(async move { panic!("{}", messages[1]) }),
            tokio::spawn(async { Err(std::io::Error::new(std::io::ErrorKind::ConnectionAborted, "accept failed")) }),
            tokio::spawn(async { Ok(()) }),
        ];
        for (port, task) in (1..).zip(tasks) {
            timeout(Duration::from_secs(1), async {
                while !task.is_finished() {
                    tokio::task::yield_now().await;
                }
            })
            .await?;
            connections.inner.tasks.lock().await.insert(SocketAddr::from(([127, 0, 0, 1], port)), task);
        }
        let address = connections.listen(SocketAddr::from(([127, 0, 0, 1], 0))).await?;

        let failures = connections.shutdown().await;
        assert_eq!(failures.len(), messages.len() + 1);
        for (failure, message) in failures.iter().zip(messages) {
            assert!(matches!(failure, ListenerError::Join(error) if error.is_panic()));
            assert!(failure.to_string().contains(message), "{failure}");
        }
        let ListenerError::Io(error) = &failures[messages.len()] else {
            panic!("expected a listener I/O error");
        };
        assert_eq!(error.kind(), std::io::ErrorKind::ConnectionAborted);
        assert_eq!(error.to_string(), "accept failed");
        let listener = TcpListener::bind(address).await?;
        assert_eq!(listener.local_addr()?, address);
        Ok(())
    }

    // HELPERS

    /// A connected peer that accepts and then sends no bytes.
    async fn peer_that_sends_nothing()
    -> anyhow::Result<(TokioConnections, ConnectionId, JoinHandle<std::io::Result<()>>)> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let addr = listener.local_addr()?;
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await?;
            let _held = stream;
            std::future::pending::<std::io::Result<()>>().await
        });
        let connections = TokioConnections::new(1024);
        let id = connections.connect(Peer::try_from(addr)?, Duration::from_secs(1)).await?;
        Ok((connections, id, server))
    }

    /// Listening socket whose accepted connections advertise an 8KiB receive window.
    #[cfg(not(windows))]
    fn listener_with_small_recv_window() -> std::io::Result<TcpListener> {
        let socket = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::STREAM, Some(socket2::Protocol::TCP))?;
        socket.set_recv_buffer_size(8 * 1024)?;
        socket.bind(&SocketAddr::from(([127, 0, 0, 1], 0)).into())?;
        socket.listen(16)?;
        socket.set_nonblocking(true)?;
        TcpListener::from_std(socket.into())
    }

    fn non_empty(data: &'static [u8]) -> NonEmptyBytes {
        Bytes::from_static(data).try_into().expect("test data must be non-empty")
    }
}
