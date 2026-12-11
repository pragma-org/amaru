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

use amaru_kernel::{PlutusScript, PlutusVersion, ProtocolVersion, reify_plutus_version};
use bumpalo::collections::Vec as BumpVec;
use stacksafe::stacksafe;

use super::{
    tag,
    tag::{BUILTIN_TAG_WIDTH, CONST_TAG_WIDTH, TERM_TAG_WIDTH},
};
use crate::{
    arena::Arena,
    binder::{Binder, DeBruijn},
    builtin::DefaultFunction,
    constant::Constant,
    ledger_value::{CurrencyEntry, LedgerValue, TokenEntry, check_quantity_range, count_stats},
    machine::MachineVersion,
    program::Program,
    term::Term,
    typ::Type,
};

mod decoder;
pub use decoder::{Ctx, Decoder, SimpleCtx};

mod error;
pub use error::FlatDecodeError;

/// Decode a 'DeBruijn' UPLC program from encoded flat bytes.
pub fn decode_plutus_script<'a, const V: usize>(
    script: &PlutusScript<V>,
    protocol_version: ProtocolVersion,
    arena: &'a Arena,
) -> Result<(&'a Program<'a, DeBruijn>, PlutusVersion), FlatDecodeError> {
    let (bytes, envelope_remainder) = script.unwrap_envelope().map_err(|e| {
        FlatDecodeError::Message(format!("unable to get raw flat bytes: error={e}, script={script:#?}"))
    })?;

    // TODO: carry IsKnownPlutusVersion constraint
    //
    // We should carry the `IsKnownPlutusVersion` constraint up until here if possible, so
    // that this conversion can be infaillible. This means that upon successfully decoding a
    // transaction, we should instantiate the constraint and carry it through; until that is too
    // cumbersome.
    let plutus_version = reify_plutus_version::<V>()
        .ok_or_else(|| FlatDecodeError::Message(format!("unable to reify type-level Plutus version '{V:#?}' ??!")))?;

    if plutus_version.introduced_in() > protocol_version {
        return Err(FlatDecodeError::Message(format!(
            "non-available Plutus version {plutus_version} for protocol version {protocol_version}; it is only introduced in {}",
            plutus_version.introduced_in()
        )));
    }

    // For backwards compatability, we must allow bytes after the envelope for Plutus V1 and V2.
    if plutus_version >= PlutusVersion::V3 && envelope_remainder > 0 {
        return Err(FlatDecodeError::TrailingEnvelopeBytes(envelope_remainder));
    }

    let (program, remainder) = decode(arena, bytes, plutus_version, protocol_version)?;

    if remainder > 0 {
        return Err(FlatDecodeError::TrailingBytes(remainder));
    }

    Ok((program, plutus_version))
}

/// Decode a FLAT-encoded program according to a specific protocol version.
///
/// CONSTR/CASE terms, certain constants and certain builtins are rejected when the program version
/// or protocol version combination disallows them.
/// Program-version availability is checked at evaluation, so reference scripts can carry versions
/// that are not yet executable.
pub fn decode<'a, V>(
    arena: &'a Arena,
    bytes: &[u8],
    plutus_version: PlutusVersion,
    protocol_version: ProtocolVersion,
) -> Result<(&'a Program<'a, V>, usize), FlatDecodeError>
where
    V: Binder<'a>,
{
    let mut decoder = Decoder::new(bytes);

    let version = [
        decode_version_component(&mut decoder)?,
        decode_version_component(&mut decoder)?,
        decode_version_component(&mut decoder)?,
    ];
    let flat_version = version.contains(&None).then(|| &*arena.as_bump().alloc_slice_copy(&bytes[..decoder.pos]));
    let [major, minor, patch] = version.map(|component| component.unwrap_or(usize::MAX));
    let machine_version = MachineVersion::new(major, minor, patch);

    let mut ctx = Ctx { arena, machine_version, protocol_version, plutus_version };

    let term = decode_term(&mut ctx, &mut decoder)?;

    decoder.filler()?;

    let remainder = decoder.buffer.len() - decoder.pos;

    Ok((Program::new_with_flat_version(arena, machine_version, term, flat_version), remainder))
}

/// Read a byte-aligned Flat natural through its terminating byte. An out-of-range value is reported
/// separately from a truncated encoding.
fn decode_version_component(decoder: &mut Decoder<'_>) -> Result<Option<usize>, FlatDecodeError> {
    debug_assert_eq!(decoder.used_bits, 0);
    let bytes = &decoder.buffer[decoder.pos..];
    let last = bytes.iter().position(|byte| byte & 0x80 == 0).ok_or(FlatDecodeError::NotEnoughBits(8))?;
    decoder.pos += last + 1;

    Ok(bytes[..=last]
        .iter()
        .rev()
        .try_fold(0usize, |value, byte| value.checked_mul(128)?.checked_add(usize::from(byte & 0x7f))))
}

#[stacksafe]
fn decode_term<'a, V>(ctx: &mut Ctx<'a>, decoder: &mut Decoder<'_>) -> Result<&'a Term<'a, V>, FlatDecodeError>
where
    V: Binder<'a>,
{
    let tag = decoder.bits8(TERM_TAG_WIDTH)?;

    match tag {
        // Var
        tag::VAR => Ok(Term::var(ctx.arena, V::var_decode(ctx.arena, decoder)?)),
        // Delay
        tag::DELAY => {
            let term = decode_term(ctx, decoder)?;

            Ok(term.delay(ctx.arena))
        }
        // Lambda
        tag::LAMBDA => {
            let param = V::parameter_decode(ctx.arena, decoder)?;

            let term = decode_term(ctx, decoder)?;

            Ok(term.lambda(ctx.arena, param))
        }
        // Apply
        tag::APPLY => {
            let function = decode_term(ctx, decoder)?;
            let argument = decode_term(ctx, decoder)?;

            let term = function.apply(ctx.arena, argument);

            Ok(term)
        }
        // Constant
        tag::CONSTANT => {
            let constant = decode_constant(ctx, decoder)?;

            Ok(Term::constant(ctx.arena, constant))
        }
        // Force
        tag::FORCE => {
            let term = decode_term(ctx, decoder)?;

            Ok(term.force(ctx.arena))
        }
        // Error
        tag::ERROR => Ok(Term::error(ctx.arena)),
        // Builtin
        tag::BUILTIN => {
            let builtin_tag = decoder.bits8(BUILTIN_TAG_WIDTH)?;

            let function = DefaultFunction::try_from(builtin_tag)
                .map_err(|()| FlatDecodeError::DefaultFunctionNotFound(builtin_tag))?;

            if !ctx.is_builtin_available(function) {
                return Err(FlatDecodeError::BuiltinNotAvailable(builtin_tag, format!("{function:?}")));
            }

            let term = Term::builtin(ctx.arena, function);

            Ok(term)
        }
        // Constr
        tag::CONSTR => {
            if !ctx.is_constr_case_available() {
                return Err(FlatDecodeError::TermNotAvailable(tag::CONSTR, "constr"));
            }

            let tag = decoder.word()?;
            let fields = decoder.list_with(ctx, decode_term)?;
            let max_fields = ctx.max_constr_fields();
            if fields.len() > max_fields {
                return Err(FlatDecodeError::ConstructorTooWide(fields.len(), max_fields));
            }
            let fields = ctx.arena.alloc(fields);

            let term = Term::constr(ctx.arena, tag, fields);

            Ok(term)
        }
        // Case
        tag::CASE => {
            if !ctx.is_constr_case_available() {
                return Err(FlatDecodeError::TermNotAvailable(tag::CASE, "case"));
            }

            let constr = decode_term(ctx, decoder)?;
            let branches = decoder.list_with(ctx, decode_term)?;
            let branches = ctx.arena.alloc(branches);

            Ok(Term::case(ctx.arena, constr, branches))
        }
        _ => Err(FlatDecodeError::UnknownTermConstructor(tag)),
    }
}

#[stacksafe]
fn type_from_tags<'a>(ctx: &Ctx<'a>, tags: &[u8]) -> Result<(&'a Type<'a>, usize), FlatDecodeError> {
    match tags {
        [tag::INTEGER, ..] => Ok((Type::integer(ctx.arena), 1)),
        [tag::BYTE_STRING, ..] => Ok((Type::byte_string(ctx.arena), 1)),
        [tag::STRING, ..] => Ok((Type::string(ctx.arena), 1)),
        [tag::UNIT, ..] => Ok((Type::unit(ctx.arena), 1)),
        [tag::BOOL, ..] => Ok((Type::bool(ctx.arena), 1)),
        [tag::DATA, ..] => Ok((Type::data(ctx.arena), 1)),
        [tag::PROTO_LIST_ONE, tag::PROTO_LIST_TWO, rest @ ..] => {
            let (sub_typ, consumed) = type_from_tags(ctx, rest)?;
            Ok((Type::list(ctx.arena, sub_typ), 2 + consumed))
        }
        [tag::PROTO_ARRAY_ONE, tag::PROTO_ARRAY_TWO, rest @ ..] => {
            let (sub_typ, consumed) = type_from_tags(ctx, rest)?;
            Ok((Type::array(ctx.arena, sub_typ), 2 + consumed))
        }
        [tag::PROTO_PAIR_ONE, tag::PROTO_PAIR_TWO, tag::PROTO_PAIR_THREE, rest @ ..] => {
            let (sub_typ1, consumed1) = type_from_tags(ctx, rest)?;
            let rest2 = &rest[consumed1..];
            let (sub_typ2, consumed2) = type_from_tags(ctx, rest2)?;

            Ok((Type::pair(ctx.arena, sub_typ1, sub_typ2), 3 + consumed1 + consumed2))
        }
        [tag::BLS12_381_G1_ELEMENT, ..] => Ok((Type::g1(ctx.arena), 1)),
        [tag::BLS12_381_G2_ELEMENT, ..] => Ok((Type::g2(ctx.arena), 1)),
        [tag::BLS12_381_ML_RESULT, ..] => Ok((Type::ml_result(ctx.arena), 1)),
        [tag::VALUE, ..] => Ok((Type::value(ctx.arena), 1)),
        [] => Err(FlatDecodeError::MissingTypeTag),
        x => Err(FlatDecodeError::UnknownTypeTags(x.to_vec())),
    }
}

// BLS literals not supported
fn decode_constant<'a>(ctx: &mut Ctx<'a>, d: &mut Decoder<'_>) -> Result<&'a Constant<'a>, FlatDecodeError> {
    let tags = decode_constant_tags(ctx, d)?;
    let max_tags = ctx.max_type_header_tags();
    if tags.len() > max_tags {
        return Err(FlatDecodeError::TypeHeaderTooLong(tags.len(), max_tags));
    }
    let (ty, consumed) = type_from_tags(ctx, tags.as_slice())?;
    if consumed != tags.len() {
        return Err(FlatDecodeError::UnknownTypeTags(tags.to_vec()));
    }

    decode_constant_with_type(ctx, d, ty)
}

// BLS literals not supported
#[stacksafe]
fn decode_constant_with_type<'a>(
    ctx: &mut Ctx<'a>,
    d: &mut Decoder<'_>,
    ty: &Type<'a>,
) -> Result<&'a Constant<'a>, FlatDecodeError> {
    match ty {
        Type::Integer => {
            let v = d.integer()?;
            let v = ctx.arena.alloc_integer(v);

            Ok(Constant::integer(ctx.arena, v))
        }
        Type::ByteString => {
            let b = d.bytes(ctx.arena)?;
            let b = ctx.arena.alloc(b);

            Ok(Constant::byte_string(ctx.arena, b))
        }
        Type::Bool => {
            let v = d.bit()?;

            Ok(Constant::bool(ctx.arena, v))
        }
        Type::String => {
            let s = d.utf8(ctx.arena)?;
            let s = ctx.arena.alloc(s);

            Ok(Constant::string(ctx.arena, s))
        }
        Type::Unit => Ok(Constant::unit(ctx.arena)),
        Type::List(sub_typ) => {
            let fields = d.list_with(ctx, |ctx, d| decode_constant_with_type(ctx, d, sub_typ))?;
            let fields = ctx.arena.alloc(fields);

            Ok(Constant::proto_list(ctx.arena, sub_typ, fields))
        }
        Type::Array(sub_typ) => {
            let fields = d.list_with(ctx, |ctx, d| decode_constant_with_type(ctx, d, sub_typ))?;
            let fields = ctx.arena.alloc(fields);
            Ok(Constant::proto_array(ctx.arena, sub_typ, fields))
        }
        Type::Pair(sub_typ1, sub_typ2) => {
            let fst = decode_constant_with_type(ctx, d, sub_typ1)?;
            let snd = decode_constant_with_type(ctx, d, sub_typ2)?;

            Ok(Constant::proto_pair(ctx.arena, sub_typ1, sub_typ2, fst, snd))
        }
        Type::Data => {
            let cbor = d.bytes(ctx.arena)?;
            let data = minicbor::decode_with(&cbor, &mut SimpleCtx { arena: ctx.arena })?;

            Ok(Constant::data(ctx.arena, data))
        }
        // BLS12-381 element *values* have no flat encoding: their `Flat` instances fail in the
        // Haskell implementation (plutus #5663), so a script carrying an actual BLS constant is
        // malformed there too. The *types* must still decode (see `type_from_tags`) so that
        // constants like `(con (list bls12_381_G1_element) [])`, which contain no element value,
        // deserialize exactly as they do on the Haskell side.
        Type::Bls12_381G1Element | Type::Bls12_381G2Element | Type::Bls12_381MlResult => {
            Err(FlatDecodeError::BlsValueNotSupported)
        }
        Type::Value => decode_value(ctx, d),
    }
}

fn decode_value<'a>(ctx: &mut Ctx<'a>, d: &mut Decoder<'_>) -> Result<&'a Constant<'a>, FlatDecodeError> {
    let arena = ctx.arena;

    let mut currency_entries = BumpVec::new_in(arena.as_bump());
    let mut prev_ccy: Option<&[u8]> = None;

    // Outer map: bit-prefix list of (ByteString, Map ByteString Integer)
    while d.bit()? {
        let ccy = d.bytes(arena)?;

        if ccy.len() > 32 {
            return Err(FlatDecodeError::Message("Value key exceeds 32 bytes".into()));
        }

        let ccy: &'a [u8] = arena.alloc(ccy);

        // Currency symbols must be strictly ascending
        if let Some(prev) = prev_ccy
            && prev >= ccy
        {
            return Err(FlatDecodeError::Message("Value currency symbols not strictly ascending".into()));
        }
        prev_ccy = Some(ccy);

        let mut token_entries = BumpVec::new_in(arena.as_bump());
        let mut prev_tok: Option<&[u8]> = None;

        // Inner map: bit-prefix list of (ByteString, Integer)
        while d.bit()? {
            let tok = d.bytes(arena)?;

            if tok.len() > 32 {
                return Err(FlatDecodeError::Message("Value token name exceeds 32 bytes".into()));
            }

            let tok: &'a [u8] = arena.alloc(tok);

            // Token names must be strictly ascending
            if let Some(prev) = prev_tok
                && prev >= tok
            {
                return Err(FlatDecodeError::Message("Value token names not strictly ascending".into()));
            }
            prev_tok = Some(tok);

            let qty = d.integer()?;

            if check_quantity_range(&qty).is_err() {
                return Err(FlatDecodeError::Message("Value quantity out of range".into()));
            }

            // No zero quantities
            if qty.is_zero() {
                return Err(FlatDecodeError::Message("Value contains zero quantity".into()));
            }

            let qty = arena.alloc_integer(qty);

            token_entries.push(TokenEntry { name: tok, quantity: qty });
        }

        let tokens: &'a [TokenEntry<'a>] = arena.alloc(token_entries);

        // No empty inner maps
        if tokens.is_empty() {
            return Err(FlatDecodeError::Message("Value contains empty inner map".into()));
        }

        currency_entries.push(CurrencyEntry { currency: ccy, tokens });
    }

    let entries: &'a [CurrencyEntry<'a>] = arena.alloc(currency_entries);
    let (size, negative_count) = count_stats(entries);

    let v = arena.alloc(LedgerValue { entries, size, negative_count });

    Ok(Constant::ledger_value(arena, v))
}

fn decode_constant_tags<'a>(ctx: &mut Ctx<'a>, d: &mut Decoder<'_>) -> Result<BumpVec<'a, u8>, FlatDecodeError> {
    d.list_with(ctx, |_arena, d| decode_constant_tag(d))
}

fn decode_constant_tag(d: &mut Decoder<'_>) -> Result<u8, FlatDecodeError> {
    d.bits8(CONST_TAG_WIDTH)
}

#[cfg(test)]
mod tests {
    use amaru_kernel::{PROTOCOL_VERSION_10, protocol_version::PROTOCOL_VERSION_11};
    use hex;

    use super::*;
    use crate::{
        arena::Arena,
        binder::DeBruijn,
        constant::Integer,
        flat::{Encoder, encode},
        machine::{ExBudget, MachineError},
    };

    const ABOVE_U64: u128 = 1 << u64::BITS;

    #[test_case::test_case([ABOVE_U64, 0, 0], true; "major")]
    #[test_case::test_case([1, ABOVE_U64, 0], true; "minor")]
    #[test_case::test_case([1, 0, ABOVE_U64], false; "patch")]
    #[test_case::test_case([0, ABOVE_U64, 0], false; "minor below the major threshold")]
    fn large_program_versions_round_trip(components: [u128; 3], constr_case_available: bool) {
        let mut encoder = Encoder::default();
        for component in components {
            encoder.big_word(component.into());
        }
        let header_len = encoder.buffer.len();
        let bytes = &encoder.bits(TERM_TAG_WIDTH as i64, tag::ERROR).filler().buffer;

        let arena = Arena::new();
        let (program, remainder) = decode::<DeBruijn>(&arena, bytes, PlutusVersion::V3, PROTOCOL_VERSION_10).unwrap();
        assert_eq!(remainder, 0);
        assert_eq!(program.version.is_constr_case_available(), constr_case_available);
        assert_eq!(encode(program).unwrap(), *bytes);
        assert!(encode(program.apply(&arena, program.term)).unwrap().starts_with(&bytes[..header_len]));

        let result = program.eval_default(&arena);
        assert!(matches!(result.error(), Some(MachineError::UnavailableProgramVersion(_))));
        assert_eq!(result.info.consumed_budget, ExBudget { mem: 0, cpu: 0 });
    }

    #[test]
    fn version_components_accept_zero_extension_and_require_termination() {
        let mut bytes = vec![0x80; usize::BITS.div_ceil(7) as usize];
        bytes[0] |= 1;
        assert!(decode_version_component(&mut Decoder::new(&bytes)).is_err());
        bytes.push(0);
        assert_eq!(decode_version_component(&mut Decoder::new(&bytes)).unwrap(), Some(1));
    }

    #[test]
    fn decode_program_big_constr_tag() {
        // (program 1.1.0
        //   [
        //     [
        //       (builtin addInteger)
        //       (con integer 1)
        //     ]
        //     [ (force (force (builtin fstPair)))
        //       [ (builtin unConstrData)
        //         (con data (Constr 128 [I 0, I 1]))
        //       ]
        //     ]
        //   ])
        let bytes = hex::decode("0101003370090011aab9d375498109d8668218809f0001ff0001").unwrap();
        let arena = Arena::new();
        let program: Result<(&Program<'_, DeBruijn>, _), _> =
            decode(&arena, &bytes, PlutusVersion::V3, PROTOCOL_VERSION_10);
        match program {
            Ok((program, _)) => {
                let eval_result = program.eval_default(&arena);
                let term = eval_result.into_term().unwrap();
                assert_eq!(term, &Term::Constant(&Constant::Integer(&Integer::from(129))));
            }
            Err(_) => {
                panic!();
            }
        }
    }

    #[test]
    fn decode_program_bigint() {
        // (program 1.1.0
        //   [
        //     [
        //       (builtin addInteger)
        //       (con integer 1)
        //     ]
        //     [ (builtin unIData)
        //       [ (force (builtin headList))
        //         [ (force (force (builtin sndPair)))
        //           [ (builtin unConstrData)
        //             (con data (Constr 0 [I 999999999999999999999999999]))
        //           ]
        //         ]
        //       ]
        //     ]
        //   ])
        let bytes =
            hex::decode("0101003370090011bad357426aae78dd526112d8799fc24c033b2e3c9fd0803ce7ffffffff0001").unwrap();
        let arena = Arena::new();
        let program: Result<(&Program<'_, DeBruijn>, _), _> =
            decode(&arena, &bytes, PlutusVersion::V3, PROTOCOL_VERSION_10);
        match program {
            Ok((program, _)) => {
                let eval_result = program.eval_default(&arena);
                let term = eval_result.into_term().unwrap();
                assert_eq!(
                    term,
                    &Term::Constant(&Constant::Integer(&Integer::from(1_000_000_000_000_000_000_000_000_000i128)))
                );
            }
            Err(e) => {
                panic!("{}", e);
            }
        }
    }

    #[test]
    fn decode_program_list() {
        // (program 1.1.0
        //   [
        //     [
        //       (builtin multiplyInteger)
        //       (con integer 2)
        //     ]
        //     [ (builtin unIData)
        //       [ (force (builtin headList))
        //         [ (force (builtin tailList))
        //           [ (builtin unListData)
        //             (con data (List [I 7, I 14]))
        //           ]
        //         ]
        //       ]
        //     ]
        //   ])
        let bytes = hex::decode("0101003370490021bad357426ae88dd62601049f070eff0001").unwrap();
        let arena = Arena::new();
        let program: Result<(&Program<'_, DeBruijn>, _), _> =
            decode(&arena, &bytes, PlutusVersion::V3, PROTOCOL_VERSION_10);
        match program {
            Ok((program, _)) => {
                let eval_result = program.eval_default(&arena);
                let term = eval_result.into_term().unwrap();
                assert_eq!(term, &Term::Constant(&Constant::Integer(&Integer::from(28))));
            }
            Err(e) => {
                panic!("{}", e);
            }
        }
    }

    #[test_case::test_case(PlutusVersion::V1, PROTOCOL_VERSION_10 => matches Ok(_) ; "V1 1.1 before protocol 11")]
    #[test_case::test_case(PlutusVersion::V2, PROTOCOL_VERSION_10 => matches Ok(_) ; "V2 1.1 before protocol 11")]
    #[test_case::test_case(PlutusVersion::V1, PROTOCOL_VERSION_11 => matches Ok(_) ; "V1 1.1 at protocol 11")]
    #[test_case::test_case(PlutusVersion::V2, PROTOCOL_VERSION_11 => matches Ok(_) ; "V2 1.1 at protocol 11")]
    #[test_case::test_case(PlutusVersion::V3, PROTOCOL_VERSION_10 => matches Ok(_) ; "V3 1.1 at protocol 10")]
    fn unavailable_program_versions_can_be_decoded(
        plutus_version: PlutusVersion,
        protocol_version: amaru_kernel::ProtocolVersion,
    ) -> Result<(), FlatDecodeError> {
        let arena = Arena::new();
        let program = Program::new(&arena, MachineVersion::V1_1_0, Term::<DeBruijn>::error(&arena));
        let bytes = crate::flat::encode::encode(program).expect("the program encodes");

        let decoded = Arena::new();
        decode::<DeBruijn>(&decoded, &bytes, plutus_version, protocol_version).map(|_| ())
    }

    /// `maxBoundsByPV` in plutus-ledger-api leaves a `constr`'s arity unbounded below protocol
    /// version 11 and caps it at 1024 from there on.
    #[test_case::test_case(PROTOCOL_VERSION_10, 1025 => matches Ok(_)  ; "1025 fields before v11")]
    #[test_case::test_case(PROTOCOL_VERSION_11, 1024 => matches Ok(_)  ; "1024 fields at v11")]
    #[test_case::test_case(PROTOCOL_VERSION_11, 1025 => matches Err(_) ; "1025 fields at v11")]
    fn constr_arity_is_bounded_from_version_11(
        protocol_version: amaru_kernel::ProtocolVersion,
        arity: usize,
    ) -> Result<(), FlatDecodeError> {
        let arena = Arena::new();

        let fields = arena.alloc((0..arity).map(|_| Term::<DeBruijn>::error(&arena)).collect::<Vec<_>>());
        let term = Term::constr(&arena, 0, fields);
        let program = Program::new(&arena, crate::machine::MachineVersion::V1_1_0, term);

        let bytes = crate::flat::encode::encode(program).expect("the program encodes");

        let decoded = Arena::new();
        decode::<DeBruijn>(&decoded, &bytes, PlutusVersion::V3, protocol_version).map(|_| ())
    }

    /// `builtinsIntroducedIn` is keyed by ledger language *and* protocol version, so the same
    /// builtin can be legal in one language and rejected in another at the same protocol version.
    ///
    /// `serialiseData` is batch 2: it shipped with Plutus V2 at Vasil and with V3 at Chang, but
    /// reaches V1 only at van Rossem. `expModInteger` is batch 6, which no language has before
    /// van Rossem.
    #[test_case::test_case(DefaultFunction::SerialiseData,  PlutusVersion::V1, PROTOCOL_VERSION_10 => matches Err(_) ; "serialiseData in V1 before v11")]
    #[test_case::test_case(DefaultFunction::SerialiseData,  PlutusVersion::V1, PROTOCOL_VERSION_11 => matches Ok(_)  ; "serialiseData in V1 at v11")]
    #[test_case::test_case(DefaultFunction::SerialiseData,  PlutusVersion::V2, PROTOCOL_VERSION_10 => matches Ok(_)  ; "serialiseData in V2 before v11")]
    #[test_case::test_case(DefaultFunction::SerialiseData,  PlutusVersion::V3, PROTOCOL_VERSION_10 => matches Ok(_)  ; "serialiseData in V3 before v11")]
    #[test_case::test_case(DefaultFunction::ExpModInteger,  PlutusVersion::V3, PROTOCOL_VERSION_10 => matches Err(_) ; "expModInteger in V3 before v11")]
    #[test_case::test_case(DefaultFunction::ExpModInteger,  PlutusVersion::V3, PROTOCOL_VERSION_11 => matches Ok(_)  ; "expModInteger in V3 at v11")]
    #[test_case::test_case(DefaultFunction::AddInteger,     PlutusVersion::V1, PROTOCOL_VERSION_10 => matches Ok(_)  ; "batch 1 is available everywhere")]
    fn builtin_availability_depends_on_the_language(
        builtin: DefaultFunction,
        plutus_version: PlutusVersion,
        protocol_version: amaru_kernel::ProtocolVersion,
    ) -> Result<(), FlatDecodeError> {
        let arena = Arena::new();
        let term = Term::<DeBruijn>::builtin(&arena, builtin);
        let program = Program::new(
            &arena,
            match plutus_version {
                PlutusVersion::V1 | PlutusVersion::V2 => crate::machine::MachineVersion::V1_0_0,
                PlutusVersion::V3 => crate::machine::MachineVersion::V1_1_0,
            },
            term,
        );

        let bytes = crate::flat::encode::encode(program).expect("the program encodes");

        let decoded = Arena::new();
        decode::<DeBruijn>(&decoded, &bytes, plutus_version, protocol_version).map(|_| ())
    }

    #[test_case::test_case("010100480281"         => matches Ok(_)                                    ; "integer")]
    #[test_case::test_case("010100484015"         => matches Err(FlatDecodeError::UnknownTypeTags(_)) ; "integer with a trailing tag")]
    #[test_case::test_case("0101004bded0800811"   => matches Ok(_)                                    ; "pair")]
    #[test_case::test_case("0101004bded084004081" => matches Err(FlatDecodeError::UnknownTypeTags(_)) ; "pair with a trailing tag")]
    #[test_case::test_case("0101004bd601"         => matches Ok(_)                                    ; "list")]
    #[test_case::test_case("0101004bd61101"       => matches Err(FlatDecodeError::UnknownTypeTags(_)) ; "list with a trailing tag")]
    fn constant_type_tags_must_be_fully_consumed(flat: &str) -> Result<(), FlatDecodeError> {
        let bytes = hex::decode(flat).unwrap();
        let arena = Arena::new();
        decode::<DeBruijn>(&arena, &bytes, PlutusVersion::V3, PROTOCOL_VERSION_11).map(|_| ())
    }
}
