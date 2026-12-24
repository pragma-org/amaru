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

use amaru_kernel::{Block, ProtocolParameters};

use super::InvalidBlockDetails;

/// Check that the body size matches the header and does not exceed the protocol limit.
pub fn block_body_size_valid(block: &Block, protocol_params: &ProtocolParameters) -> Result<(), InvalidBlockDetails> {
    let announced_size = u64::from(block.header.body().block_body_size);
    let actual_size = block.body_len();

    if announced_size != actual_size {
        return Err(InvalidBlockDetails::BlockSizeMismatch { supplied: announced_size, actual: actual_size });
    }

    let max = u64::from(protocol_params.max_block_body_size);
    if actual_size > max {
        return Err(InvalidBlockDetails::BodySizeTooBig { supplied: actual_size, max });
    }

    Ok(())
}

#[cfg(test)]
#[cfg_attr(coverage_nightly, coverage(off))]
mod tests {
    use amaru_kernel::{Block, PREPROD_DEFAULT_PROTOCOL_PARAMETERS, ProtocolParameters, include_cbor};
    use test_case::test_case;

    use crate::rules::block::InvalidBlockDetails;

    macro_rules! fixture {
        ($number:literal) => {
            include_cbor!(concat!("blocks/preprod/", $number, "/valid.cbor"))
        };
        ($number:literal, $variant:literal) => {
            include_cbor!(concat!("blocks/preprod/", $number, "/", $variant, ".cbor"))
        };
    }

    #[test_case(fixture!("2667660"); "valid")]
    #[test_case(
        fixture!("2667660", "invalid_block_body_size")
        => matches Err(InvalidBlockDetails::BlockSizeMismatch {supplied, actual})
            if supplied == 0 && actual == 3411
        ; "block body size mismatch"
    )]
    fn test_block_size(block: Block) -> Result<(), InvalidBlockDetails> {
        super::block_body_size_valid(&block, &PREPROD_DEFAULT_PROTOCOL_PARAMETERS)
    }

    #[test_case(3411 => matches Ok(()); "at limit")]
    #[test_case(3410 => matches Err(InvalidBlockDetails::BodySizeTooBig { .. }); "one byte over limit")]
    fn test_block_size_limit(max_block_body_size: u32) -> Result<(), InvalidBlockDetails> {
        let params = ProtocolParameters { max_block_body_size, ..PREPROD_DEFAULT_PROTOCOL_PARAMETERS.clone() };
        super::block_body_size_valid(&fixture!("2667660"), &params)
    }
}
