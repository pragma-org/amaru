---
type: architecture
status: proposed
---

# Chain growth and empty epochs

## Context

Amaru advances the ledger one block at a time. During epoch `E`, we need to
snapshot the end of `E-1` to compute the stake distribution used to validate
headers in `E+1` and the rewards paid at that boundary (see [EDR 029](./029-runtime-stake-summaries-and-on-demand-rewards-distributions.md)).
Normally, the last block of `E-1` leaves the volatile store after `k` more
blocks. But what if we see fewer than `k` blocks before we need the snapshot?
What if we see no block at all after the stability window?

These are different problems. The first is about how far (in time) we can roll
back, even though the maximum rollback length is fixed in blocks. The second is
about whether the ledger will ever get a chance to start the computation of new
stake distributions before consensus needs its result.

## Decision

For normal operation on Cardano's Praos networks, let `k` be the security
parameter, `f` the active slot coefficient and `W = 3k/f` the stability window
in slots. We make the following assumptions about the chain we follow:

| Assumption                                                                     | Can Amaru rely on it for rollbacks?   |
| ---                                                                            | ---                                   |
| 1. Every `W` consecutive slots contain _most of the time_ at least `k` blocks. | **No.** We must handle sparse chains. |
| 2. Every `W` consecutive slots contain **at least one** block.                 | **Yes**, for normal operation.        |

From (2), we derive three corollaries:

- Every completed epoch contains a block after its initial stability window.
- Every completed epoch contains at least one block.
- There's no two consecutive epoch transitions with no intermediate block
  applications.

Note that these are **operating assumptions, not additional block validity
rules**. They concern slots on one chain, not the time between messages from a
peer. A node that has been offline for a week may simply need to download a
week's worth of blocks.

With the [current network
parameters](../crates/amaru-kernel/src/cardano/global_parameters.rs), an epoch
lasts `10k/f` slots. After the first `3k/f` slots, there are still `7k/f`
slots, enough for two disjoint windows of length `W`. So we actually expect
**at least two blocks** after the initial window. We need only one to trigger
the computation. We cannot assume it will finish before the next header
arrives, particularly during replay.

Beside, these assumptions do match the Haskell's node, in that the Haskell node will
halt block forging entirely if no blocks are observed for an entire window `W`
(_forecasting_ becomes impossible). See details below.


## Consequences

### For Amaru

- The ledger can process adjacent epochs and schedule work on block application,
  including during replay. It need not manufacture intermediate states for
  epochs with no blocks.

- Elapsed slots do not establish rollback depth. If fewer than `k` blocks have
  arrived, [flushing the previous epoch's remaining
  blocks](../crates/amaru-ledger/src/state.rs) to obtain a snapshot can
  (currently) shorten the available rollback history. This is a trade-off of
  our storage design, not proof that those blocks became immutable. We will
  address it separately: our current plan is to allow rolling back entire
  immutable snapshots, at the cost of doing multiple epoch transitions in a
  single chain switch during these extreme scenarios.

- When two consecutive headers on a chain are more than `W` slots apart, we
  are outside the conditions for which we promise progress. If we cannot
  advance safely, report the gap and stop advancing that chain rather than
  silently skipping transitions or waiting forever for an unavailable snapshot.
  A gap on a peer's fork says nothing about the health of our selected chain.

### For Ouroboros Praos

[Chain Growth and Existential Chain Quality](https://eprint.iacr.org/2017/573.pdf#page=6)
are probabilistic properties under assumptions about honest stake and message
delivery. [Cardano's parameterisation](https://ouroboros-consensus.cardano.intersectmbo.org/docs/references/miscellaneous/cardano_praos_basics/#the-main-theorem)
targets at least `k` blocks in `W` slots and at least one **honest** block in
`k/f` slots. A window of length `W` with just one block already misses the
growth target. With zero blocks, the chain cannot settle any new transactions
and necessarily misses both targets. Neither observation alone demonstrates
a violation of Common Prefix (conflicting settled histories) or makes the next
block invalid.

The timing matters for the [randomness used to elect leaders](https://ouroboros-consensus.cardano.intersectmbo.org/docs/references/glossary/#epoch-structure).
In Conway, the candidate nonce for the next epoch freezes `4k/f` slots before
the boundary:

```text
0                  3k/f               6k/f                  10k/f
|-------------------|------------------|----------------------|
Stake snapshot      Honest randomness  Candidate nonce        Next epoch
taken               needed here        frozen
```

The interval between the expected settlement of stake and the freeze is
itself `W` slots long. This is why we care about a *sliding* window rather
than merely counting blocks per epoch. Even a busy epoch could have no
blocks in this interval. Without an honest contribution here we lose the
assurance that the randomness was unpredictable when stake was committed.
A block after the freeze cannot supply that contribution.
An empty epoch supplies no fresh VRF output at all. This does **not** imply
that two active nonces must be identical: their derivation also uses a block
hash. Nor can we establish honesty by counting headers.

### For the Haskell node

The current implementation has additional constraints. They explain today's
interoperability risks, not what every implementation of Praos must do.

- **Forging and synchronisation.** The [forecast](https://github.com/IntersectMBO/ouroboros-consensus/blob/main/ouroboros-consensus-cardano/src/shelley/Ouroboros/Consensus/Shelley/Ledger/SupportsProtocol.hs#L104-L129)
  stops `W` slots after the ledger tip, even when the stake distribution is
  known further ahead. [Forging](https://github.com/IntersectMBO/ouroboros-consensus/blob/main/ouroboros-consensus-diffusion/src/ouroboros-consensus-diffusion/Ouroboros/Consensus/NodeKernel/Forge.hs#L404-L434)
  exits without a ledger view and [ChainSync](https://ouroboros-consensus.cardano.intersectmbo.org/haddocks/ouroboros-consensus/src/Ouroboros.Consensus.MiniProtocol.ChainSync.Client.html)
  cannot normally bridge such a gap. If all producers use this policy,
  bringing them back online after a gap longer than `W` cannot by itself
  restart the chain. Other implementations might keep producing blocks
  while these nodes remain stuck on the earlier tip.
- **Skipped epochs.** [TICK](https://github.com/IntersectMBO/cardano-ledger/blob/master/eras/shelley/impl/src/Cardano/Ledger/Shelley/Rules/Tick.hs#L168-L171)
  calls [NEWEPOCH](https://github.com/IntersectMBO/cardano-ledger/blob/master/eras/conway/impl/src/Cardano/Ledger/Conway/Rules/NewEpoch.hs#L146-L168)
  with the target epoch. The transition runs only for the immediate successor.
  Likewise, [nonce evolution](https://github.com/IntersectMBO/ouroboros-consensus/blob/main/ouroboros-consensus-protocol/src/ouroboros-consensus-protocol/Ouroboros/Consensus/Protocol/PolyPraos.hs#L569-L587)
  tests a single epoch change, not how many boundaries were crossed.
- **Rewards.** [RUPD](https://github.com/IntersectMBO/cardano-ledger/blob/master/eras/shelley/impl/src/Cardano/Ledger/Shelley/Rules/Rupd.hs#L96-L146)
  starts only after the [randomness stabilisation window](https://cardano-ledger.cardano.intersectmbo.org/cardano-ledger-shelley/Cardano-Ledger-Shelley-StabilityWindow.html)
  from the start of the epoch (`4k/f`, not `3k/f`). At the next boundary,
  `NEWEPOCH` completes a pending calculation but applies no reward update if
  none was started. Merely extending the forecast would not address this.

## Discussion points

### How much margin do we have?

On mainnet, `k = 2,160` and `f = 0.05`, so `W = 129,600` slots (36 hours).
Under ideal independent elections, we expect `fW = 6,480` active slots. The
probability of **no leader being elected** in one fixed window is `(1 - f)^W`,
about `10^-2887` i.e. simply impossible. However, that is not the probability
of an outage: elected pools may be offline, partitioned or unable to publish
blocks.

We measured the following on historical chains. Epoch ranges are inclusive.
The sample covers 111 complete epochs, not the entire history of any network.

| Network | Epochs | Blocks | `k` | `W` (slots) | Max gap (slots) | Min blocks per `W` | Min blocks after `W` per epoch |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Mainnet | 671 | 21,477 | 2,160 | 129,600 | 259 | 6,330 | 14,969 |
| Preprod | 270-328 | 1,071,957 | 2,160 | 129,600 | 353 | 4,217 | 10,575 |
| Preview | 1000-1050 | 150,367 | 432 | 25,920 | 367 | 756 | 1,897 |

To reproduce, follow parent hashes on the settled chain. Use only pairs
inside the sample for `child.slot - parent.slot`. Count headers in every
fully contained interval `[s, s + W)`, including those crossing epoch
boundaries, and in each `[epoch_start + W, epoch_end)`. A difference of
exactly `W` leaves `W - 1` empty slots and is allowed. None of these samples
violated even the stronger growth target. They measure the margin, not a
guarantee for future chains.

### Why not enforce a maximum forecast?

At a fork `k` blocks deep we may need to validate `k+1` competing headers
before we know that the other chain is longer. Under Chain Growth, a
[forecast of `W` slots from the first competing header](https://ouroboros-consensus.cardano.intersectmbo.org/docs/references/miscellaneous/hard_won_wisdom/#why-use-the-honest-chain-growth-window-as-the-ledgers-stability-window)
is enough to cover the next `k` headers without their bodies. Our weaker
assumption alone does not guarantee this.

That forecast is not an upper bound on what we can know. For example,
`3k/f` slots into an epoch, knowing both this epoch's and the next epoch's
stake distributions gives us `17k/f` slots of stake information. We must
still determine the applicable protocol parameters and evolve the nonce
along the candidate headers.

As discussed in [Low-density chains, chapter 22](https://ouroboros-consensus.cardano.intersectmbo.org/pdfs/report.pdf#page=117),
recovering across a gap is a separate problem from ordinary chain selection.
Revisit this decision if network parameters change, measured gaps approach
`W`, or Cardano adopts a recovery procedure for skipped epochs.
