# SPO Pioneer Incentive: public record

[`spo-pioneer-rewards.json`](spo-pioneer-rewards.json) lists the stake pools that joined the **Amaru
SPO Pioneer Incentive** on Cardano mainnet, and every reward they were paid. It is the "public pool-level record" and the
per-epoch reconciliation promised by the programme's Terms and Conditions
(§4, §7).

## What's in it

| Field | Written by | Meaning |
| --- | --- | --- |
| `program` | script | Metadata label (`6565`), first epoch (`672`), block window (epochs 654–671), accepted T&C versions (IPFS CIDs) |
| `budget` | script | ADA in each bucket: **A** = Actions 1 and 2, **B** = Actions 3 and 4 |
| `pools[]` | script | One entry per eligible pool, in order of registration (see below) |
| `pools[].actions[]` | script | The rewards the pool was **paid** (below) |

Only **eligible** pools are listed: a valid registration, still registered,
and at least one block in epochs 654–671.  
A pool that retires after being paid keeps its rewards (T&C §2), so it stays listed, with its `poolStatus`.

Pool fields written by the script, from public chain data only:

- `pool`, `ticker`
- `registration`: the registration transaction used (`tx`), its `epoch`, and
  the key that signed it (`vrf` or `calidus`)
- `lastBlockEpoch`: the pool's last block up to epoch 671 (`null` if none)
- `poolStatus`: `registered`, `retiring` or `retired`
- `rewardRequested`: whether a reward payment address was sealed in the
  registration (the address itself is never published here)

### Actions

```json
{ "action": 2, "epoch": 674, "amount": 125, "paid": 675 }
```

| Field | Meaning |
| --- | --- |
| `action` | `1` registered and running Amaru, `2` obpf telemetry for one epoch, `3` feature/issue, `4` vulnerability |
| `epoch` | Action 2 only: the epoch of obpf telemetry rewards |
| `amount` | ADA paid, at most the base award: 100 / 125 / 1,000 / 5,000 |
| `paid` | the epoch of the payment |

Every action is a **payment** already on-chain: one entry per payment to a
pool.

Actions 3 and 4 are **redacted**: only the amount is shown,
never the issue, pull request or advisory, so that no GitHub account is tied to
a pool here.

## Payments

Every reward is paid from its bucket's wallet (a team multisig), with a wallet
message (CIP-20) naming the action, e.g. `SPO Pioneer Amaru - Reward Action 1 -
Registration`, or `SPO Pioneer Amaru - Reward Action 2 - OBPF Telemetry epoch
674` for telemetry.


