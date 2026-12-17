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

use crate::arena::Arena;

static TYPE_BOOL: Type<'static> = Type::Bool;
static TYPE_INTEGER: Type<'static> = Type::Integer;
static TYPE_STRING: Type<'static> = Type::String;
static TYPE_BYTE_STRING: Type<'static> = Type::ByteString;
static TYPE_UNIT: Type<'static> = Type::Unit;
static TYPE_DATA: Type<'static> = Type::Data;
static TYPE_G1: Type<'static> = Type::Bls12_381G1Element;
static TYPE_G2: Type<'static> = Type::Bls12_381G2Element;
static TYPE_ML_RESULT: Type<'static> = Type::Bls12_381MlResult;
static TYPE_VALUE: Type<'static> = Type::Value;
static TYPE_PAIR_DATA_DATA: Type<'static> = Type::Pair(&TYPE_DATA, &TYPE_DATA);
static TYPE_LIST_DATA: Type<'static> = Type::List(&TYPE_DATA);
static TYPE_LIST_PAIR_DATA_DATA: Type<'static> = Type::List(&TYPE_PAIR_DATA_DATA);

#[derive(Debug, PartialEq)]
pub enum Type<'a> {
    Bool,
    Integer,
    String,
    ByteString,
    Unit,
    List(&'a Type<'a>),
    Array(&'a Type<'a>),
    Pair(&'a Type<'a>, &'a Type<'a>),
    Data,
    Bls12_381G1Element,
    Bls12_381G2Element,
    Bls12_381MlResult,
    Value,
}

impl<'a> Type<'a> {
    pub fn integer(_arena: &'a Arena) -> &'a Type<'a> {
        &TYPE_INTEGER
    }

    pub fn bool(_arena: &'a Arena) -> &'a Type<'a> {
        &TYPE_BOOL
    }

    pub fn string(_arena: &'a Arena) -> &'a Type<'a> {
        &TYPE_STRING
    }

    pub fn byte_string(_arena: &'a Arena) -> &'a Type<'a> {
        &TYPE_BYTE_STRING
    }

    pub fn unit(_arena: &'a Arena) -> &'a Type<'a> {
        &TYPE_UNIT
    }

    pub fn data(_arena: &'a Arena) -> &'a Type<'a> {
        &TYPE_DATA
    }

    pub fn list(arena: &'a Arena, inner: &'a Type<'a>) -> &'a Type<'a> {
        if matches!(inner, Type::Data) {
            &TYPE_LIST_DATA
        } else if matches!(inner, Type::Pair(Type::Data, Type::Data)) {
            &TYPE_LIST_PAIR_DATA_DATA
        } else {
            arena.alloc(Type::List(inner))
        }
    }

    pub fn array(arena: &'a Arena, inner: &'a Type<'a>) -> &'a Type<'a> {
        arena.alloc(Type::Array(inner))
    }

    pub fn pair(arena: &'a Arena, fst: &'a Type<'a>, snd: &'a Type<'a>) -> &'a Type<'a> {
        if matches!((fst, snd), (Type::Data, Type::Data)) {
            &TYPE_PAIR_DATA_DATA
        } else {
            arena.alloc(Type::Pair(fst, snd))
        }
    }

    pub fn g1(_arena: &'a Arena) -> &'a Type<'a> {
        &TYPE_G1
    }

    pub fn g2(_arena: &'a Arena) -> &'a Type<'a> {
        &TYPE_G2
    }

    pub fn ml_result(_arena: &'a Arena) -> &'a Type<'a> {
        &TYPE_ML_RESULT
    }

    pub fn value(_arena: &'a Arena) -> &'a Type<'a> {
        &TYPE_VALUE
    }
}
