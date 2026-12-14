---
type: architecture
status: proposed
---

# CBOR encoding and decoding contexts

## Context

Amaru needs to decode data coming from other nodes:

  - Headers, from the `ChainSync` protocol.
  - Blocks, from `BlockFetch` protocol.
  - Transactions, from the `TxSubmission` protocol.

The exact form of this data depends on a protocol version associated to the bytes to decode.
That's why, in general, the Amaru decoders need to get a `ProtocolVersion` as their decoding context.
This is not however the only place where amaru decodes data. There are two others:

 1. Some data types are stored in the database or in snapshots
 1. The pure-stage library serializes some of effects parameters using the CBOR representation. For example, `Redeemers`, 
    via the `ValidateTxEffect`.

In the case of data stored in the database, we always want to be able to read the data that was previously stored.
If we use encoders and decoders that rely on protocol versions we might end-up storing data encoding, say, with
version 11, and an indefinite encoding for arrays where version 12 would not allow its decoding. 

Moreover, we need to be careful with the encoding instances that we create. In some cases, the data we receive must **not**
be encoded, we should just transmit the original bytes that were received. This avoids differences in re-encodings which
would results in mismatched hashes and signatures.

## Decisions

We use the same Rust data types regardless of their encoding or decoding. 
However we carefully define the `Decoding` and / or `Encoding` instances they support, and the context that must be used:

1. We use a generic context `C` when the encoding or decoding is independent of the protocol and storage for now but
   could change in the future.

2. We use `()` as a context when we know that the encoding or decoding will never change or we don't want to leave it 
   open to change for now. This is the case for `ByronAddress` (will never change) and protocol messages (we don't plan
   for any change).

3. We use `ProtocolVersion` for protocol-dependent data. The protocol version should be provided by the enclosing context:
   3.1 During bootstrap we use the snapshot's encoding version to decode the data.
   4.2 Received headers, blocks and transactions use the announced protocol version. 
   4.3 When forging blocks we use the protocol version provided by the ledger.
 
4. We use `Storage` for database entries and for restoring previously encoded CBOR in traces. The `Storage` instances 
   can be more lenient than the `ProtocolVersion` ones, because:
   - We only store validated data.
   - We want to be able to read all the previously stored data, even if the protocol format evolved over time.

5. Some data types, for example `Anchor`, can both be received from the network and depend on a specific protocol 
   version, but they are also be stored in the database. In that case the decoding context is `HasDecodingContext` and 
   the encoding context can just be `Storage`.

### Why `()` must not supply a default protocol version

Consider a transaction input with its transaction hash encoded as an indefinite-length CBOR byte string.
Protocol version 11 rejects this encoding. Version 12 accepts it.

The `TransactionBody` decoder passes the protocol version as a context to the input set at key 0.
Neither `Set` nor `TransactionInput` inspects the version, but both must pass it on to `Hash<32>`.

```text
TransactionBody -> Set<TransactionInput> -> TransactionInput -> Hash<32>
```

Suppose we dropped the version when decoding the input set.

```diff
- 0 => blanket(&mut inputs, k, d, version)?,
+ 0 => blanket(&mut inputs, k, d, &mut ())?,
```

Rust rejects this change because `()` does not implement `HasDecodingContext`.
If we implemented that trait for `()` and returned `CodecContext::Protocol(PROTOCOL_VERSION_12)`, the change would
compile. A caller decoding a V11 transaction would then silently accept the chunked hash under V12 rules.

### CodecContext

The `HasDecodingContext` and `HasEncodingContext` traits return a `CodecContext`:
```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodecContext {
    Protocol(ProtocolVersion),
    Storage,
}
```

A `CodecContext` codifies all the decisions related to encoding / decoding based on the context.
For example, in a context requiring a `ProtocolVersion`, for some data types we can ask if they can decode indefinite
length data:
```rust
pub trait HasDecodingContext {
    /// Accept chunked strings and indefinite-length records.
    fn allows_indefinite_length(&self) -> bool {
        let context = self.decoding_context();
        context.is_protocol_at_least(PROTOCOL_VERSION_12) || context.is_storage()
    }
...    
``` 

When forging a block, Amaru omits optional set tags from key and script witnesses at both V11 and V12.
Adding a tag to an untagged collection would increase the transaction size used to calculate the minimum fee.
Amaru preserves the original datum set and redeemer bytes because the script integrity hash covers them.

### Testing

All the data types that can be decoded using a `ProtocolVersion` context are tested via the `test_cbor_serialization`
conformance test and the datasets (one per era) provided [here](https://github.com/r2rationality/cardano-cbor-dataset).

Those tests require a CBOR `Encode` instance to compare decoded values to expected values. If the production code does
not offer any `Encode` instance, a `Storage` instance can be created under a `test-util` feature to support the encoding.
The exact encoding used for the test does not really matter because the test normalizes the encoded bytes before making
comparisons between actual and expected values.  

The data types that are stored in the database, via a `Storage` context, have additional tests:

 - A round-trip test, to check that we can decode what we encoded.
 - A non-regression test with hard-coded data, to make sure that we can decode data that was encoded before, even if
   the code evolves and encoders/decoders change at the same time without failing the round-trip test.

Note that the `Storage` context currently does not have any version, like `Protocol` has with `ProtocolVersion`.
However, this design makes it possible to add a `StorageVersion` later and account for some storage evolutions that we might 
want to introduce, for performance reasons for example. 

### API and extension methods

In order to navigate the various possibilities for encoding and decoding the Amaru data types, the following methods
have been introduced:

| Method name                             | Receiver  | Context            | Trailing bytes | Availability |
| --------------------------------------- | --------- | ------------------ | -------------- | ------------ |
| `decode_with`                           | `[u8]`    | `HasDecodingContext`           | Allowed        | Production   |
| `decode_versioned`                      | `[u8]`    | `ProtocolVersion` | Allowed        | Production   |
| `decode_versioned`                      | `Decoder` | `ProtocolVersion` | Allowed      | Production   |
| `decode_stored`                         | `Decoder` | `Storage`         | Allowed      | Production   |
| `decode_stored`                         | `[u8]`    | `Storage`         | Allowed        | Production   |
| `decode`                                | `[u8]`    | `()`               | Allowed        | Production   |
| `decode_no_leftovers`                   | `[u8]`    | `()`               | Rejected       | Production   |
| `decode_with_no_leftovers`              | `[u8]`    | `HasDecodingContext`           | Rejected       | Production   |
| `decode_versioned_no_leftovers`         | `[u8]`    | `ProtocolVersion` | Rejected       | Production   |
| `decode_stored_no_leftovers`            | `[u8]`    | `Storage`         | Rejected       | Production   |
| `encode`                                | `Value`   | `()`               | N/A            | Production   |
| `encode_with`                           | `Value`   | `HasEncodingContext`           | N/A            | Production   |
| `count_bytes_versioned`                 | `Value`   | `ProtocolVersion` | N/A            | Production   |
| `encode_versioned`                      | `Value`   | `ProtocolVersion` | N/A            | Production   |
| `encode_versioned`                      | `Encoder` | `ProtocolVersion` | N/A            | Production   |
| `encode_stored`                         | `Value`   | `Storage`         | N/A            | Production   |
| `encode_stored`                         | `Encoder` | `Storage`         | N/A            | Production   |
| `decode_versioned_default`              | `[u8]`    | Default protocol   | Allowed        | Tests        |
| `decode_stored_default`                 | `[u8]`    | Default storage    | Allowed        | Tests        |
| `decode_versioned_default_no_leftovers` | `[u8]`    | Default protocol   | Rejected       | Tests        |
| `decode_stored_default_no_leftovers`    | `[u8]`    | Default storage    | Rejected       | Tests        |
| `decode_versioned_default`              | `Decoder` | Default protocol   | Allowed      | Tests        |
| `decode_stored_default`                 | `Decoder` | Default storage    | Allowed      | Tests        |
| `encode_versioned_default`              | `Encoder` | Default protocol   | N/A            | Tests        |
| `encode_stored_default`                 | `Encoder` | Default storage    | N/A            | Tests        |
| `count_bytes_versioned_default`         | `Value`   | Default protocol   | N/A            | Tests        |
| `encode_versioned_default`              | `Value`   | Default protocol   | N/A            | Tests        |
| `encode_stored_default`                 | `Value`   | Default storage    | N/A            | Tests        |

Notes:

 - `versioned` indicates the use of a `ProtocolVersion` context.
 - `stored` indicates the use of a `Storage` context.
 - `no_leftovers` checks if there are trailing bytes after decoding.
 - `default` contexts are only used in tests to simplify expressions. We want to be very intentional about the context
   that we are using to encode or decode a value.

## Consequences

The rules and destinations of encoded / decoded data are much clearer and less prone to errors:

 - Decoding or encoding with the wrong protocol version.
 - Not being able to decode stored data.

The code is also a bit more complex and force the developers to think carefully about the different contexts for 
encoding / decoding.

## Discussion points

 - The encoding / decoding context has not been extended to protocol messages (chainsync, blockfetch, etc...) but we
could also envision using a specific context there if we ever find discrepancies between node implementations.

 - An alternative design would be to store piece of data with the protocol version it was created in, and use that version
   for decoding. It seems that this would complicate the database schema and queries though.
