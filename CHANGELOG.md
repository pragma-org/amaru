# Changelog

<!--
Keep a changelog that is human-readable and structured. Each version shall
have its own entry and, every change ought to be categorized as one of the
following types:

- `Added`: for new features.
- `Changed`: for changes in existing functionality.
- `Deprecated`: for soon-to-be removed features.
- `Removed`: for now removed features.
- `Fixed`: for any bug fixes.
- `Security`: in case of vulnerabilities.

Other guiding principles:

- Changelogs are for humans, not machines.
- There should be an entry for every single version.
- The same types of changes should be grouped.
- Versions and sections should be linkable.
- The latest version comes first.
- The release date of each version is displayed.
- Entry should follow a simple format:

  ```
  - **CRATE/AREA**: SHORT DESCRIPTION [(COMMA-SEPARATED PRS/ISSUES)]
    [\n]
    [OPTIONAL LONG DESCRIPTION]
  ```

  For example:

  ```
  - **amaru-ouroboros**: properly wipe KES key material in unused method `SecretKey::from_bytes` ([#881](https://github.com/pragma-org/amaru/issues/881))
  ```
-->

## [v10.11.20261224](https://github.com/pragma-org/amaru/releases/tag/v10.11.20261224)

### Added

- **amaru**: Use the global `--rocksdb-stats` flag or set `AMARU_ROCKSDB_STATS=true` to write RocksDB counters to the chain and ledger `LOG` files every five seconds. Statistics are disabled by default.

### Fixed

- **amaru-kernel**: Transaction witnesses keep their original encoding more faithfully when re-serialised.
- **amaru-ledger / amaru-consensus**: Forecast horizon checks now exclude the horizon slot itself.
- **amaru-ledger**: Constitutional committee votes are now counted once per member when several members authorize the same hot credential.
- **amaru-ledger**: Corrected deposit and refund accounting for some transactions.
- **amaru-ledger**: The node now rejects blocks whose body exceeds the maximum size set by the current protocol parameters.

### Security

- **amaru-protocols**: Prevented bursts of transient inbound handshakes (above `--peers-max-downstream` within 1s) from overflowing the connection manager's priority mailbox and crashing the node.

## [v10.11.20261217](https://github.com/pragma-org/amaru/releases/tag/v10.11.20261217)

### Changed

- **amaru-ledger**: From the Dijkstra era (protocol version 12), reward withdrawals no longer require the stake credential to have delegated to a DRep (CIP-181). Earlier protocol versions keep rejecting such withdrawals. ([#1774](https://github.com/pragma-org/amaru/issues/1774))

### Fixed

- **amaru-protocols**: Transactions that peers announce under a pre-Conway era tag are translated to the Conway format and relayed them as Conway transactions. ([#1665](https://github.com/pragma-org/amaru/issues/1665))
- **amaru-protocols**: the node no longer stops syncing, repeating `blocks.paused`, when the best-ranked peers for a block range have just been demoted by churn. Promoting a demoted peer again no longer logs `chainsync.reinitialized`. ([#1799](https://github.com/pragma-org/amaru/issues/1799))
- **amaru-uplc**: Memory used by an unusually large Plutus script evaluation is now freed once the script finishes.
- **amaru-network / amaru-protocols**: outbound connections to a peer whose address family differs from the listen address (e.g. an IPv6 peer while listening on `0.0.0.0`, the default) now use an ephemeral port instead of failing with "Address family not supported by protocol". Peer-sharing replies only advertise a local IP of the listen address's family.
- **amaru-network / amaru-protocols**: a dual-stack listener on `[::]` now accepts IPv4 clients; they arrive as IPv4-mapped IPv6 addresses, which were refused with "invalid input parameter". Share replies on such a bearer advertise the IPv4 address too, instead of the mapped form that receivers refuse.
- **amaru-uplc / amaru-ledger**: the node no longer rejects a transaction when an output carries a Plutus reference script whose program version number does not fit in 64 bits.
- **amaru-stores**: performance regression due to previous RocksDB tweaks that moved the SST block index into cache; causing the cache shard to overflow and resulting into increased lookup latency.
- **amaru-uplc**: evaluating Plutus constructors with many fields no longer allocates quadratically or reserves storage for unevaluated fields, preventing large memory spikes on wide or recursive constructors.
- **amaru-uplc**: repeatedly wrapping or unwrapping Plutus `Data` containers (`constrData`, `listData`, `mapData`, and their `un*` counterparts) now shares underlying list storage instead of copying elements on every call, reducing script evaluation memory usage.
- **amaru-uplc**: cost accounting for `equalsData`, `serialiseData`, and `unValueData` now walks `Data` trees iteratively and aborts as soon as the remaining budget is exceeded, preventing unbounded CPU work and stack overflows on deeply nested inputs.
- **amaru-uplc**: quadratic traversal in multi-scalar G1 and G2 multiplications.

## [v10.11.20261210](https://github.com/pragma-org/amaru/releases/tag/v10.11.20261210)

### Changed

- **amaru-protocols / amaru-consensus**: A peer that never answers the handshake is disconnected after 10 seconds. An inbound connection that sends no byte is closed after 5 seconds. A connection whose first segment is empty or is not the handshake is reset. An established inbound connection that stops using every responder and is otherwise unused is closed after 5 seconds. Peer selection does not dial that peer again for 2 minutes.
- **amaru**: the default peer limits are 50 upstream and 100 downstream. `--peers-max-upstream` and `--peers-max-downstream` still override them.
- **amaru / amaru-consensus / amaru-protocols / amaru-node**: `--peer` addresses stay connected when `--peers-max-upstream` is full and are not counted toward that limit. A `static` term in `--peers-mix` is ignored and logged; `static!n` keeps the first n addresses when more were configured. A one-way connection to such a peer is paired with an outbound dial, and a duplex connection is used in both directions. Above the soft downstream limit those peers stay connected instead of being closed after 1s. They are still refused past the hard limit.
- **amaru**: Snapshot creation and publishing now use `snapshots/<network>/` under the working directory. Creation keeps work files in `data/<network>/epoch-snapshots/` under the same directory. To reuse files beside the executable, point `--snapshots` and `--dist` at their previous locations.

### Fixed

- **amaru-protocols**: Allow clients to request more than 1000 blocks using the block fetch protocol ([#1565](https://github.com/pragma-org/amaru/issues/1565))
- **amaru-protocols**: A connection that has not finished the handshake can no longer make the node retain tens of megabytes. Bytes held before a mini-protocol handler is registered are limited to that protocol's opening request.
- **amaru**: peer probe reports a handshake timeout when the mini-protocol reaches its 10 second deadline. --timeout-handshake is a ceiling on that wait.
- **amaru-tui**: the Peers card drops a peer's older connection row when that socket and bootstrap name connect again, so a peer that reconnects does not stay listed once per attempt.
- **amaru**: a peer that closes before selection adopts the handshake is reported as disconnected. A peer with no chain intersection is not dialed again for two minutes, is left out of peer-sharing replies until that penalty has faded, and is less likely to be chosen afterwards.
- **amaru**: a peer that rolls back to a point this node does not have is banned. The chain store holds every header back to the snapshot it was seeded from, so that point is not a chain this node can follow.
- **amaru**: when every downstream slot is full, Amaru still answers a few more inbound connections so `cardano-cli ping` can read the tip. Those connections only answer, for 1s, and then close. The extra room is 30% of the downstream limit, and at least one connection. Anything beyond that is refused. ([#1576](https://github.com/pragma-org/amaru/issues/1576))
- **amaru-ledger**: forecast horizon calculation edge case at the start of an epoch is now correct.
- **amaru-ledger**: Plutus scripts with extra bytes after the flat program are rejected for all versions. V3 correctly rejects any bytes after the CBOR envelope.
- **amaru / amaru-consensus**: After bootstrap, the first epoch boundary no longer stops header sync when many upstream peers are connected. Amaru keeps adopting blocks instead of sitting idle until restart. ([#1762](https://github.com/pragma-org/amaru/issues/1762))
- **amaru-stores**: configure RocksDB internal options and caches to save ~400MiB of RAM usage without sacrificing on read/write performances (and actually improve them by ~7-8%).

## [v10.11.20261204](https://github.com/pragma-org/amaru/releases/tag/v10.11.20261204)

### Added

- **amaru**: `amaru peer probe <TARGET>... [OPTIONS]` checks TCP connect, N2N handshake (default max version 15), tip, peer-share, and optional keep-alive ping RTT. Targets are repeated arguments: `IP:PORT`, `HOSTNAME:PORT` (A/AAAA), or a bare DNS name for CIP-0155 SRV (`_cardano._tcp.<name>`). An SRV name expands to every usable record (priority order) and each resolved peer is probed. `--timeout` (default `5s`) is a per-target wall clock from TCP connect; multi-sample `--ping` adds the inter-ping gaps to that budget. `--retry` also covers step timeouts (handshake/protocol) and wall-clock expiry; each attempt gets a fresh timeout budget. Put targets before options; optional-value flags use `=` (e.g. `--ping=5`). Use `--peer-check` to handshake each shared peer on its own session; optional extras are `ping`, `tip`, and `peer-share`.
- **amaru**: `--peers-sharing` (`AMARU_PEERS_SHARING`, default `true`) offers peer sharing in the handshake and exchanges addresses with peers. `--peers-sharing false` turns it off, for example on a block producer that only connects to its own relays: the handshake then offers sharing as disabled, so the node neither asks peers for addresses nor answers their requests. ([#1632](https://github.com/pragma-org/amaru/issues/1632))

### Changed

- **amaru**: removes the systematic long-lived in-memory cache of two full stake distributions in favor of an ongoing background computation for rewards and new distribution and a stake distribution resource for the consensus accessed via a dedicated effect. ([#1444](https://github.com/pragma-org/amaru/issues/1444))
- **amaru-protocols**: handshake decode accepts legacy peer-sharing wire value `2` (`PeerSharingPrivate` on NtN v11/v12) as enabled, matching newer Haskell interop so gOuroboros/Dingo `QueryReply` tables no longer fail to decode.
- **amaru**: `node run` shows the dashboard with `--tui` (`AMARU_TUI`, default `true`). `--no-tui` and `--tui-off` are shorthands for `--tui false`. `AMARU_TUI_OFF=true` and `AMARU_NO_TUI=true` still disable the dashboard.
- **amaru**: Migrated from `--software-tag-off` cmdline option to `--software-tag <BOOL>` defaulting to `true`.

### Fixed

- **amaru-ledger**: fix the setting of the fallback DRep when a pool is retiring or changes it rewards account. ([#1344](https://github.com/pragma-org/amaru/issues/1344))
- **amaru-ledger**: no longer rejects a block containing a phase-2 invalid transaction whose reference scripts exceed the per-transaction size limit
- **amaru**: `peer probe` Accept sessions offer full-duplex version data and pre-buffer both mux directions (same as an outbound node), so handshakes and follow-up tip/ping/peer-share against peers that return their local `VersionData` (for example gOuroboros/Dingo) no longer fail with `version data is not the agreed record` or an immediate mux exit.
- **amaru-ledger**: A pool that re-registers and then schedules a retirement twice, with the first retirement due at the next epoch boundary, no longer loses its re-registration.
- **amaru-consensus / amaru-ledger / amaru-protocols**: Peer sharing no longer sends loopback or private addresses (RFC 1918, `100.64.0.0/10`, link-local, IPv6 unique local) to peers reached over a public address, and no longer accepts or dials such addresses when a public peer shares them. A local upstream such as `127.0.0.1:3001` is therefore not advertised to remote peers. Nodes that share peers over loopback or a private network still exchange those addresses with each other. Pool relays registered at a `100.64.0.0/10` address are no longer used as peer candidates. ([#1635](https://github.com/pragma-org/amaru/issues/1635))
- **amaru-ledger**: ensures that DRep expiry is tracked correctly in the volatile DB and persisted in the immutable. This was a genuine oversight from a previous refactor that was left unaddressed. ([#1729](https://github.com/pragma-org/amaru/issues/1729))
- **amaru-kernel**: reject headers / header bodies with an indefinite-length CBOR array.
- **amaru-pure-stage**: drop failed stages from registered senders to prevent memory-leak on many failed retry attempts. ([#1753](https://github.com/pragma-org/amaru/issues/1753))
- **amaru-protocols**: reject connection prior to handshake when inbound cap is met; instead of registering protocol inbound buffers for any pending connection. ([#1755](https://github.com/pragma-org/amaru/issues/1755))
- **amaru-kernel**: swap monetary and treasury expansion rates in protocol parameter updates.
- **amaru-ledger**: allow ratification of new committee after a state of no-confidence.

## [v10.11.20261127](https://github.com/pragma-org/amaru/releases/tag/v10.11.20261127)

### Added

- **amaru**: `amaru pool create` generates cold keys and an issue counter offline, with optional payment and owner/reward stake key pairs. Prints the pool ID and generated verification keys and addresses as JSON to stdout; payment keys without stake keys produce an enterprise address with no staking rights. Existing output files are never replaced.
- **amaru**: generate pool cold keys and an issue counter offline with `amaru pool cold create`, then create operational certificates with `amaru pool cert create`. Keys are raw bytes; counters and certificates are binary CBOR. Legacy cardano-cli envelopes remain accepted as inputs.
- **amaru**: `amaru transaction sign` signs binary CBOR Conway transactions offline with one or more payment, stake, or pool cold signing keys, supplied as raw 32-byte seeds or cardano-cli text envelopes.
- **amaru-node**: embedded applications can submit transactions, inspect mempool contents, and subscribe to insertion and removal events. Slow subscribers are notified when they miss events.
- **amaru-consensus**: `cardano_node_metrics_forks_counter` counts the times the adopted chain switched to a fork and rolled back at least one block. The metric appears after the first such switch.
- **amaru-protocols**: the connection manager reports `cardano_node_metrics_connectionManager_duplexConns_int`, the number of connections whose handshake agreed on full duplex.
- **amaru-consensus**: block propagation is reported with the cardano-node metric names. `cardano_node_metrics_blockfetchclient_blockdelay_real` is the time in seconds from a block's slot start to the reception of its body. `cardano_node_metrics_blockfetchclient_blockdelay_cdfOne_real`, `cdfThree_real` and `cdfFive_real` are the shares of recent blocks received within 1, 3 and 5 seconds. `cardano_node_metrics_blockfetchclient_lateblocks_counter` counts blocks received more than 5 seconds after their slot start. As in cardano-node, blocks are ignored after startup until one arrives within 20 seconds of its slot start, and every fetched block counts after that. The shares cover the last k/2 blocks. The shares appear once 45 blocks have been measured.

### Changed

- **amaru**: block propagation lines include the block slot and height. `block.received` also includes the raw block size in bytes. `tip.adopt` includes `adopt_kind`: `roll_forward` or `fork_switch`.
- **amaru**: `header.announced`, `block.requested`, `block.received`, and `block.adopted` are always debug, including while the node is live. `block.adopted` is recorded for every block placed on the best chain, including the blocks between a fork and the new tip. `tip.adopt` logs only the new tip: while syncing, at most one info line per second; once live, one info line per block.
- **amaru**: `node run` logs `node.run` at info once the peer listener is bound and, when enabled, the submit API has bound. The line names this binary's version, the node-to-node versions offered, the network, and the node-to-node listen addresses. `submit_api` is the address that API bound, and is omitted when the API is disabled. Port 0 is replaced by the assigned port. A failed submit API bind does not emit this line. The versions and listen addresses are lists. The configuration dump stays on the `amaru::cli` span of the same name.
- **amaru**: a completed handshake logs the negotiated node-to-node version, whether diffusion is initiator-only, and whether peer sharing is enabled. `connection_died_handled` includes `conn_id`. Orderly shutdown of `node run` logs `lifecycle.shutdown` with `reason=node_restart` before connections are closed.
- **amaru**: `amaru pool schedule inspect` also reports the pool id and the epoch nonce the schedule was computed with.
- **amaru-protocols**: `connection.handshake_refused` and `connection.handshake_query_reply` carry `peer`, `conn_id` and `role`, so a refused handshake can be traced to a remote address and a direction. ([#1634](https://github.com/pragma-org/amaru/issues/1634))
- **amaru**: loading a legacy cardano-cli text envelope emits `envelope.legacy` under `amaru::io` at trace level with its envelope type and path, including VRF keys, certificates, and counters. Raw key and binary CBOR files do not emit this event.

### Fixed

- **amaru-node**: mempool validation now carries each accepted transaction's ledger state into the next validation, preventing conflicting transactions from being admitted together and allowing valid transaction chains.
- **amaru-consensus**: only block producers report `cardano_node_metrics_currentKESPeriod_int`, from the wall-clock KES period of their forging key. Relays no longer export it, so monitoring tools no longer show KES information for a node that cannot forge.
- **amaru**: `node run` can start on macOS when the system DNS configuration includes an IPv6 nameserver with an interface suffix such as `%en0`.
- **amaru**: `chainsync.chain_lagging` is no longer logged for a node at the tip when two checks in a row fall in a long gap between blocks. The check stays quiet once the adopted tip has reached the height of the header seen at the previous check. ([#1631](https://github.com/pragma-org/amaru/issues/1631))
- **amaru-consensus**: chain selection breaks a tie between two tips of the same height on the VRF output of the header, as cardano-node does, instead of on the leader value derived from it. ([#1650](https://github.com/pragma-org/amaru/issues/1650))
- **amaru-node**: the HTTP submit API rejects transaction bodies larger than 64 KiB with 413, rejects trailing CBOR data with 400, and returns 503 when the node has stopped.

## [v10.11.20261112](https://github.com/pragma-org/amaru/releases/tag/v10.11.20261112)

### Added

- **amaru**: `amaru pool schedule inspect` exports a pool's schedule, stake share, and absolute and relative slots as JSON. It reads the nonce and stake from the chain and ledger databases, uses the selected built-in network, and formats times in the local timezone by default or UTC with `--time-utc`.

### Changed

- **amaru**: logging options are now scoped to `node run` and `mithril sync`. Use `--log-json`, `--log-export`, and `--log-otlp` (or `AMARU_LOG_JSON`, `AMARU_LOG_EXPORT`, and `AMARU_LOG_OTLP`); the previous option and environment names remain accepted as (now deprecated) aliases.
- **amaru**: commands without logging options no longer emit startup filter, observability, or build-version events.

### Fixed

- **amaru-kernel**: support more ways to decode rational numbers for protocol versions 10 and 11.
- **amaru-consensus**: don't revalidate invalid transactions received by the node unless the ledger tip changes.
- **amaru-protocols**: log an invalid transaction from a peer at the `DEBUG` level.

## [v10.11.20261112](https://github.com/pragma-org/amaru/releases/tag/v10.11.20261112)

### Added

- **amaru**: `amaru pool schedule inspect` exports a pool's schedule, stake share, and absolute and relative slots as JSON. It reads the nonce and stake from the chain and ledger databases, uses the selected built-in network, and formats times in the local timezone by default or UTC with `--time-utc`.

### Changed

- **amaru**: logging options are now scoped to `node run` and `mithril sync`. Use `--log-json`, `--log-export`, and `--log-otlp` (or `AMARU_LOG_JSON`, `AMARU_LOG_EXPORT`, and `AMARU_LOG_OTLP`); the previous option and environment names remain accepted as (now deprecated) aliases.
- **amaru**: commands without logging options no longer emit startup filter, observability, or build-version events.

### Fixed

- **amaru-kernel**: support more ways to decode rational numbers for protocol versions 10 and 11.
- **amaru-consensus**: don't revalidate invalid transactions received by the node unless the ledger tip changes.
- **amaru-protocols**: log an invalid transaction from a peer at the `DEBUG` level.

## [v10.11.20261105](https://github.com/pragma-org/amaru/releases/tag/v10.11.20261105)

### Added

- **amaru**: `amaru node run` warns at startup when the operating system does not report the wall clock as NTP-synchronized, or when its error bound exceeds 500 ms. Linux and macOS only. ([#1369](https://github.com/pragma-org/amaru/issues/1369))
- **amaru**: block forging now selects transactions from the mempool in insertion order. A transaction is skipped when it would exceed a block constraint (maximum body size, maximum execution units, or maximum reference script size). ([#1568](https://github.com/pragma-org/amaru/pull/1568))
- **amaru**: implement CIP-203, using producer ID 65 with a custom payload defined in [edr-040](engineering-decision-records/040-cip-0203-block-producer-identifer.md). [#1360][]
- **amaru**: forged block headers identify Amaru and its release day in the protocol version minor, following CIP-0203 (producer id `65`, payload defined in `docs/cip-0203/README.md`). Pass `--software-tag-off` (or set `AMARU_SOFTWARE_TAG_OFF=true`) to emit the CIP-0203 opt-out value `255` instead. [#1360][]
- **amaru**: add a new CLI dev command `software-tag` that can be used to decode a protocol version, or display the current tag this binary would forge blocks with. [#1360][]

### Changed

- **amaru**: incoming peer connections now listen on port 3001 by default (previously 3000). Set `--peers-listen-on` or `AMARU_PEERS_LISTEN_ON` to retain a different port.
- **amaru**: with OpenTelemetry enabled, metrics are now exported every second by default (previously every 60 seconds), including when running interactively with the TUI. Set `OTEL_METRIC_EXPORT_INTERVAL` (milliseconds) to use a different interval. The generated environment files (`/etc/default/amaru`, `/etc/sysconfig/amaru`, `.env.example`) now list it.
- **amaru-ledger**: the `phase_one` trace no longer has the `collateral_micros`, `collateral_return_micros` and `donation_micros` fields. Collateral checks are now timed under `inputs_micros` and `fees_micros`, the collateral return under `outputs_micros`, and the treasury donation under the new `treasury_micros` field, together with the declared treasury value check. `votes_micros` is now also recorded for transactions marked as failing phase-two validation.
- **amaru**: block forging is no longer restricted to test networks.

### Fixed

- **amaru-metrics**: the `amaru_consensus_*_duration_microseconds` histograms have buckets from 0.5 ms to 30 s. They used the OpenTelemetry default boundaries (0 to 10,000), meant for milliseconds, so nearly every header and block timing fell in the overflow bucket and percentiles could not be computed.
- **amaru-ledger**: a transaction or block carrying a witness whose verification key is not a valid Ed25519 point no longer crashes the node.
- **amaru-ouroboros**: align leader eligibility with the Cardano node at fixed-point rounding and threshold boundaries, for both block production and header validation. ([#1577](https://github.com/pragma-org/amaru/issues/1577))
- **amaru-ledger**: transactions whose witness set includes the datum for a collateral-return datum hash are accepted.
- **amaru-ledger**: transactions marked as failing phase-two validation now require the same signatures and scripts for their certificates, votes and proposals as any other transaction. ([#1004][])
- **amaru-ledger**: blocks are no longer rejected when a transaction marked as failing phase-two validation withdraws from an unregistered account, withdraws less than the full reward balance, or withdraws from an account with no DRep delegation.
- **amaru-ledger**: accept valid reference scripts whose UPLC version is not yet executable under the current protocol, while retaining version checks during execution. But, reject unavailable Plutus version upon deserialising.
- **amaru-kernel**: blocks and transactions that the Cardano node rejects are now rejected too, when a Plutus integer writes its bignum tag on more than one byte, when a reference script is followed by extra bytes, or when a transaction output or its redeemers write their map length on 8 bytes.
- **amaru-kernel**: Byron addresses are rejected when their derivation path or network magic attribute is malformed, and accepted when their payload writes its array length on more bytes than needed, as the Cardano node does.
- **amaru-kernel**: from protocol version 9, pointer addresses are rejected when the slot does not fit in 32 bits, when the transaction or certificate index does not fit in 16 bits, or when bytes follow the pointer, as the Cardano node does.
- **amaru-protocols**: the connection manager reports `cardano_node_metrics_connectionManager_inboundConns_int`, `_outboundConns_int` and `_unidirectionalConns_int`. The gauges were defined but never recorded, so dashboards and tools such as gLiveView could not show how many peers a node is connected to.
- **amaru-consensus**: block producers report `cardano_node_metrics_remainingKESPeriods_int`, `cardano_node_metrics_operationalCertificateStartKESPeriod_int` and `cardano_node_metrics_operationalCertificateExpiryKESPeriod_int` from their operational certificate and the wall-clock KES period, as cardano-node does. The ledger used to report `maxKESEvolutions` minus the absolute KES period, which read 0 on every public network. Nodes without forging credentials no longer export these metrics. ([#1561](https://github.com/pragma-org/amaru/issues/1561))
- **amaru-plutus**: a transaction that runs a Plutus script is now rejected when an input, a reference input or an output is at a Byron address. ([#1550](https://github.com/pragma-org/amaru/pull/1550))
- **amaru-plutus**: a transaction that runs a Plutus V1 script is now rejected when a reference input carries an inline datum. ([#1550](https://github.com/pragma-org/amaru/pull/1550))
- **amaru-ledger**: a governance proposal that sets the desired number of stake pools to zero is now rejected from protocol version 11, as the Cardano node does. It used to be accepted. ([#1550](https://github.com/pragma-org/amaru/pull/1550))
- **amaru-ledger**: a governance proposal that sets the cost of UTxO storage per byte to zero is now accepted at protocol version 9, the Conway bootstrap phase, as the Cardano node does. It used to be rejected. ([#1550](https://github.com/pragma-org/amaru/pull/1550))
- **amaru-ledger**: a transaction spending a script-locked input by datum hash is rejected when that datum is missing from its witness set, even if a reference input carries the same datum inline.
- **amaru-ledger**: potential integer overflow around fee and asset quantities, when summing up user-provided values.

## [v10.11.20261029](https://github.com/pragma-org/amaru/releases/tag/v10.11.20261029)

 ### Added

- **amaru**: `amaru pool cert inspect` prints the pool ID, sequence number, KES period, and KES verification key from an operational certificate.
- **amaru**: `amaru pool kes period` shows the current KES period and how many periods remain before key rotation is required.
- **amaru**: `amaru pool id inspect` derives the pool ID from a cold verification key file.
- **amaru**: `amaru pool vrf create --signing-key PATH --verification-key PATH` generates raw binary VRF keys for block production without replacing existing files. The node automatically accepts raw signing keys and cardano-cli JSON text envelopes.
- **amaru**: `amaru pool vrf inspect --verification-key PATH` prints the VRF key hash from a raw verification key generated by `amaru pool vrf create`.

### Changed

- **amaru**: KES key pairs are generated with `amaru pool kes create`. The former `amaru keys kes create` command is removed.
- **amaru**: logs, errors and `amaru dev chain dump` show stake pool IDs in bech32 (`pool1…`) rather than hex.
- **amaru-uplc**: release builds now explicitly use the faster LGPL-licensed Malachite backend for integer arithmetic, while regular builds continue to use Dashu. See `THIRD_PARTY_NOTICES.md` for the applicable notices.
- **amaru-uplc**: rework uplc turbo benchmarks and uplc conformance to emit JSON results aggregated into a report. Both datasets have also been cleaned up and reorganised more logically.
- **amaru-uplc**: turn runtime arguments into a chain of pointers, rather than a vec.

### Fixed

- **amaru**: Linux (musl) release binaries no longer segfault at startup or shutdown. They are linked with a pinned zig 0.15.2, because zig 0.17 lets libc allocations bypass jemalloc.
- **amaru-node**: startup reliably reports listener bind errors, including an occupied port, when the network manager exits immediately after the failed bind.
- **amaru-ledger**: transactions whose Plutus redeemers declare execution units summing past 2^64 are rejected, instead of wrapping the totals.
- **amaru-ledger**: reject transactions that delegate stake or votes from an unregistered stake credential, or that update an unregistered DRep.
- **amaru-ledger**: transactions without redeemers are rejected when a collateral input lacks its owner's signature.
- **amaru-ledger**: transactions spending a Byron redemption-address input or naming one as collateral are rejected for a missing witness.
- **amaru-ledger**: treasury donations from transactions that fail phase-two script validation are no longer credited to the treasury.
- **amaru-uplc**: prevent byte-string builtin results from retaining global-allocator buffers after an evaluation arena is reset, reducing memory growth across repeated script evaluations.
- **amaru-uplc**: optimize out unnecessary allocations of empty vectors.
- **amaru-kernel**: fixed the decoding of port, constitution, `invalid_transactions` and `pool_metadata` content hash.
- **amaru-uplc**: move machine version checks to parsing-time instead of execution-time to match Haskell's behavior.
- **amaru-uplc**: fix 'is_constr_case_available' check wrongly assuming min protocol version 10.
- **amaru-uplc**: lazily discharge UPLC machine final value, avoiding extra (unpaid) runtime cost when not needed.
- **amaru-ledger**: a transaction whose fee or outputs add up to 2^63 lovelace or more is rejected as not value-conserved, instead of crashing the node.
- **amaru-kernel**: implement the same faulty logic as the Haskell node for decoding invalid transactions in Conway.
- **amaru-kernel**: check the uniqueness of the Plutus scripts during decoding.

## [v10.11.20261022](https://github.com/pragma-org/amaru/releases/tag/v10.11.20261022)

### Added

- **amaru**: `--log-output PATH:FILTER` (or `AMARU_LOG_OUTPUT`) writes an extra log file without replacing the terminal, the TUI, or OpenTelemetry. Repeat the flag for more files. The value is split at the first colon. A path ending in `.ndjson` uses the same JSON format as `--with-json-traces`, one object per line; any other path is text. Span close lines include busy and idle time. `amaru --log-output effects.ndjson:amaru_pure_stage::effect=debug node run` records how long each external effect runs.
- **amaru**: `amaru dev env generate` to generate a (curated) list of environment variables available for Amaru main commands, acting as a configuration file.
- **amaru**: `amaru keys kes create --signing-key PATH --verification-key PATH` generates raw binary KES key files without replacing existing files. Use `--key-format=compatible` for cardano-cli JSON text envelopes. The node accepts either KES signing-key format automatically.
- **amaru**: `snapshot epochs` lists available starting epochs from published bootstrap snapshots, in ascending order, for use with `node bootstrap --epoch`.
- **amaru**: conformance reports for uplc, uplc turbo, ledger rules and cbor decoding as release artifacts.
- **amaru**: header forward, fetch wait, block fetch, and fork switch are spans on `amaru::network`, parented on the `roll_forward.process` span. Blockperf lines for a header carry that span's trace id. A rejected header logs its lifecycle once.
- **amaru**: on preprod, preview, and other testnets, `amaru node run` forges blocks when given `--operator-kes`, `--operator-vrf`, and `--operator-cert` (unencrypted cardano-cli files). Mainnet refuses those flags. Omitting them leaves the node a follower. Startup fails when the certificate's cold signature does not verify, or when its sequence number is not the chain's counter for that pool or exactly one ahead.
- **amaru-bootstrap**: embedding applications can observe canonical bootstrap stages through a public API.
- **amaru-node**: Mithril sync shows block ingestion count, speed, and estimated time remaining in the terminal.
- **amaru-node**: embedding applications can run cancellable Mithril synchronization through a public API.
- **amaru-pure-stage**: a stage can try to send without waiting (`Queued`, `Full`, or `Gone`), and each stage can set its own mailbox size. The default stays 10. A call reports `NotAdmitted` when the deadline fired before the request was queued, and `TimedOut` when the request was queued and no reply came before the deadline.
- **amaru-tui**: double-click a value to copy it, or drag across a row to copy those characters. A peer address copies as `ip:port`. The screen stays still during the drag. On this Mac the text goes to the clipboard. Over tmux it also goes to the tmux paste buffer.

### Changed

- **amaru**: Debian and RPM environment files now list every supported node setting with its description, default, and expected type.
- **amaru**: a connection reports the remote peer's temperature (`none`, `maintenance`, or `diffusion`) when it changes, and the `connected` trace includes the local temperature. A share reply includes this node's listen address. A duplex inbound connection at maintenance runs peer-sharing. A peer that stays silent after a non-blocking transaction-id request is disconnected.
- **amaru**: a connection with nothing running locally and no remote initiator protocols is closed. A one-way connection that has already shown a remote initiator closes on the next cold round. Until that first initiator, and for a duplex connection, both sides stay up for 30 seconds after they go cold. Chain-sync `RequestNext` counts as the remote peer running chain-sync, the same as finding an intersection.
- **amaru**: a failed outbound connection attempt times out after 2 seconds. Each failure adds a large connection penalty, so healthier peers are dialed first. When no healthier peer can fill an open slot, the penalized peer is dialed anyway. A peer is not dialed again within 2 seconds of a connect attempt or a connection failure. ([#1428](https://github.com/pragma-org/amaru/issues/1428))
- **amaru**: align command-line with the guidelines from EDR-0019; as a consequence, many options (and their corresponding environment variables) have been renamed. However, aliases are in place so that existing scripts or usage of Amaru should keep working. Yet, old options and variables are now deprecated and will be remove in the future.
- **amaru**: block fetch asks further peers 30ms, 80ms, and 150ms after the first request, until every block in that request has arrived. A peer that returns only a prefix does not stop the later asks, and a slow first announcer no longer waits out the 5s fetch timeout before anyone else is asked. ([#1423](https://github.com/pragma-org/amaru/issues/1423))
- **amaru**: chainsync roll-forward completion is included in debug traces, with the header height and the peer's tip height.
- **amaru**: completed terminal progress bars disappear and are replaced by a log summarizing the completed work.
- **amaru**: outbound connections bind to the listen port. `--peers-ephemeral-outbound-port` leaves the local port to the kernel. If the listen port cannot be reused, the connect falls back to an ephemeral port.
- **amaru**: remove legacy commands that were deprecated and hidden away months ago.
- **amaru**: the connection manager and peer selection each keep one extra mailbox slot per allowed upstream and downstream peer, on top of the default of 10. The mux mailbox holds 24 messages. The chain-sync initiator mailbox holds the pipeline depth plus 4. A block-fetch handler mailbox stays at 10 unless its pipeline is deeper than 3.
- **amaru**: the connection manager refuses a new inbound handshake once `max_inbound` live inbound connections exist. The default is 10, and the node sets it from the downstream peer target.
- **amaru**: the operational certificate for block forging is passed with `--operator-cert` (or `AMARU_OPERATOR_CERT`). The legacy `--operational-certificate` and `AMARU_OPERATIONAL_CERTIFICATE` are still accepted.
- **amaru-kernel**: use RustCrypto hash implementations for BLAKE2b, SHA-2, SHA-3, Keccak, and RIPEMD.
- **amaru-protocols**: block-fetch peer timeouts are logged as warnings instead of errors.
- **amaru-tui**: each chainsync peer row shows the signed gap from that peer's latest roll-forward (`ChainSync`) and advertised tip (`Adopted`) to this node's adopted height. Positive means the peer is ahead.
- **amaru-tui**: each peer row shows a header announcement score. The first peer to announce a header scores 6, the second scores 3, and the third scores 1.
- **amaru-tui**: the peer table's Adopt column is the time from receiving the block to adopting it. Each peer row shows the share of recent live arrivals within 1s, 3s, and 5s.
- **amaru-tui**: the peers title shows maintenance peers as a dimmer `+N` after each diffusion count, as in `10+3 up / 8+1 dn`. A side with no maintenance peers shows only the diffusion count.
- **amaru-uplc**: rework uplc turbo benchmarks and uplc conformance to emit JSON results aggregated into a report. Both datasets have also been cleaned up and reorganised more logically.

### Removed

- **amaru**: remove the `amaru dev ledger` command group, including `convert`, `states`, `nonces`, and the hidden `reset` command. Use `amaru node rollback --epoch` to reset to an epoch.

### Fixed

- **amaru**: `amaru mithril sync` requires `--network` or `AMARU_NETWORK`; it no longer defaults to preprod.
- **amaru**: `cardano-cli ping` from cardano-cli 11.2 onwards completes the handshake again. That client offers node-to-node version 16 alongside versions 14 and 15; version 16 is kept as raw CBOR and the node still agrees version 15. ([#1425](https://github.com/pragma-org/amaru/issues/1425))
- **amaru**: `chainsync.chain_lagging` is logged when near-now headers have been arriving for a minute and the adopted tip is not getting closer to the wall clock. It stays quiet while sync is still adopting faster than 10 blocks per second, including while sync is finishing. ([#1396](https://github.com/pragma-org/amaru/issues/1396))
- **amaru**: a VRF signing key from `cardano-cli conway node key-gen-VRF` loads. The file is the 32-byte seed followed by the verification key.
- **amaru**: a block fetch that cannot hand its request to a peer now hits that request's timeout and continues, instead of waiting forever and leaving the node stuck. ([#1453][])
- **amaru**: a fork switch logs each block it adopts. Those blocks, other than the new tip, are recorded as validated headers, so a later chain prune does not report them as pruned.
- **amaru**: a fork switch that is replaced reports its own duration. A different fork's span is no longer reused.
- **amaru**: a notice that an old connection died is not counted as a failed dial when a later dial to that peer is already in progress.
- **amaru**: a peer that does not answer a share request within 60 seconds drops that connection. The node does not ask again on it.
- **amaru**: adopting a block records its header lifecycle as valid. A chain-selection notice that is still queued when the node stops no longer leaves that block without one.
- **amaru**: after a chain switch, a block forged in the adopted block's slot extends that block's parent.
- **amaru**: block fetch reads which connections may initiate from the peer resource. A connection no longer sends that fact to the connection manager, so a full tip burst cannot deadlock the two.
- **amaru**: block propagation can be followed on its own. `AMARU_LOG=off,amaru::blockperf=info` prints, for each block, the first three peers that announced the header (`header.announced`, with rank), the peers asked for the body (`block.requested`), each peer that delivered the body in arrival order (`block.received`), and local adoption (`block.adopted`). The logging is at DEBUG level while syncing. ([#1396](https://github.com/pragma-org/amaru/issues/1396))
- **amaru**: chainsync stops when a peer has no intersection, and when a peer rolls back to a point this node does not have. The rollback waits 180 seconds before that peer is used upstream again. Neither case bans the peer.
- **amaru**: ledger shutdown warns after 10 seconds and waits up to 60 seconds by default. Timeouts identify pending work, and embedders can retry cleanup before reusing stores.
- **amaru**: once a demotion period has elapsed, peer selection clears it even when the upstream slots are full, and does not keep running a full selection round every second.
- **amaru**: only a failed connect or a dial that never finishes holds off the next dial. Starting a dial, or a connection that closed, does not. A replacement dial after a close is not cancelled when that same close is seen again.
- **amaru**: report errors on stderr when tracing isn't available on specific commands.
- **amaru**: starting with many upstream peers no longer panics when connection attempts fail together, or when many name lookups fail or many peers are demoted at the same time. ([#1428](https://github.com/pragma-org/amaru/issues/1428))
- **amaru**: startup no longer logs `db_chain.initialize` when the chain store does not contain the ledger tip. The process still exits with the mismatch error.
- **amaru**: the death of an outbound bearer rejected as a duplicate no longer counts as a failed dial, and does not add connection malus, while that peer still has a live connection.
- **amaru**: the trace catalog describes an unknown pool retirement, an unknown reward reset, a DRep registration without a deposit, an unknown DRep removal, and an unknown DRep expiry refresh as those skips.
- **amaru-consensus**: a node whose ledger and chain store are both still at origin no longer stops block fetch during startup recovery. Recovery still stops when the ledger is at origin but the chain store already has a candidate.
- **amaru-kernel**: by definition, a transaction output cannot be at a reward address.
- **amaru-kernel**: fix some decoding gaps and made all the decoders conformant w.r.t the [`cbor-dataset` repository](https://github.com/r2rationality/cardano-cbor-dataset/pull/1).
- **amaru-kernel**: fixed the decoding of port, constitution, `invalid_transactions` and `pool_metadata` content hash.
- **amaru-kernel**: fixed the ordering of multi assets.
- **amaru-ledger**: DReps registered and deregistered within one block no longer produce spurious "unknown drep" errors during persistence.
- **amaru-mithril**: snapshot downloads use less CPU to track progress as the number of immutable files grows.
- **amaru-node**: `amaru mithril sync --until-slot` downloads immutable files only through the chunk containing the requested slot.
- **amaru-node**: `amaru mithril sync` can resume from stores created by `amaru node bootstrap`, including stores whose chain has no adopted best tip yet.
- **amaru-node**: node startup rejects incompatible ledger and adopted-chain tips and reports that recovery or rebootstrap is required.
- **amaru-node**: shutdown cancels and joins the rewards worker before reporting cleanup complete. A worker that cannot stop within the ledger shutdown timeout reports incomplete cleanup.
- **amaru-node**: startup fails when the chain store is missing the ledger tip header. A bootstrap snapshot stores that tip without its parent block. Forging in the snapshot tip's own slot is skipped when that parent header is absent.
- **amaru-node**: startup reports ledger lock contention separately from other `LOCK` file errors, retains the underlying error for embedders, and identifies whether a read-only check or writable open failed. Lock errors no longer suggest deleting the `LOCK` file.
- **amaru-protocols**: BlockFetch rejects requests whose endpoint slot does not match the requested block hash.
- **amaru-protocols**: a connection stays up when a peer starts a mini-protocol this node will serve before that protocol's handler is registered. On a connection this node accepted, that includes a handshake that arrives before the handshake handler is registered.
- **amaru-protocols**: chainsync no longer closes the connection when a peer pipelines headers. The ingress buffer for that protocol was 5760 bytes (the handshake and peer-sharing limit) instead of 462000 bytes. Block-fetch, tx-submission, and keep-alive now use the same ingress limits as cardano-node.
- **amaru-protocols**: fixed transition of the initiator from Diffusion to Maintenance so that churned connections are not forcibly closed.
- **amaru-stores**: immutable epoch snapshots allow concurrent readers, avoiding database lock failures during restarts and bootstrap handoffs.
- **amaru-tui**: a chainsync roll-forward replaces that peer's advertised tip, including when the new tip is lower. A tip one block behind the header it just sent still shows the header height.
- **amaru-tui**: on a large terminal the dashboard keeps the full height and uses at most 65,536 characters. The columns past that stay blank.
- **amaru-tui**: the peers view keeps one row per live connection, including use reported before that connection is adopted. A closed connection is removed.
- **amaru-uplc**: bound `writeBits` input at pv11.
- **amaru-uplc**: correctly cost strings at pv10.
- **amaru-uplc**: do not allow case on constants at v10.
- **amaru-uplc**: do not run scripts with disallowed plutus language versions.
- **amaru-uplc**: evaluate `shiftByteString` and `rotateByteString` when arg is outside i64 bounds at pv10.
- **amaru-uplc**: fix 'is_constr_case_available' check wrongly assuming min protocol version 10.
- **amaru-uplc**: fix a costing bug when working with some polymorphic types.
- **amaru-uplc**: fix a panic when shiftByteString is called with a whole byte shift.
- **amaru-uplc**: lazily size builtin arguments depending on the costing function; instead of systematically doing it upfront. Mean and median VM execution time reduced by ~20% thanks to this.
- **amaru-uplc**: move machine version checks to parsing-time instead of execution-time to match Haskell's behavior.
- **amaru-uplc**: prevent a crash by wrapping negative consByteString input modulo 256 for Plutus V1/v2. This matches the Haskell behavior.
- **amaru-uplc**: prevent a crash when using integers outside [0, 2^64) in constrData.
- **amaru-uplc**: refresh cost models and associate them to _semantics_ instead of _plutus version_.
- **amaru-uplc**: reject flat encoded values with extraneous tags.
- **amaru-uplc**: reject out of range indexByteString and indexArray indices.
- **amaru-uplc**: reject out-of-range integer arguments to arithmetic Plutus builtins under the current ledger semantics, matching the Cardano reference evaluator.
- **amaru-uplc**: reject weak Ed25519 identity tuples and uncompressed secp256k1 public keys in Plutus signature builtins.
- **amaru-uplc**: saturate dropList cost instead of panicking beyond a u64.

## [v10.11.20260925](https://github.com/pragma-org/amaru/releases/tag/v10.11.20260925)

### Added

- **amaru-node**: embedders can await node shutdown, inspect component failures, and restart on another network after stores and listeners close.
- **amaru-node**: startup reports typed errors for invalid configuration, stores already in use, incompatible chain-store versions, and detected ledger/chain-store mismatches.

### Changed

- **amaru-pure-stage**: session typestate remainders print as `Choice`/`Par`/`Repeat` over tuples of at most 10 steps. `reveal_remainder!(session)` dumps the remainder as a compile-time panic.

### Fixed

- **amaru**: completed terminal progress bars remain on their own line instead of merging with later logs.
- **amaru**: panics restore the terminal dashboard and stop further dashboard rendering before printing diagnostics, so the crash remains visible even during dashboard startup or shutdown.
- **amaru-consensus**: performance worker panic logs now include the panic message when it is a string.
- **amaru-ledger**: expired governance proposals now prune their descendants, preventing synchronization from stopping at the following epoch boundary. ([#1381](https://github.com/pragma-org/amaru/issues/1381))
- **amaru-network**: shutting down an idle listener no longer hangs while an accept call is waiting for a connection.
- **amaru-uplc**: deeply nested UPLC programs and constants no longer crash the node with a stack overflow during FLAT encoding, FLAT decoding, or result reconstruction.

## [v10.11.20260918](https://github.com/pragma-org/amaru/releases/tag/v10.11.20260918)

### Added

- **amaru-tui**: keyboard controls can be remapped with comma-separated `key=alias` entries in `AMARU_TUI_ALIASES`; `ctrl+` and `shift+` denote Ctrl and Shift. Startup reports conflicting bindings instead of accepting ambiguous controls.
- **amaru-tui**: copy mode can write logs to a file in the working directory. Click one log line and click another to mark a time range (a later click moves the nearer end; drag also works). The range stays put if you then change the level or regex filter. `e` writes the currently visible lines in that range, or every visible line if nothing is selected, as plain text including the level column.

### Changed

- **amaru-kernel**: opaque byte values (raw blocks, mux frames, original CBOR, and similar) are lowercase hex in JSON and CBOR byte strings in binary traces, not arrays of integers, when serialized using `serde`.
- **amaru-tui**: copy mode still omits panel chrome. On log pages the mouse stays captured so a time range can be selected; on the Config page it is still released for native text selection.
- **amaru-tui**: log actions and shutdown now use compact confirmation menus; a second `q` or `y` confirms shutdown.
- **amaru-tui**: configuration tables now reserve space for complete option and parameter names, hiding the environment column on narrow terminals.

### Fixed

- **amaru**: make Mithril synchronization resume safely from verified immutable files and reject stale snapshots before replay.
- **amaru**: on restart, blocks that an earlier run marked invalid are re-validated. A false reject no longer leaves the node idle on a shorter stored chain while replay of the honest chain is ignored as duplicate headers.
- **amaru-kernel**: recursive data types (`NativeScript`, `PlutusData`, `Metadatum`) are now stack-safe and do not cause stack overflow when decoding deeply nested structures.
- **amaru-kernel**: reject Plutus data byte strings and bignum payloads longer than 64 bytes, in a definite-length encoding or in any chunk of an indefinite-length one.
- **amaru-kernel**: reject block headers whose KES signature is not exactly 448 bytes.
- **amaru-kernel**: reject blocks with mismatched transaction body and witness set counts, or out-of-bounds auxiliary data and invalid transaction indices.
- **amaru-kernel**: reject bootstrap witnesses whose chain code is not exactly 32 bytes from protocol version 12 onwards, and no longer panic when hashing a witness whose chain code has another length.
- **amaru-kernel**: reject indefinite-length CBOR arrays that hold extra elements beyond the record they encode, anywhere in a block or transaction.
- **amaru-kernel**: reject malformed Byron addresses in transaction outputs.
- **amaru-kernel**: reject transaction inputs whose index does not fit in 16 bits.
- **amaru-protocols**: a deeply nested CBOR mini-protocol message no longer crashes the node with a stack overflow while mux is splitting frames.
- **amaru-stores**: opening a ledger store before any snapshots exist returns a `NoStableSnapshot` error instead of panicking.

## v10.11.20260910 _[unreleased]_

### Added

- **amaru-protocols**: BlockFetch times out after 60s if the peer stalls while serving a range. ([#1303](https://github.com/pragma-org/amaru/pull/1303))
- **amaru-protocols**: `manager.peer.local_use_applied` is logged when a connection has finished changing local use (for example to Maintenance after an uninteresting demotion).
- **amaru**: `amaru-bootstrap.service` is now installed alongside amaru for Debian and RPM targets; this is a one-shot systemd service to bootstrap Amaru on first start.
- **amaru-tui**: the log pane thins older lines by severity (newest 70% keep debug and up, then 10% info and up, 10% warn and up, oldest 10% errors only), marks those cut-offs, and shows each bucket’s fill when the row is wide enough. `&` filters visible lines by regex, `/` highlights matches and jumps between them, and copy mode can still scroll.
- **amaru-tui**: the log scrollbar can be clicked and dragged to jump through the buffer. `|` focuses it for large keyboard steps (`↑↓`, page, home/end), and `@` jumps to a UTC time (`HH:MM[:SS]` or `YYYY-MM-DD[ HH:MM[:SS]]`). Log `↑`/`↓`/page/wheel now follow that same older/newer direction.
- **amaru-tui**: `w` or the log `[ WRAP ]` control turns off wrapping so `←`/`→` (and shift-wheel / horizontal wheel) pan long lines; the column offset is kept while scrolling vertically. Pane focus on a tab moved to `Ctrl-←`/`Ctrl-→`.
- **amaru**: `--tui-log-retention` / `AMARU_TUI_LOG_RETENTION` (default `100MiB`) caps how much log text the TUI keeps. SI suffixes (`kB`, `MB`) are powers of 1000; IEC suffixes (`KiB`, `MiB`) are powers of 1024.

### Changed

- **amaru-protocols**: handshake agrees version data per the node-to-node spec: network magics must match, initiator-only and query are OR, peer-sharing is AND. The initiator drops the connection if `MsgAcceptVersion` does not carry that record. ([#884](https://github.com/pragma-org/amaru/issues/884))
- **amaru-protocols**: mux SDU assembly waits indefinitely for the first header byte, then 10s for the rest of the first Handshake message and 30s afterwards. Exceeding that limit tears the connection down.
- **amaru**: the `mempool_max_bytes` startup trace field is now an IEC size such as `176 KiB` instead of a raw integer.
- **amaru-protocols**: a connection is one established session whose local use is None, Maintenance, or Diffusion. The manager no longer redials when a session drops; peer selection fills outbound slots. ([#736](https://github.com/pragma-org/amaru/issues/736))
- **amaru-protocols**: lowering local use sends `MsgDone` to the initiator mini-protocols and waits for them to finish (300s from Diffusion, 120s from Maintenance). Unexpected protocol death still tears the connection down.
- **amaru-consensus**: after an outbound handshake, the node starts diffusion (ChainSync, BlockFetch, PeerSharing) on that connection. Peer-sharing asks every 300s at first, then every 900s.
- **amaru-protocols**: BlockFetch and PeerSharing run only on connections whose local use is Diffusion.
- **amaru-consensus**: peer selection churns about 20% of Using peers per hour (worst first, never static bootstrap peers) by demoting them to Maintenance, without incrementing malus.
- **amaru-consensus**: ChainSync `IntersectNotFound` treats the peer as uninteresting as an upstream (retry after 120s), not as adversarial.
- **amaru-protocols**: outbound handshake now offers duplex. When both sides agree, responders run on that bearer; promoting an inbound connection to Diffusion starts our initiators there too. ([#751](https://github.com/pragma-org/amaru/issues/751), [#660](https://github.com/pragma-org/amaru/issues/660))
- **amaru-consensus**: peer selection prefers promoting a duplex inbound to Using instead of opening a second outbound connection; Using inbounds count toward the upstream target. ([#660](https://github.com/pragma-org/amaru/issues/660))
- **amaru-protocols**: connection traces include `local_use`, `duplex`, and `stopping`.
- **amaru-pure-stage**: a stage that stops on purpose is logged at debug. A stage that aborts because of an error still logs that error at info or above before exiting.
- **amaru**: `--peer-mix` / `AMARU_PEER_MIX` accepts an `inbound` group that shares Using slots with `static` / `shared` / `snapshot` / `ledger`. The default formula includes `inbound~6`. Omitting `inbound` means duplex inbound connections stay downstream-only. ([#1334](https://github.com/pragma-org/amaru/issues/1334))
- **amaru-protocols**: handshake offers node-to-node protocol version 15 by default, advertising CIP-0155 SRV support. Minimum offered version is still 11. ([#1332](https://github.com/pragma-org/amaru/issues/1332))
- **amaru**: the default `/etc/default/amaru` env configuration packages with Debian and RPM no longer define defaults backbone peers and enables JSON traces by default.

### Fixed

- **amaru-ledger**: accept committee hot-key authorizations and resignations from members that a pending `UpdateCommittee` action proposes to seat.
- **amaru-protocols**: BlockFetch waits for each block to be accepted by TCP before encoding the next, so a slow peer no longer unbounded-buffers. ([#1303](https://github.com/pragma-org/amaru/pull/1303))
- **amaru-protocols**: BlockFetch keeps the connection up if a new range is requested before the previous batch finishes. ([#1303](https://github.com/pragma-org/amaru/pull/1303))
- **amaru-tui**: switching the log pane to DEBUG no longer panics when the retained debug stream is larger than ratatui’s `u16` paragraph scroll; the pane renders a visible window around the tail instead of the whole buffer.
- **amaru-protocols**: the first peer-share request after an outbound handshake is no longer dropped.
- **amaru-bootstrap**: allow cancellation of the bootstrap process.
- **amaru-ledger**: Off-by-one error in constitutional committee member validity upper-bound check.

## [v10.11.20260903](https://github.com/pragma-org/amaru/releases/tag/v10.11.20260903)

### Added

- **amaru-kernel**: `PeerCandidate` is `Socket` (already a `Peer`), `Host` (hostname+port, A/AAAA) or `Srv` (DNS name). `Host`/`Srv` names are a validated [`DnsName`] (no colons, brackets, or IP literals). Outbound mix pools are `PeerCandidate`s (static included); Host/SRV names are resolved on each dial so DNS changes are picked up. Host lookup takes the first viable A/AAAA; SRV lookup tries `_cardano._tcp.<name>` in RFC 2782 priority order and stops at the first viable target address. Ledger relays pass through as candidates (socket, hostname+port, or CIP-0155 SRV when the port is omitted).
- **amaru-pure-stage**: `Effects::detach` runs an external effect without occupying the airlock. The transition is resumed with `()` immediately; when `run()` completes the interpreter applies the provided constructor and enqueues the value on the calling stage’s bulk mailbox.
- **amaru-tui**: the Peers card shows the bootstrap `PeerCandidate` next to a resolved socket address when that name came from a Host or SRV lookup.
- **amaru**: allow operators to select the OTLP providers constructed at startup with
  `--with-open-telemetry=<SIGNALS>` or `AMARU_WITH_OPEN_TELEMETRY=<SIGNALS>`; it accepts any comma-separated subset of
  `metrics`, `traces`, and `logs`, and defaults to all three signals when enabled without a value.

### Changed

- **amaru-consensus**: `BlockValidator` now runs the ledger on a dedicated thread that owns the ledger state exclusively; operations are requested through a bounded channel and answered via per-request reply channels, replacing the shared lock around the state. `BlockValidator` is no longer generic over the store types. ([#1094][])
- **amaru-protocols**: `NetworkOps::connect` takes a `Peer`. Outbound dialling no longer resolves names; that stays in peer selection.
- **amaru-node**: add world test simulation, both with generated fake chain and with a real chain fragment from preprod.
- **amaru-node**: `Telemetry::install` no longer reads `AMARU_OPEN_TELEMETRY_SIGNALS`; embedders that select OTLP signals must pass `TelemetryOptions` to `install_with_options`.

### Fixed

- **amaru-node**: the stake-distribution callback no longer holds a strong `Resources` handle, so dropping a node graph closes its dummy RocksDB ledgers instead of leaking file descriptors across simulation runs.
- **amaru**: replace repeated low-level OpenTelemetry export errors with batched state-transition messages: one warning listing unavailable signals, one info listing recovered signals, and a fresh warning after a later failure.
- **amaru-bootstrap**: emit phase lifecycle events and periodic progress heartbeats when bootstrap runs without a terminal, so redirected and service logs no longer appear stuck during long imports.
- **amaru-node**: attempt to flush and shut down every configured OpenTelemetry provider even when an earlier provider reports an error.

## [v10.11.20260827](https://github.com/pragma-org/amaru/releases/tag/v10.11.20260827)

### Added

- **amaru-node**: allow embedders to disable sysinfo-backed system metrics collection through `TelemetryOptions`.

### Changed

- **amaru-observability**: field rendering is declared on the schema (`%` Display, `?` Debug, otherwise `Serialize + JsonSchema`). Call sites no longer take `%` / `?`; `@` remains for `tracing::Value` passthrough. `amaru dev traces dump` emits the JSON-sink schema of each field. `Point` traces encode as `[slot, hash, height]` with a CBOR byte-string hash ([#1263](https://github.com/pragma-org/amaru/issues/1263)).
- **amaru-kernel**: `Hash` (and newtypes / `FixedBytes`) serialize as CBOR byte strings on the tracing path; JSON serde still uses hex. JSON/console/TUI/OTEL span sinks render those bytes as hex; OTEL logs keep byte strings.
- **amaru**: use the `amaru-observability` crate with all other amaru crates so that all tracing events have a schema (#1266).
- **amaru-ledger**: restructured script validations and sped up phase-one validation by up to ~11.5%


### Fixed

- **amaru-protocols**: cancel the tx-submission responder's inflight-fetch timeout as soon as the peer replies, so bursty inbound traffic cannot fill the priority mailbox and panic ([#1270](https://github.com/pragma-org/amaru/issues/1270)).
- **amaru-consensus**: resume outbound sync after a mux drop: forget the dead `Connected` entry before the replacement handshake, and do not immediately re-dial a banned static peer while the manager still holds the live connection ([#1265](https://github.com/pragma-org/amaru/issues/1265)).
- **amaru-consensus**: report clock-skew versus non-monotonic slot failures distinctly instead of the same “expected at least” message ([#1265](https://github.com/pragma-org/amaru/issues/1265)).
- **amaru-protocols**: include the `Peer` on mux receive/send failure logs ([#1265](https://github.com/pragma-org/amaru/issues/1265)).
- **amaru-stores**: abort on chain-store header and block loads whose content does not hash to the requested key (including the block body hash), including diagnostic scans ([#1261](https://github.com/pragma-org/amaru/issues/1261)).
- **amaru-ledger**: drop the block-body-hash rule; the chain store now enforces it on load ([#1261](https://github.com/pragma-org/amaru/issues/1261)).
- **workflows**: executable permissions are now correctly preserved in the release workflow.
- **amaru-ledger**: correctly calculate an output's minimum lovelace value.
- **amaru-ledger**: do not re-encode locally submitted transactions to obtain their size.
- **amaru-protocols**: preserve bytes of transactions flowing through the mempool.
- **amaru-tui**: tweak block dissemination metrics headers (fetch → select, sync → fetch)
- **amaru-kernel**: decode reward accounts as a network tag plus stake credential, rejecting malformed reward accounts at deserialization.
- **amaru-ledger**: Do not validate disjoint input sets in protocol version 11+. Similarly, do not allow non-disjoint input sets in PV3, regardless of protocol version.
- **amaru-ledger**: do not allow the same script to exist in both the witness set and in a reference input
- **amaru-ledger**: fix a panic when an `is_valid=false` transaction's certificates net to a negative value

## [v10.11.20260820](https://github.com/pragma-org/amaru/releases/tag/v10.11.20260820)

### Added

- **amaru-pure-stage**: simulate how long an `ExternalEffect` occupies time (`DurationDist`: zero, constant, uniform, or until the effect future resolves). Sampled durations are scheduled when the effect is issued; `SimulationBuilder::run` now takes a Tokio `Handle` so a still-pending `run()` can be forced at that deadline. ([#1224](https://github.com/pragma-org/amaru/pull/1224))
- **amaru-consensus**: log the transaction ids evicted from the mempool when a block is adopted, and specify if those transactions were included in a block (#1243).

### Changed

- **amaru-node**: `Telemetry::install` / `install_local` take a `LogFormat` (`Plain`, `Ansi`, or `Json`) instead of a JSON boolean, so embedders can enable ANSI colour on the console sink (JSON remains exclusive with colour).
- **amaru-bootstrap**: speed up node bootstrap by streaming state archives and account imports, decoding large snapshot maps incrementally, and avoiding unnecessary optimistic-transaction conflict tracking when importing fresh database batches.
- **amaru-pure-stage**: `contramap` is now a method on `StageRef`. It no longer allocates a runtime name or adapter entry; the injection runs in the sending stage and traces record the transformed message sent to the original stage. `StageGraph::contramap` and `Effects::contramap` are removed. `Sender::send` now returns `SendError` instead of the original message (the payload cannot be recovered after a contramap injection). ([#762](https://github.com/pragma-org/amaru/issues/762))
- **amaru-ledger**: group phase-one and phase-two traces under a single trace with multiple fields for each of the measurements.

### Fixed

- **amaru-kernel**: decode transaction inputs as a set, rejecting duplicate inputs.
- **amaru**: resolve `snapshot create` and `snapshot publish` default directories relative to the runtime executable instead of the build machine's source directory.
- **amaru-tui**: calculate reported block and transaction throughput using the interval between system-metric samples.
- **amaru-tui**: show the most recent `INFO` log messages.
- **amaru-plutus**: encode `CostModels` as a map from language to cost model (#1219).
- **amaru-ledger**: compute the size of a value using the same encoding as the Haskell node.
- **amaru-ledger**: validate voters in a transaction actually exist in ledger state. ([#1138][], [#923][])
- **amaru-ledger**: reduce churn allocations during stake distribution and rewards calculations.
- **amaru-ledger**: prevent CC action of resigned members.
- **amaru-ledger**: resolve and control CC member cold credentials following ratification or in-flight proposals.
- **amaru-ledger**: disallow voters not relevant to the target proposals.
- **amaru**: use definite decoding for Conway bytes
- **amaru-ledger**: preserve dormant-epoch state during bootstrap and avoid extending the expiry of already-expired DReps.
- **amaru-ledger**: reject votes cast on governance actions that have expired. ([#1143][], [#926][])
- **amaru-stores**: prune obsolete votes when removing expired/ratified/evicted proposals.
- **amaru**: missing epoch stake distribution snapshots for mainnet, and fixed stake distribution management Makefile.
- **amaru-node**: `Telemetry` (used by `run_until`) now uses the product CBOR-aware tracing layers so structured log properties decode to numbers and strings instead of diagnostic byte strings.
- **amaru**: more homogenous traces fields representations across peers, connection id and hashes.
- **amaru**: detect local snapshots for bootstrap when they exists.
- **amaru**: resolution of recently unregistered accounts during bootstrap, later triggering a "rewards discrepancy" invariant.

## v10.11.20260813 _[unreleased]_

### Added

- **amaru-consensus**: track peer-sharing reputation (handshake advertisability, connection failures, sticky adversarial flag, and whether a successful connection was ever established) so peer selection can filter share candidates. ([#1167](https://github.com/pragma-org/amaru/issues/1167))
- **amaru-protocols**: add peer-sharing mini-protocol (client and server) and wire it into the connection manager. ([#1168](https://github.com/pragma-org/amaru/issues/1168))
- **amaru-consensus**: use shared peers to populate the peer candidate pool and serve share requests. ([#1169](https://github.com/pragma-org/amaru/issues/1169))
- **amaru-consensus**: allow configuration of peer mixture from static, shared, snapshot, and ledger peers. ([#1180](https://github.com/pragma-org/amaru/issues/1180))
- **amaru-node / embedding**: first-class embedding surface for running Amaru in-process without the product CLI or TUI (EDR 031). `NodeBuilder` for network-aware setup; `build_and_run_node(config, runtime_handle)` takes an explicit Tokio handle (never ambient context); metrics are optional on the config. Ledger observers for adopted blocks and opt-in stake-summary views (by reference; field-level clone); stop policy remains with the outer app. Examples: `run_until`, `address_watch`.
- **amaru-bootstrap**: new crate owning cold-start snapshot download/import (S3/CDN, archives, chain-store seeding). Product CLI re-exports it for compatibility.
- **amaru-observability**: shared `TelemetryCaptureLayer` / `subscribe_telemetry` for schema-oriented in-process event subscription (used by the TUI and embedders).
- **amaru-ledger**: `LedgerObservers` with `on_block` / `LedgerBlockEvent` (adopt + tip-first undo on successful fork switch) and opt-in `on_ledger_snapshot` (full `StakeSummary` by reference before slim in-memory retention).
- **amaru-consensus**: add more debug events for the txsubmission stage ([#1173](https://github.com/pragma-org/amaru/issues/1173))

### Changed

- **amaru-stores**: bump chain DB schema to version 6. Existing v5 databases can be migrated: best-chain tip, anchor, and per-slot chain index values are rewritten from a header hash to a CBOR `NetworkTip` (`[network_point, block_height]`). The ledger `@tip` remains a `NetworkPoint`.
- **amaru / amaru-tui**: product observability setup no longer types against TUI-specific capture types; the TUI installs the shared observability capture layer.
- **scripts/run-until**: drives the `amaru-node` `run_until` example (observer-based stop). The example installs OTLP via `amaru_node::Telemetry` when `AMARU_WITH_OPEN_TELEMETRY` is set, so e2e metrics still flow to the collector.
- **amaru-node**: `Telemetry::install` embedder helper for fmt / JSON / OTLP (metrics + traces + logs) using the same env knobs as the product binary.
- **amaru-observability**: structured logging for complex values: schema transport preserves JSON primitives and encodes other values as CBOR (`record_bytes`); JSON traces get nested objects/arrays, OTEL logs get nested `AnyValue` maps/lists, OTEL spans upgrade homogeneous CBOR arrays to `Value::Array` (with CBOR diagnostic fallback otherwise), and console logs use CBOR diagnostic notation. ([#1182](https://github.com/pragma-org/amaru/pull/1182))
- **amaru**: stake-distribution conformance tests no longer partition `#[ignore]` vs active cases from `ledger.<network>.db` at build time (watching that live DB rebuilt `amaru` on every node write). Fixture directories are still watched so tests regenerate when snapshots change; each test soft-skips with a warning when the matching local ledger snapshot is missing.
- **amaru-ledger**: validate the governance actions a transaction votes on actually exist, counting proposals submitted earlier in the same block. ([#1139][], [#924][])
- **amaru-ledger**: reject a governance proposal whose policy is not the enacted constitution's guardrails script. ([#931][])

### Fixed

- **amaru-observability**: restore wrapping-span identity on every product tracing stack (console, JSON, OTEL, TUI) and stop double-quoting CBOR string scalars such as header hashes. Each event inlines only its wrapping span's fields; `parents` is a name array; child lines refer to the parent by id. Console uses a Java-style abbreviated path (`e.t:g.r`). Encoding is specified in EDR-033. ([#1208](https://github.com/pragma-org/amaru/issues/1208))
- **amaru-node**: when OTLP is enabled, `Telemetry` starts the same process/build gauges as the product binary (`process_*`, `cardano_node_metrics_cardano_*`) so embedders such as `run_until` satisfy the e2e metrics contract.
- **amaru-consensus**: make `select_chain` handle already-validated tips idempotently so concurrent startup recovery cannot terminate the stage. ([#1124](https://github.com/pragma-org/amaru/pull/1124))
- **amaru**: store nonces with both packaged bootstrap headers so the "nonces present ⇔ header validated" invariant holds after bootstrap. ([#1124](https://github.com/pragma-org/amaru/pull/1124))
- **amaru-ledger**: reject governance proposals whose previous action does not match the enacted root nor an in-flight proposal of the same purpose. ([#1090][], [#932][])
- **amaru-kernel**: fix the decoding of data types that were not conforming to the specification ([#1172](https://github.com/pragma-org/amaru/issues/1172))
- **amaru-ledger**: a transaction marked invalid that carries no Plutus script is no longer accepted. ([#894][])
- **amaru-pure-stage**: avoid constructing short string errors when failing to cast types in pure-stage.
- **amaru**: fix a switch to fork when fork length was than one block. (#1162, #1190).

## [v10.11.20260807](https://github.com/pragma-org/amaru/releases/tag/v10.11.20260807)

### Added

- **amaru**: log precise build identity (package version, full git commit, dirty flag, OS/arch) at INFO after tracing is set up, so operator log files identify the running binary. ([#1161](https://github.com/pragma-org/amaru/issues/1161))
- **amaru**: add `amaru node rollback` to recover after a wrongly invalidated block or to rewind to an epoch start. Supports `--immutable-tip` (chain store only) and `--epoch` (ledger snapshot reset + chain realign). Clears all descendant validation flags, sets the anchor/best tip, and culls the best-chain fragment. ([#1072](https://github.com/pragma-org/amaru/issues/1072))
- **amaru**: add `amaru mithril sync` to download verified Mithril immutable files and replay their blocks directly into the chain and ledger stores.
- **amaru**: add `amaru node rm --wipe-all-dbs` to remove the ledger and chain databases resolved from the selected network.
- **amaru-tui**: `node run` now launches a feature-rich TUI that feeds from the emitted traces and metrics to provide an out-of-the-box dashboard for Amaru. Can be disabled with `--no-tui`.
- **amaru-consensus**: add basic peer performance tracking to select up to three peers whenever fetching blocks. ([#1093](https://github.com/pragma-org/amaru/issues/1093))

### Changed

- **amaru-stores**: bump chain DB schema to version 5. Migration from earlier versions is intentionally refused: opcert sequence numbers must come from a snapshot bootstrap (`amaru node rm --wipe-all-dbs` then `amaru node bootstrap`). Version-mismatch errors on `amaru node run` now suggest `amaru dev chain migrate` / `--migrate-chain-db`. ([#1152](https://github.com/pragma-org/amaru/issues/1152))
- **amaru**: prefer `amaru node rollback --epoch` over `amaru dev ledger reset` / legacy `reset-to-epoch`. The low-level ledger-only reset is hidden; the legacy alias now performs full recovery (ledger + chain realign). ([#1072](https://github.com/pragma-org/amaru/issues/1072))
- **amaru-consensus**: skip the validation of headers whose evolved nonces are already stored, to avoid unnecessary rechecks when getting the same header from different peers. ([#1087][])
- **amaru-ledger**: keep only slim stake summaries in runtime memory, and rebuild the full account-heavy stake distribution from snapshots when computing rewards.
- **amaru-ledger**: compute rewards and stake distributions asynchronously to prevent blocking the main roll forward loop from times to times.
- **amaru**: bootstrap snapshots now are retrieved directly from R2 (no embedded manifests) and compressed with zstandard. ([#1012][])
- **amaru**: metrics are now (also) exported through gRPC on `:4317` by default instead of `:4318` over HTTP.

### Removed

- **amaru**: remove `amaru dev ledger mithril` and `amaru dev ledger sync` in favor of `amaru mithril sync`.
- **amaru-kernel**: dependency on `pallas-*`

### Fixed

- **amaru-node**: invalidate peer snapshot commit metadata cache when switching to older or newer commits. ([#1114](https://github.com/pragma-org/amaru/issues/1114))
- **amaru-kernel**: reduce memory footprint of various types on the critical path.
- **amaru-ledger**: populate `recently_pruned_proposals` when importing a cardano-node snapshot.
- **amaru-ledger**: debit the treasury when enacted withdrawals are paid out at the epoch boundary ([#1118][])
- **amaru-ledger**: preserve the `Ratified` status of proposals pruned during ratification ([#1118][])
- **amaru-ledger**: when a leader changes it reward account, the rewards owed to the previous account must return to the treasury ([#1125](https://github.com/pragma-org/amaru/pull/1125)).
- **amaru-consensus**: fix peer_selection to only schedule a single cool-down timer and thus properly bound priority mailbox usage. ([#1112](https://github.com/pragma-org/amaru/issues/1112))
- **amaru-ledger**: validate provided treasury value matches actual treasury value (ConwayTreasuryValueMismatch) ([#1025][], [#888][])
- **amaru-ledger**: reject governance proposals whose deposit return account is not registered. ([#928][])
- **amaru-uplc**: fix the validation of Plutus scripts containing lists of BLS elements when they are empty, since the Haskell node accepts them ([#1159](https://github.com/pragma-org/amaru/issues/1159))

## [v10.11.20260730](https://github.com/pragma-org/amaru/releases/tag/v10.11.20260730)

### Added

- **amaru-ledger**: reject treasury withdrawal proposals that reference unregistered reward accounts.  ([#1032][], [#929][])
- **amaru-ledger**: introduce `StakePoolCostTooLowPOOL` coverage. ([#1037][], [#909][])
- **amaru-consensus**: add events and metrics to track the performance of headers processing. ([#1005][])
- **amaru-ledger**: benchmarks for key volatile db operations (roll forward, switch to fork and context preparation).
- **amaru-ledger**: add stateful checks on withdrawals (drep delegation requirements + existence of credentials) ([#1011][], [#890][] [#895][])
- **amaru-consensus**: track pool opcert sequence numbers in the chain store and enforce the Praos rule
  that a pool sequence number minus its last known value must be at most 1.
  Sequence numbers are migrated from header already stored in the chain store and otherwise seeded
  from the cardano-node snapshot at bootstrap. ([#1021][])
- **amaru**: automate prometheus metrics comparison with cardano-node. ([#1075](https://github.com/pragma-org/amaru/pull/1075))

### Changed

- **amaru**: use `zst` compression for all individual stake distribution snapshots.
- **amaru**: removed `#[tokio::main]`; each subcommand builds its own Tokio runtime; signals are handled via `signal-hook` on the main thread (EDR 019). Unexpected consensus stage-graph death now exits non-zero. OpenTelemetry teardown is time-bounded.
- **amaru-ledger**: track account unregistrations to avoid O(n) scan on all accounts during epoch transition calculations.
- **amaru-ledger**: add phase-one conformance coverage for `TooManyCollateralInputs`, `ScriptsNotPaidUTxO` and `IncorrectTotalCollateralField`, and move the fixture that was filed under `InsufficientCollateral` while expecting `ValueNotConservedUTxO` to the directory matching its predicate.
- **amaru**: consolidate the monitoring stack.

### Fixed

- **amaru-ledger**: reject pool retirement when the retirement epoch is out of range. ([#1036][])
- **amaru-ledger**: validate stake pool exists when attempting to unregister ([#912][], [#1034][])
- **amaru-consensus**: fix the recheck deferred headers loop ([#1078][], [#1082][])
- **amaru**: process lifecycle no longer depends on the Tokio runtime to observe SIGINT/SIGTERM; first signal requests graceful shutdown (including main-thread stage abort), second signal force-exits (exit 130). Fixes hang during catch-up roll-forward ([#1061](https://github.com/pragma-org/amaru/pull/1061)).
- **amaru-node**: support Cardano ledger peer snapshots via `--peer-snapshot` / `AMARU_PEER_SNAPSHOT` for cold-start big-ledger peers in peer selection (complements `--peer-address`) ([#1047](https://github.com/pragma-org/amaru/pull/1047))
- **amaru-node**: embed best-effort peer snapshots for known networks (for example mainnet, preprod, preview) at build time from cardano-foundation/cardano-configurations; used by default when `--peer-snapshot` is omitted
- **amaru**: fix the start/restart of a node ([#1095][], [#1098][])
- **amaru-node**: fix build script to avoid hitting the github API too frequently ([#1108](https://github.com/pragma-org/amaru/pull/1108))
- **amaru-ledger**: fix the computation of pool updates ([#1109][])
- **amaru-ledger**: fix the handling of leader accounts for unclaimed rewards ([#1101][])

## [v10.11.20260723](https://github.com/pragma-org/amaru/releases/tag/v10.11.20260723)

### Added

- **amaru-ledger**: trace spans for the ledger rules (phase-one and phase-two). ([#1056][])
- **amaru-ledger**: run scripts in parallel within the same transaction. ([#1056][])
- **amaru / amaru-node**: break out the `amaru-node` crate which can then be used as a library to embed Amaru into other applications. ([#1054](https://github.com/pragma-org/amaru/pull/1054))

### Changed

- **amaru**: move the `node reset` command under `dev ledger`, where it belongs. ([#1055][])

### Removed

- **amaru**: no more `--force` flag on `node bootstrap`; if chain or ledger directories already exist, bootstrap aborts and asks the operator to remove them manually. ([#1062](https://github.com/pragma-org/amaru/pull/1062))
- **amaru**: no more separate `amaru-ledger` binary; associated commands have been moved into the main `amaru` binary under `amaru dev ledger`. ([#1064](https://github.com/pragma-org/amaru/pull/1064))

### Fixed

- **amaru-ledger**: use effective collateral when collecting epoch fees for phase-2-invalid transactions. ([#1048][])
- **amaru-consensus**: gracefully handle header validation deferral due to missing stake distribution, clock skew, or exceeding lead over block application; also switch back to block height for the latter. ([#1041][])
- **amaru-consensus / amaru-protocols**: do not log an ERROR when block-fetch is paused because no upstream peers are connected yet; keep ERROR for real fetch timeouts after peers were contacted. ([#1050](https://github.com/pragma-org/amaru/issues/1050))
- **amaru-plutus**: encoding divergence between rational number present in governance actions and those present in protocol parameters. ([#1053][])
- **amaru-ledger**: restore some spans in the ledger at the debug level. ([#1056][])
- **amaru**: make sure that switching to a new fork is atomic and recovers in case a block on the fork fails to validate ([#1009][])
- **amaru**: bootstrap creates the chain DB at the current schema version instead of replaying migrations on an empty store (avoids a spurious migration warning). ([#1060](https://github.com/pragma-org/amaru/pull/1062))
- **amaru-protocols**: delegate connection attempts to connector stage to avoid blocking the manager and allow up to 10 concurrent connections. ([#1058](https://github.com/pragma-org/amaru/pull/1058))
- **amaru-consensus**: fix chainsync mini-protocol lifecycle handling in `track_peers` stage to properly clean up resources when stopping to sync from a peer. ([#1059](https://github.com/pragma-org/amaru/pull/1059))
- **amaru-pure-stage**: simulation runtime now also guarantees delivery of scheduled messages; both runtimes enforce limit on priority messages in flight. ([#1066](https://github.com/pragma-org/amaru/pull/1066))
- **amaru-uplc**: fixed the CBOR encoding of `-2^64`.
- **amaru-ledger**: unbind accounts from deregistered pools. ([#1030][])

## [v10.11.20260716](https://github.com/pragma-org/amaru/releases/tag/v10.11.20260716)

### Added

- **amaru-ledger**: validate the minimum transaction fee during phase-one. ([#820][])
- **amaru-ledger**: enforce the per-transaction and per-block limits on the total size of reference scripts. ([#820][])
- **amaru-ledger**: add more state elements to the validation context, enabling the introduction of ledger predicates that depend on state such as pools, governance, and more. ([#831][], [#896][], [#902][], [#915][], [#975][], [#1017][])
- **amaru-ledger**: validate value preservation across (valid and invalid) transactions. ([#892][], [#831][])

### Removed

- **amaru**: no more `--force` flag on `snapshot create`. ([#1039][])

### Fixed

- **amaru-consensus**: use slot height instead of block height for block forecast, to allow coping better with low density chains (fixes the regression in syncing time on Preview/PreProd). ([#1027][])
- **amaru-ledger**: reduce rationale number before serializing them to JSON in epoch summary. ([#1024][])
- **amaru-ledger**: store the stake pool deposit for refunds instead of defaulting protocol parameters. ([#1031][])
- **amaru-ledger**: do not overwrite already counted pool deposit refunds with newer refund from same credential. ([#1026][])
- **amaru-ledger**: do not enforce max protocol version in block header; fix node stalling after hard fork on Preview. ([#1043][])
- **amaru**: normalize snapshot metadata (all having a parent point now) and ensure better discoverability of local snapshots. ([#1039][])

## [v10.10.20260709](https://github.com/pragma-org/amaru/releases/tag/v10.10.20260709)

### Added

- **amaru-ledger**: keep treasury donations as first-class ledger state, so protocol pots and derived summaries retain the corresponding accounting information. ([#1010][])

### Changed

- **amaru**: make sure bootstrap can't be done with unsupported snapshots; similarly prevent startup if state becomes unsupported. ([#1000][])
- **amaru**: more robust procedure and tooling to produce stake-distribution epoch snapshots for conformance testing and comparison with the haskell node. ([#985][])
- **amaru**: fix snapshot import of pools with no metadata. ([#1013][])
- **amaru**: stake-distribution conformance tests now auto-detect which local epochs are available in `ledger.<network>.db` and run those by default, while leaving uncovered fixtures visible as ignored tests. ([#1010][])
- **amaru-ledger**: load the initial in-memory stake distributions in parallel at startup, to reduce restore time when opening the node from existing snapshots. ([#1010][])

### Fixed

- **amaru**: align the cardano-node reference snapshots in the haskell-node-extractor with the post-rewards epoch state, so treasury, reserves, accounts, and voting stake match what Amaru snapshots at epoch end. ([#1010][])
- **amaru-consensus**: be more conservative when fetching ahead from peers during long low-density periods, to avoid requesting headers whose stake distribution is not ready yet. ([#1010][])
- **amaru-ledger**: make epoch transitions and rewards calculations more resilient around restarts, interrupted transitions, and weak chain-growth periods near epoch boundaries. ([#1010][])
- **amaru-ledger**: preserve delegators across DRep re-registration, while still ignoring stale DRep delegations that pre-date the current registration. ([#1010][])
- **amaru-ledger**: fix epoch-boundary stake-distribution accounting by remembering recently pruned proposals and counting just-ratified treasury withdrawals in DRep voting stake. ([#1010][])
- **amaru-ledger**: stop treating governance proposals as expired one epoch too early when rebuilding the proposal forest for ratification. ([#1010][])
- **amaru-ledger**: fix pool registration shadowing retirements when done in the last k blocks of an epoch. ([#1010][])

## [v10.10.20260702](https://github.com/pragma-org/amaru/releases/tag/v10.10.20260702)

### Added

- **workflows**: dedicated workflow to create and publish bootstrapping snapshots for all networks. ([#951][])

### Changed

- **amaru-ledger**: redesigned the `VolatileDB`, providing faster lookups and a design that is easier to reason about. ([#963][], [#983][])

- **amaru**: restructure the CLI into noun-based command groups, following the guidelines in [EDR-019](https://github.com/pragma-org/amaru/blob/main/engineering-decision-records/019-guidelines-for-writing-cli.md): `node` (`run`, `bootstrap`, `reset`), `snapshot` (`create`), and a hidden `dev` group for debugging tools (`chain`, `ledger`, `traces`). The previous top-level commands (`run`, `daemon`, `bootstrap`, `reset-to-epoch`, `create-snapshots`, `dump-chain-db`, `remove-validation-status`, `fetch-chain-headers`, `migrate-chain-db`, `remove-chain`, `dump-traces-schema`) remain as hidden, backward-compatible aliases. ([#973][])
- **amaru-kernel**: allow null-length era params, so custom testnets can skip leading eras (encoded as empty eras with identical start/end bounds and a zero epoch size). ([#959][])

### Fixed

- **amaru-uplc**: make cost models semantics-aware and cleanup various parts and exposed API for in the UPLC crate ([#988][])
- **amaru**: remove the `--quiet` flag occurences in CI & scripts; silence can be obtained by setting `AMARU_LOG=off` already ([#981][]).

## [v10.10.20260625](https://github.com/pragma-org/amaru/releases/tag/v10.10.20260625)

### Fixed

- **amaru-ledger**: report ledger RocksDB lock contention with dedicated startup guidance. ([#769][])

## [v10.10.20260618](https://github.com/pragma-org/amaru/releases/tag/v10.10.20260618)

### Added

- **amaru**: allow individual global parameters override in `run` and `bootstrap` commands, to facilitate custom testnets; see `--help-global-parameters` ([#886][])
- **amaru**: `create-snapshots` can be fully local, using a cardano-node's db at a specific location and using local `--snapshot` points instead of resolving them through Koios. ([#886][])

### Changed

- **amaru-kernel**: `ConsensusParameters` and `GlobalParameters` now live in their own modules instead of being paired with `ProtocolParameters`. Still exported at the top-level. ([#886][])
- **amaru-kernel**: remove `From` instances between `NetworkName` and `GlobalParameters`, `ProtocolParameters` and `EraHistory` in favor of faillible `as_*`.
- **pure-stage**: rename to `amaru-pure-stage` ([#954][])

### Removed

- **amaru-protocols**: remove the interim batch block-fetch API and keep the streaming `FetchBlocks` API ([#778][], [#942][])
- **amaru-kernel**: `TESTNET_GLOBAL_PARAMETERS` is gone; must now be provided manually. The `TESTNET_ERA_HISTORY` is also gone, in favor of `EraHistory::default()` ([#886][])

### Fixed

- **amaru**: fix `--help` being displayed as a debug Rust value instead of properly formatted. ([#953][])
- **amaru**: resolve era history from snapshots instead of inferring them from network (required for custom testnets). ([#886][])
- **amaru-ouroboros**: default to `0` as leader relative stake when the leader has no stake (instad of crashing due to a division by zero) ([#886][])
- **amaru-ouroboros**: skip leader-schedule check if active_slot_coeff is greater than or equal to 1 (degenerate case) ([#886][])
- **amaru-ledger**: allow restoring with less than 3 stake distributions, but raise a warning. ([#886][])

## [v10.10.20260611](https://github.com/pragma-org/amaru/releases/tag/v10.10.20260611)

[#769]: https://github.com/pragma-org/amaru/issues/769
[#778]: https://github.com/pragma-org/amaru/issues/778
[#820]: https://github.com/pragma-org/amaru/pull/820
[#831]: https://github.com/pragma-org/amaru/pull/831
[#886]: https://github.com/pragma-org/amaru/pull/886
[#888]: https://github.com/pragma-org/amaru/issues/888
[#890]: https://github.com/pragma-org/amaru/issues/890
[#892]: https://github.com/pragma-org/amaru/issues/892
[#894]: https://github.com/pragma-org/amaru/issues/894
[#895]: https://github.com/pragma-org/amaru/issues/895
[#896]: https://github.com/pragma-org/amaru/issues/896
[#899]: https://github.com/pragma-org/amaru/issues/899
[#902]: https://github.com/pragma-org/amaru/issues/902
[#909]: https://github.com/pragma-org/amaru/issues/909
[#912]: https://github.com/pragma-org/amaru/issues/912
[#915]: https://github.com/pragma-org/amaru/issues/915
[#923]: https://github.com/pragma-org/amaru/issues/923
[#924]: https://github.com/pragma-org/amaru/issues/924
[#926]: https://github.com/pragma-org/amaru/issues/926
[#928]: https://github.com/pragma-org/amaru/issues/928
[#929]: https://github.com/pragma-org/amaru/issues/929
[#931]: https://github.com/pragma-org/amaru/issues/931
[#932]: https://github.com/pragma-org/amaru/issues/932
[#942]: https://github.com/pragma-org/amaru/pull/942
[#951]: https://github.com/pragma-org/amaru/pull/951
[#953]: https://github.com/pragma-org/amaru/pull/953
[#954]: https://github.com/pragma-org/amaru/pull/954
[#959]: https://github.com/pragma-org/amaru/pull/959
[#963]: https://github.com/pragma-org/amaru/pull/963
[#973]: https://github.com/pragma-org/amaru/pull/973
[#975]: https://github.com/pragma-org/amaru/pull/975
[#981]: https://github.com/pragma-org/amaru/pull/981
[#983]: https://github.com/pragma-org/amaru/pull/983
[#985]: https://github.com/pragma-org/amaru/pull/985
[#988]: https://github.com/pragma-org/amaru/pull/988
[#996]: https://github.com/pragma-org/amaru/pull/996
[#1000]: https://github.com/pragma-org/amaru/pull/1000
[#1004]: https://github.com/pragma-org/amaru/issues/1004
[#1005]: https://github.com/pragma-org/amaru/pull/1005
[#1009]: https://github.com/pragma-org/amaru/pull/1009
[#1010]: https://github.com/pragma-org/amaru/pull/1010
[#1011]: https://github.com/pragma-org/amaru/pull/1011
[#1012]: https://github.com/pragma-org/amaru/pull/1012
[#1013]: https://github.com/pragma-org/amaru/pull/1013
[#1017]: https://github.com/pragma-org/amaru/pull/1017
[#1021]: https://github.com/pragma-org/amaru/pull/1021
[#1024]: https://github.com/pragma-org/amaru/pull/1024
[#1025]: https://github.com/pragma-org/amaru/pull/1025
[#1026]: https://github.com/pragma-org/amaru/pull/1026
[#1027]: https://github.com/pragma-org/amaru/pull/1027
[#1029]: https://github.com/pragma-org/amaru/pull/1029
[#1030]: https://github.com/pragma-org/amaru/pull/1030
[#1031]: https://github.com/pragma-org/amaru/pull/1031
[#1032]: https://github.com/pragma-org/amaru/pull/1032
[#1033]: https://github.com/pragma-org/amaru/pull/1033
[#1034]: https://github.com/pragma-org/amaru/pull/1034
[#1036]: https://github.com/pragma-org/amaru/pull/1036
[#1037]: https://github.com/pragma-org/amaru/pull/1037
[#1039]: https://github.com/pragma-org/amaru/pull/1039
[#1041]: https://github.com/pragma-org/amaru/pull/1041
[#1043]: https://github.com/pragma-org/amaru/pull/1043
[#1048]: https://github.com/pragma-org/amaru/pull/1048
[#1053]: https://github.com/pragma-org/amaru/pull/1053
[#1055]: https://github.com/pragma-org/amaru/pull/1055
[#1056]: https://github.com/pragma-org/amaru/pull/1056
[#1060]: https://github.com/pragma-org/amaru/issues/1060
[#1078]: https://github.com/pragma-org/amaru/issues/1078
[#1082]: https://github.com/pragma-org/amaru/pull/1082
[#1087]: https://github.com/pragma-org/amaru/pull/1087
[#1090]: https://github.com/pragma-org/amaru/pull/1090
[#1094]: https://github.com/pragma-org/amaru/issues/1094
[#1095]: https://github.com/pragma-org/amaru/issues/1095
[#1098]: https://github.com/pragma-org/amaru/pull/1098
[#1101]: https://github.com/pragma-org/amaru/pull/1101
[#1109]: https://github.com/pragma-org/amaru/pull/1109
[#1118]: https://github.com/pragma-org/amaru/pull/1118
[#1138]: https://github.com/pragma-org/amaru/pull/1138
[#1139]: https://github.com/pragma-org/amaru/pull/1139
[#1143]: https://github.com/pragma-org/amaru/pull/1143
[#1360]: https://github.com/pragma-org/amaru/issues/1360
[#1453]: https://github.com/pragma-org/amaru/issues/1453
