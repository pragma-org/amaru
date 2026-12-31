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

pub use crate::integer::Integer;
pub(crate) use crate::integer::Natural;
use crate::{
    arena::Arena, binder::Eval, data::PlutusData, ledger_value::LedgerValue, machine::MachineError, typ::Type,
};

mod list;
mod proto_list;
pub use list::{List, ListIter};
pub(crate) use proto_list::ProtoListRepr;
pub use proto_list::{ProtoList, ProtoListIter};

static UNIT_CONSTANT: Constant<'static> = Constant::Unit;
static TRUE_CONSTANT: Constant<'static> = Constant::Boolean(true);
static FALSE_CONSTANT: Constant<'static> = Constant::Boolean(false);

/// Arena-allocated payload for [`Constant::ProtoArray`], stored behind a single pointer so
/// [`Constant`] stays at 24 bytes.
#[derive(Debug, PartialEq)]
pub struct ProtoArray<'a> {
    pub inner: &'a Type<'a>,
    pub values: &'a [&'a Constant<'a>],
}

#[derive(Debug, PartialEq)]
pub enum Constant<'a> {
    Integer(&'a Integer),
    ByteString(&'a [u8]),
    String(&'a str),
    Boolean(bool),
    Data(&'a PlutusData<'a>),
    ProtoList(ProtoList<'a>),
    ProtoArray(&'a ProtoArray<'a>),
    ProtoPair(&'a Constant<'a>, &'a Constant<'a>),
    Unit,
    Bls12_381G1Element(&'a blst::blst_p1),
    Bls12_381G2Element(&'a blst::blst_p2),
    Bls12_381MlResult(&'a blst::blst_fp12),
    Value(&'a LedgerValue<'a>),
}

pub fn integer(arena: &Arena) -> &Integer {
    arena.alloc_integer(Integer::default())
}

pub fn integer_from(arena: &Arena, i: i128) -> &Integer {
    arena.alloc_integer(Integer::from(i))
}

impl<'a> Constant<'a> {
    pub fn integer(arena: &'a Arena, i: &'a Integer) -> &'a Constant<'a> {
        arena.alloc(Constant::Integer(i))
    }

    pub fn integer_from(arena: &'a Arena, i: i128) -> &'a Constant<'a> {
        arena.alloc(Constant::Integer(integer_from(arena, i)))
    }

    pub fn byte_string(arena: &'a Arena, bytes: &'a [u8]) -> &'a Constant<'a> {
        arena.alloc(Constant::ByteString(bytes))
    }

    pub fn string(arena: &'a Arena, s: &'a str) -> &'a Constant<'a> {
        arena.alloc(Constant::String(s))
    }

    pub fn bool(_arena: &'a Arena, v: bool) -> &'a Constant<'a> {
        if v { &TRUE_CONSTANT } else { &FALSE_CONSTANT }
    }

    pub fn data(arena: &'a Arena, d: &'a PlutusData<'a>) -> &'a Constant<'a> {
        arena.alloc(Constant::Data(d))
    }

    pub fn unit(_arena: &'a Arena) -> &'a Constant<'a> {
        &UNIT_CONSTANT
    }

    pub fn proto_list(arena: &'a Arena, inner: &'a Type<'a>, values: &'a [&'a Constant<'a>]) -> &'a Constant<'a> {
        arena.alloc(Constant::ProtoList(ProtoList::from_constants(arena, inner, values)))
    }

    pub(crate) fn proto_list_from(arena: &'a Arena, values: ProtoList<'a>) -> &'a Constant<'a> {
        arena.alloc(Constant::ProtoList(values))
    }

    pub(crate) fn proto_list_cons(arena: &'a Arena, head: &'a Constant<'a>, tail: ProtoList<'a>) -> &'a Constant<'a> {
        arena.alloc(Constant::ProtoList(ProtoList::cons(arena, head, tail)))
    }

    pub fn proto_array(arena: &'a Arena, inner: &'a Type<'a>, values: &'a [&'a Constant<'a>]) -> &'a Constant<'a> {
        arena.alloc(Constant::ProtoArray(arena.alloc(ProtoArray { inner, values })))
    }

    pub fn proto_pair(
        arena: &'a Arena,
        first_value: &'a Constant<'a>,
        second_value: &'a Constant<'a>,
    ) -> &'a Constant<'a> {
        arena.alloc(Constant::ProtoPair(first_value, second_value))
    }

    pub fn g1(arena: &'a Arena, g1: &'a blst::blst_p1) -> &'a Constant<'a> {
        arena.alloc(Constant::Bls12_381G1Element(g1))
    }

    pub fn g2(arena: &'a Arena, g2: &'a blst::blst_p2) -> &'a Constant<'a> {
        arena.alloc(Constant::Bls12_381G2Element(g2))
    }

    pub fn ml_result(arena: &'a Arena, ml_res: &'a blst::blst_fp12) -> &'a Constant<'a> {
        arena.alloc(Constant::Bls12_381MlResult(ml_res))
    }

    pub fn ledger_value(arena: &'a Arena, v: &'a LedgerValue<'a>) -> &'a Constant<'a> {
        arena.alloc(Constant::Value(v))
    }

    pub fn unwrap_data<V>(&'a self) -> Result<&'a PlutusData<'a>, MachineError<'a, V>>
    where
        V: Eval<'a>,
    {
        #[expect(clippy::wildcard_enum_match_arm)]
        match self {
            Constant::Data(data) => Ok(data),
            _ => Err(MachineError::not_data(self)),
        }
    }

    pub fn type_of(&self, arena: &'a Arena) -> &'a Type<'a> {
        match self {
            Constant::Integer(_) => Type::integer(arena),
            Constant::ByteString(_) => Type::byte_string(arena),
            Constant::String(_) => Type::string(arena),
            Constant::Boolean(_) => Type::bool(arena),
            Constant::Data(_) => Type::data(arena),
            Constant::ProtoList(list) => Type::list(arena, list.element_type()),
            Constant::ProtoArray(array) => Type::array(arena, array.inner),
            Constant::ProtoPair(first, second) => Type::pair(arena, first.type_of(arena), second.type_of(arena)),
            Constant::Unit => Type::unit(arena),
            Constant::Bls12_381G1Element(_) => Type::g1(arena),
            Constant::Bls12_381G2Element(_) => Type::g2(arena),
            Constant::Bls12_381MlResult(_) => Type::ml_result(arena),
            Constant::Value(_) => Type::value(arena),
        }
    }
}
