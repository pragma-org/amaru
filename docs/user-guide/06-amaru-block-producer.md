---
id: amaru-block-producer
title: "Running an Amaru Node as a Block Producer"
sidebar_label: "Block Producer"
description: Forging blocks with Amaru for a registered stake pool, from moving its keys to KES rotation and monitoring.
---

This page turns an Amaru node into the block producer of a stake pool. It assumes Amaru is installed as a systemd service and synced, see [Advanced Installation](05-amaru-advanced-installation.md) first if you haven't done that yet.

:::note Scope
`amaru node run` forges blocks on every network, mainnet included. Stake pool registration still goes through cardano-cli.
:::

## 1. Before you start

A block producer needs:

| File | Flag | Environment variable | Accepted formats |
|------|------|----------------------|------------------|
| KES signing key | `--operator-kes` | `AMARU_OPERATOR_KES` | raw bytes (`amaru pool kes create`) or a cardano-cli `kes.skey` text envelope |
| VRF signing key | `--operator-vrf` | `AMARU_OPERATOR_VRF` | raw 32-byte seed (`amaru pool vrf create`) or an unencrypted cardano-cli `vrf.skey` text envelope |
| Operational certificate | `--operator-cert` | `AMARU_OPERATOR_CERT` | binary CBOR (`amaru pool cert create`) or a cardano-cli `node.cert` text envelope |

The node forges when all three are given, and stays a relay when none are. Giving only one or two is an error.

:::note Peers
By default, a block producer tries to gather peers by itself, like any other Amaru node. To hide it from the internet, so that it only talks to your own relays, see [Block producer behind relays](#5-optional-block-producer-behind-relays).
:::

## 2. Moving an existing pool's keys to Amaru

:::warning One block producer per pool
Never run two block producers with the same keys: both would forge in the pool's slots, and the network would see two different blocks from the same pool. Stop the current block producer before starting Amaru with the keys, and keep it stopped.
:::

1. Copy the needed keys and cert (`kes.skey`, `vrf.skey`, `node.cert`) to the server, readable by the `amaru` user only:

    ```bash
    sudo install -d -o amaru -g amaru -m 700 /var/lib/amaru/secret
    sudo install -o amaru -g amaru -m 600 kes.skey vrf.skey node.cert /var/lib/amaru/secret/
    ```

2. Update the Amaru configuration file:

    ```bash title="/etc/default/amaru"
    [...]
    # <FILEPATH> Operational certificate, as binary CBOR or a legacy cardano-cli `node.cert` text envelope.
    AMARU_OPERATOR_CERT="/var/lib/amaru/secret/node.cert"

    # <FILEPATH> KES signing key, as raw bytes (legacy cardano-cli `kes.skey` text envelopes are also accepted).
    AMARU_OPERATOR_KES="/var/lib/amaru/secret/kes.skey"

    # <FILEPATH> VRF signing key, as a raw 32-byte seed or an unencrypted cardano-cli `vrf.skey` text envelope.
    AMARU_OPERATOR_VRF="/var/lib/amaru/secret/vrf.skey"
    ```

3. Stop the old block producer, then restart Amaru:

    ```bash
    sudo systemctl restart amaru
    journalctl -fu amaru
    ```

If the KES key and the certificate don't match, or the certificate is not valid for the pool, Amaru logs the error and stops.

The VRF key is not checked at startup. To check it, run the [leader schedule](#4-leader-schedule) command: it must print your `pool_id`, and fails if no pool is registered with that key.

## 3. Checking that the node forges

### Logs

At restart, check that Amaru loaded the keys:

```
INFO amaru::node: build.forging pool_id="…" sequence=0 kes_period="1561"
```

`sequence` and `kes_period` are the certificate's number and the KES period it starts at.

`forge.schedule` follows once the leader schedule is computed:

```
INFO amaru::consensus: forge.schedule slots="{670: 3}" next_slot="2026-11-29T08:42:17Z" freeze_depth=0 settled=false
```

Here, the pool has 3 upcoming leader slots in epoch 670. If your pool has no upcoming slot, the count is 0.

`forge.forged` is logged each time the node forges a block:

```
INFO amaru::consensus: forge.forged slot=204375446 header_hash="…" parent="…"
```

For the other forging events, see `amaru::consensus::forge` in the [list of traces](https://amaru.global/traces/?amaru::consensus::forge).

When a slot is not forged, Amaru logs [`forge.missed_slot`](https://amaru.global/traces/?amaru::consensus::forge::missed_slot) with the reason.

<details>
<summary><strong>Missed slot reasons</strong></summary>

The `reason` of `forge.missed_slot` is one of:

| Reason | Meaning |
|:-------|:--------|
| `ocert_not_yet_valid` | The operational certificate starts in a later KES period than the current one |
| `ocert_expired` | The operational certificate has expired: [rotate the KES key](#6-rotating-the-kes-key) |
| `tip_ahead` | The chain was already ahead of the slot to forge |
| `woke_late` | The node woke up too late in the slot, or after it |
| `parent_not_stored` | The parent block for a same-slot lead was not in the chain store |
| `ledger_tip_changed` | The ledger tip changed while the block was being prepared |
| `not_led` | The node woke up for a slot the current schedule does not lead |

</details>

### Metrics

With forging credentials, Amaru exports the same KES metrics as cardano-node. See them in the [list of metrics](https://amaru.global/metrics/?KESPeriod), and [Logs, Metrics and Monitoring](05-amaru-advanced-installation.md#5-logs-metrics-and-monitoring) to collect them.

A Prometheus alert on `cardano_node_metrics_remainingKESPeriods_int < 5` gives about a week's notice on mainnet (a KES period lasts 36 hours).

## 4. Leader schedule

`amaru pool schedule inspect` prints the slots your pool leads in an epoch, computed from the node's chain and ledger databases:

```bash
sudo -u amaru amaru pool schedule inspect --network mainnet \
  --db-chain /var/lib/amaru/chain.mainnet.db \
  --db-ledger /var/lib/amaru/ledger.mainnet.db \
  --operator-vrf /var/lib/amaru/secret/vrf.skey
```

| Flag | Description |
|------|-------------|
| `--epoch` | Epoch to export (defaults to the current epoch) |
| `--time-utc` | Print times in UTC instead of the local timezone |
| `--db-chain` / `--db-ledger` | Databases to read, if not in the current directory |

<details>
<summary><strong>Example output</strong></summary>

```json
{
  "epoch": 650,
  "pool_id": "pool1...",
  "nonce": "...",
  "active_stake": 21000000000000000,
  "pool_stake": 10000000000000,
  "share": "...",
  "schedule": [
    { "slot": 170000000, "relative_slot": 12345, "time": "..." }
  ]
}
```

</details>

:::info
Past epochs are only available as long as their ledger snapshot is kept: raise `AMARU_DB_LEDGER_MAX_EXTRA_SNAPSHOTS` to keep more.  
Asking for the next epoch before its nonce is on chain logs a `speculative_nonce` warning: the schedule may still change.
:::

:::warning
Keep your schedule private: it tells an attacker when your block producer must be reachable.
:::

## 5. Optional: block producer behind relays

:::info version reference
`AMARU_PEERS_SHARING_OFF` exists only from release `v10.11.20261204`. Earlier releases ignore the variable, and reject the `--peers-sharing-off` flag.
:::

:::warning Releases through v10.11.20261204
An Amaru relay that has reached `AMARU_PEERS_MAX_DOWNSTREAM` refuses new connections, including those from your own block producer. After a restart, a hidden block producer can then lose its relays, and its blocks do not reach the network.

On those releases, keep at least one cardano-node relay, and check after every restart that each Amaru relay follows the block producer. If the check below is missing or older than the restart, restart the relay.
:::

A relay keeps an inbound connection whose source socket is exactly a `--peer` address, port included, even when `--peers-max-downstream` is full. That connection can negotiate full duplex. A block producer that connects from an ephemeral source port does not match, and that inbound is closed after one second once the soft limit is full. The relay still dials the configured socket. Connections past the hard limit (30% above the downstream limit, and at least one extra) are still refused, including a configured peer. Check after a restart that each Amaru relay follows the block producer. On the relay, the last line must be newer than the restart and show `diffusion`:

```bash
$ journalctl -u amaru -o cat | grep local_use_applied | grep <block producer IP> | tail -1
2026-12-02T16:06:55.631231Z  INFO amaru::protocols: manager.peer.local_use_applied peer="203.0.113.10:3001" conn_id=32 local_use="diffusion"
```

If that line is missing, older than the restart, or does not say `diffusion`, restart the relay.

By default, the block producer gathers peers by itself and connects to them directly. As with cardano-node, you can hide it from the internet: it then only talks to your own relays, which talk to the rest of the network. The relays can be cardano-node or Amaru.

```mermaid
flowchart LR
    N["Cardano network"] <--> R1["Relay 1"]
    N <--> R2["Relay 2"]
    R1 <--> BP["Amaru block producer"]
    R2 <--> BP
```

On the block producer, list the relays as upstream peers, keep only them, and turn peer sharing off:

```bash title="/etc/default/amaru"
[...]
AMARU_PEER=relay1.example.com:3001,relay2.example.com:3001
# Only the --peer list: no shared, snapshot, ledger or inbound peers
AMARU_PEERS_MIX="static~1"
AMARU_PEERS_MAX_UPSTREAM=2
# Do not share peer addresses with peers, nor ask them for theirs
AMARU_PEERS_SHARING_OFF=true
```

`static~1` selects no dynamic peers, so the node stays on its `--peer` list. Those addresses are always connected and are not counted toward `AMARU_PEERS_MAX_UPSTREAM`. `static!n` keeps only the first `n` addresses.

Then allow the Amaru port only from the relays' IP addresses (see the [nftables example](04-amaru-advanced-hardening.md#firewall--nftables)):

```bash title="/etc/nftables.conf"
        # Amaru block producer: relays only
        ip saddr { X.X.X.X, Y.Y.Y.Y } tcp dport 3001 accept
```

On each relay, add the block producer to its upstream peers (`AMARU_PEER` on an Amaru relay, a local root in `topology.json` on a cardano-node relay) so that it fetches the blocks the producer forges.

Restart the block producer to apply the new settings: `sudo systemctl restart amaru`.

## 6. Rotating the KES key

The operational certificate is valid for 62 KES periods of 129,600 slots, about 93 days on mainnet. Check how many periods are left with the metrics above, or on the block producer:

```bash
# Current mainnet slot (preprod: 1655683200, preview: 1666656000)
SLOT=$(( $(date +%s) - 1591566291 ))
sudo -u amaru amaru pool kes period --cert /var/lib/amaru/secret/node.cert --slot $SLOT
```

```json
{
  "kes_period_current": 1579,
  "kes_period_cert": 1561,
  "periods_used": 18,
  "periods_remaining": 44
}
```

A rotation creates a new KES key on the block producer, and a new operational certificate on the offline machine.

1. **On the block producer**, create a new KES key pair:

    ```bash
    sudo -u amaru amaru pool kes create \
      --signing-key /var/lib/amaru/secret/kes-new.skey \
      --verification-key /var/lib/amaru/secret/kes-new.vkey
    ```

    Copy only `kes-new.vkey` to the offline machine, and note `kes_period_current` from the command above.

2. **On the offline machine**, issue the certificate with the cold key and its counter:

    ```bash
    amaru pool cert create \
      --cold-signing-key cold.skey \
      --counter cold.counter \
      --kes-verification-key kes-new.vkey \
      --kes-period <current KES period> \
      --cert node-new.cert
    ```

    `--kes-period` is the period the certificate starts at: use the `kes_period_current` noted in step 1. The counter is advanced before the certificate is written, so an interrupted run never reuses a number. Don't remove the `cold.counter.lock` file next to the counter, and don't issue with another tool at the same time. If a `cold.counter.cert-recovery` file remains after an interruption, recover the certificate from it and check the counter before issuing again.

3. Copy `node-new.cert` to the block producer. There, replace the KES key and the certificate, and keep the old ones:

    ```bash
    sudo install -o amaru -g amaru -m 600 node-new.cert /var/lib/amaru/secret/
    sudo mv /var/lib/amaru/secret/kes.skey /var/lib/amaru/secret/kes-old.skey
    sudo mv /var/lib/amaru/secret/node.cert /var/lib/amaru/secret/node-old.cert
    sudo mv /var/lib/amaru/secret/kes-new.skey /var/lib/amaru/secret/kes.skey
    sudo mv /var/lib/amaru/secret/node-new.cert /var/lib/amaru/secret/node.cert
    ```

4. Restart the node when no leader slot is near (see `next_slot` in the `forge.schedule` log line). After a restart, it can't forge until the leader schedule is computed again, which takes a few minutes on mainnet:

    ```bash
    sudo systemctl restart amaru
    ```

5. Check that the `build.forging` log line shows the new `sequence` and `kes_period`. Once a block forged with the new certificate is on chain, delete `kes-old.skey`, `node-old.cert` and `kes-new.vkey` from `/var/lib/amaru/secret`. Amaru never overwrites existing files, so `kes-new.vkey` would block the next rotation.

To roll back, put the old KES key and certificate back and restart the node. This only works until a block forged with the new certificate is on chain: after that, Amaru refuses the old one.

:::warning cardano-cli can't read the counter afterwards
`amaru pool cert create` reads a cardano-cli counter, but writes it back in binary. From then on, `cardano-cli conway node issue-op-cert` can't use it. To go back to cardano-cli, create a new counter file with `cardano-cli conway node new-counter`.
:::

:::note
- Amaru evolves the KES key in memory and never rewrites the key file, so a restart within the certificate's validity is safe.
- Don't skip a certificate. Each one has a number, one higher than the previous, and Amaru only accepts the last number used on chain by your pool or the next one. A number counts as used once a block forged with that certificate is adopted: if you issue another certificate before that, Amaru refuses it.
:::

<details>
<summary><strong>With cardano-cli</strong> — keeping your existing cold tooling</summary>

Amaru reads cardano-cli text envelopes, so the usual commands still work:

```bash
# block producer
cardano-cli conway node key-gen-KES \
  --verification-key-file kes-new.vkey \
  --signing-key-file kes-new.skey

# offline machine
cardano-cli conway node issue-op-cert \
  --kes-verification-key-file kes-new.vkey \
  --cold-signing-key-file cold.skey \
  --operational-certificate-issue-counter-file cold.counter \
  --kes-period <current KES period> \
  --out-file node-new.cert
```

</details>

## 7. Block producer identification (CIP-0203)

Blocks forged by Amaru carry its producer ID and release day in the header's protocol version, following [CIP-0203](https://github.com/pragma-org/amaru/blob/main/engineering-decision-records/040-cip-0203-block-producer-identifer.md). To see the tag this binary writes:

```bash
amaru dev software-tag current
```

To not share this information, set `AMARU_SOFTWARE_TAG_OFF=true` (or pass `--software-tag-off`). Your blocks then only say that the operator opted out, without naming Amaru or its release.
