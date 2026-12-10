// Copyright 2026 PRAGMA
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

#[cfg(test)]
mod tests {
    use amaru_kernel::{
        EraName, Hasher, MempoolTransaction, MempoolTransactionId, TransactionId, cbor, from_cbor_no_leftovers_with,
        to_cbor,
    };

    use crate::tx_submission::Message;

    #[test]
    fn a_mary_transaction_id_can_be_decoded() {
        let message = Message::RequestTxs(vec![mary_id()]);
        let bytes = to_cbor(&message);
        let decoded: Message = from_cbor_no_leftovers_with(&bytes, &mut ()).expect("decode a Mary transaction request");
        assert_eq!(decoded, message);
    }

    #[test]
    fn a_mary_transaction_can_be_decoded() {
        let bytes = mary_message();
        let decoded: Message =
            from_cbor_no_leftovers_with(&bytes, &mut ()).expect("decode a signed Mary transaction body");
        let Message::ReplyTxs(txs) = decoded else { panic!("expected ReplyTxs") };

        assert_eq!(txs[0].tx_id(), mary_id().id);
        assert_eq!(txs[0].era(), EraName::Mary);
        assert_eq!(txs[0].as_ref(), mary_transaction().as_slice());
    }

    #[test]
    fn a_mary_transaction_is_relayed_as_a_conway_transaction() {
        let Message::ReplyTxs(txs) = from_cbor_no_leftovers_with(&mary_message(), &mut ()).unwrap() else {
            panic!("expected ReplyTxs")
        };
        let txs: Vec<_> = txs.into_iter().map(|tx| tx.translate_to(EraName::Conway).unwrap()).collect();

        // The identity and the bytes of the body and the witnesses are the ones of the Mary transaction.
        assert_eq!(txs[0].tx_id(), mary_id().id);
        assert_eq!(txs[0].era(), EraName::Conway);
        assert_eq!(txs[0].as_ref(), conway_form(&mary_transaction()).as_slice());

        // The relayed message is a Conway message, which a Conway decoder reads.
        let relayed = to_cbor(&Message::ReplyTxs(txs));
        let conway_header = [0x82, EraName::Conway.header_variant(), 0xd8, 0x18];
        assert!(relayed.windows(conway_header.len()).any(|window| window == conway_header), "a Conway tag is expected");
        let Message::ReplyTxs(again) = from_cbor_no_leftovers_with(&relayed, &mut ()).unwrap() else {
            panic!("expected ReplyTxs")
        };
        assert_eq!(again[0].tx_id(), mary_id().id);
    }

    #[test]
    fn a_mary_transaction_in_an_indefinite_array_can_be_decoded() {
        let tx = with_indefinite_outer_array(&mary_transaction());
        let mut decoded = decode_reply_txs(EraName::Mary, &tx).expect("decode an indefinite Mary transaction");

        assert_eq!(decoded[0].tx_id(), mary_id().id);
        assert_eq!(decoded[0].as_ref(), tx.as_slice());
        assert_eq!(
            decoded.remove(0).translate_to(EraName::Conway).unwrap().as_ref(),
            conway_form(&mary_transaction()).as_slice(),
            "an indefinite array is translated to a definite one"
        );
    }

    #[test]
    fn a_conway_transaction_in_an_indefinite_array_can_be_decoded() {
        let tx = with_indefinite_outer_array(&conway_transaction());
        let decoded = decode_reply_txs(EraName::Conway, &tx).expect("decode an indefinite Conway transaction");

        assert_eq!(decoded[0].as_ref(), tx.as_slice());
    }

    #[test]
    fn a_conway_transaction_can_be_decoded() {
        let tx = conway_form(&mary_transaction());
        let decoded = decode_reply_txs(EraName::Conway, &tx).expect("decode a Conway transaction");

        assert_eq!(decoded[0].tx_id(), mary_id().id);
    }

    #[test]
    fn a_conway_transaction_id_announcement_decodes_ok() {
        let id = MempoolTransactionId { era: EraName::Conway, ..mary_id() };
        let message = Message::ReplyTxIds(vec![(id, mary_transaction().len() as u32)]);
        let bytes = to_cbor(&message);
        let decoded: Message =
            from_cbor_no_leftovers_with(&bytes, &mut ()).expect("decode a Conway transaction announcement");
        assert_eq!(decoded, message);
    }

    #[test]
    fn a_transaction_is_never_translated_to_an_earlier_era() {
        let tx = decode_reply_txs(EraName::Conway, &conway_form(&mary_transaction())).unwrap().remove(0);

        assert!(tx.clone().translate_to(EraName::Babbage).is_err());
        assert_eq!(tx.clone().translate_to(EraName::Conway).unwrap(), tx);
    }

    #[test]
    fn a_transaction_translated_to_alonzo_or_later_has_a_validity_flag() {
        for era in [EraName::Alonzo, EraName::Babbage, EraName::Conway] {
            let tx = decode_reply_txs(EraName::Mary, &mary_transaction()).unwrap().remove(0);
            let translated = tx.translate_to(era).unwrap();

            assert_eq!(translated.era(), era);
            assert_eq!(translated.as_ref(), conway_form(&mary_transaction()).as_slice());
        }
    }

    #[test]
    fn a_mempool_transaction_with_trailing_bytes_is_refused() {
        for tx in [mary_transaction(), conway_form(&mary_transaction())] {
            let with_trailing_bytes = [tx.as_slice(), &[0x00]].concat();

            assert!(MempoolTransaction::from_untagged_bytes(&tx, EraName::Conway).is_ok());
            assert!(MempoolTransaction::from_untagged_bytes(&with_trailing_bytes, EraName::Conway).is_err());
        }
    }

    #[test]
    fn a_transaction_without_validity_flag_is_refused_from_alonzo_on() {
        for era in [EraName::Alonzo, EraName::Babbage, EraName::Conway] {
            assert!(decode_reply_txs(era, &mary_transaction()).is_err(), "{era} needs `is_valid`");
        }
    }

    #[test]
    fn a_transaction_with_validity_flag_is_refused_before_alonzo() {
        for era in [EraName::Shelley, EraName::Allegra, EraName::Mary] {
            assert!(decode_reply_txs(era, &conway_form(&mary_transaction())).is_err(), "{era} has no `is_valid`");
        }
    }

    // HELPERS

    // A signed Mary transaction made with `cardano-cli`, with a disposable key and a nonexistent input.
    // It has the Mary form `[body, witnesses, auxiliary_data]`, without `is_valid`.
    // Its outer array has a definite encoding
    const MARY_TRANSACTION_HEX: &str = "83a30081825820000000000000000000000000000000000000000000000000000000000000000000018182581d60e6cb93215a05dec050a38c597e598218d239a73bdf50da45064e51a51a001e8480021a00030d40a10081825820ee35c492d308277f853da8fc6fdeae49a30badab393e7b6c07d59e945473b38858408ab0adad26148441b1020a6a33981f8f244a30bcfbd0db63414f774b8bef4503a5e970fc829539440b1769f19490e60bfd41de67cd35ccca01c357bc3d93770cf6";

    fn mary_transaction() -> Vec<u8> {
        hex::decode(MARY_TRANSACTION_HEX).expect("valid signed Mary fixture")
    }

    fn mary_message() -> Vec<u8> {
        reply_txs_message(EraName::Mary, &mary_transaction())
    }

    /// Conway transaction with a is_valid flag.
    /// Its outer array has a definite encoding.
    fn conway_transaction() -> Vec<u8> {
        conway_form(&mary_transaction())
    }

    /// Encode a `ReplyTxs` message with one transaction tagged with the given era.
    fn reply_txs_message(era: EraName, tx: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut encoder = cbor::Encoder::new(&mut bytes);
        encoder.array(2).unwrap().u8(3).unwrap().array(1).unwrap();
        encoder
            .array(2)
            .unwrap()
            .u8(era.header_variant())
            .unwrap()
            .tag(cbor::IanaTag::Cbor)
            .unwrap()
            .bytes(tx)
            .unwrap();
        bytes
    }

    fn decode_reply_txs(era: EraName, tx: &[u8]) -> Result<Vec<MempoolTransaction>, cbor::decode::Error> {
        let message: Message = from_cbor_no_leftovers_with(&reply_txs_message(era, tx), &mut ())?;
        let Message::ReplyTxs(txs) = message else { panic!("expected ReplyTxs") };
        Ok(txs)
    }

    /// Re-write the outer array of a transaction with an indefinite length.
    fn with_indefinite_outer_array(tx: &[u8]) -> Vec<u8> {
        [&[0x9f][..], &tx[1..], &[0xff]].concat()
    }

    /// Turn the Mary form `[body, witnesses, auxiliary_data]` into `[body, witnesses, true, auxiliary_data]`.
    fn conway_form(tx: &[u8]) -> Vec<u8> {
        let mut decoder = cbor::Decoder::new(tx);
        decoder.array().unwrap();
        decoder.skip().unwrap();
        decoder.skip().unwrap();
        let witnesses_end = decoder.position();
        [&[0x84][..], &tx[1..witnesses_end], &[0xf5], &tx[witnesses_end..]].concat()
    }

    fn mary_id() -> MempoolTransactionId {
        let tx = mary_transaction();
        let mut decoder = cbor::Decoder::new(&tx);
        assert_eq!(decoder.array().unwrap(), Some(3));
        let body_start = decoder.position();
        decoder.skip().unwrap();
        let id = TransactionId::new(Hasher::<256>::hash(&tx[body_start..decoder.position()]));
        MempoolTransactionId { era: EraName::Mary, id }
    }
}
