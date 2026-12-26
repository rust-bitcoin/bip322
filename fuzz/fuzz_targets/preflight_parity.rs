#![no_main]

use bip322::preflight::{self, Check, PsbtShape, MAX_ENCODING_SIZE, MAX_WITNESS_ITEMS};
use bitcoin::consensus::Decodable;
use bitcoin::psbt::Psbt;
use bitcoin::{Transaction, Witness};
use libfuzzer_sys::fuzz_target;

/// A small witness item limit tested alongside `MAX_WITNESS_ITEMS` so the fuzzer
/// exercises `Check::OverLimit` boundaries on short inputs as well as large ones.
const SMALL_WITNESS_LIMIT: usize = 4;

fuzz_target!(|data: &[u8]| {
  fuzz_witness(data);
  fuzz_transaction(data);
  fuzz_psbt(data);
});

fn fuzz_witness(data: &[u8]) {
  let unbounded = preflight::witness(data);
  let bounded_small = preflight::witness_with_limit(data, Some(SMALL_WITNESS_LIMIT));
  let bounded_max = preflight::witness_with_limit(data, Some(MAX_WITNESS_ITEMS));

  if bounded_small == Check::Valid(()) {
    assert_eq!(bounded_max, Check::Valid(()));
  }
  if bounded_max == Check::Valid(()) {
    assert!(unbounded);
  }

  let mut reader = data;
  if let Ok(decoded) = Witness::consensus_decode_from_finite_reader(&mut reader) {
    assert!(
      unbounded,
      "unbounded preflight::witness rejected bytes decoded by rust-bitcoin (items={})",
      decoded.len()
    );

    for (limit, result) in [
      (SMALL_WITNESS_LIMIT, bounded_small),
      (MAX_WITNESS_ITEMS, bounded_max),
    ] {
      let expected = if decoded.len() > limit {
        Check::OverLimit
      } else {
        Check::Valid(())
      };
      assert_eq!(
        result,
        expected,
        "preflight::witness_with_limit mismatch (limit={limit}, items={})",
        decoded.len()
      );
    }
  }
}

fn fuzz_transaction(data: &[u8]) {
  let unbounded = preflight::transaction(data);
  let bounded_small = preflight::transaction_with_limit(data, Some(SMALL_WITNESS_LIMIT));
  let bounded_max = preflight::transaction_with_limit(data, Some(MAX_WITNESS_ITEMS));

  if bounded_small == Check::Valid(()) {
    assert_eq!(bounded_max, Check::Valid(()));
  }
  if bounded_max == Check::Valid(()) {
    assert!(unbounded);
  }

  let mut reader = data;
  if let Ok(decoded) = Transaction::consensus_decode_from_finite_reader(&mut reader) {
    assert!(
      unbounded,
      "unbounded preflight::transaction rejected bytes decoded by rust-bitcoin"
    );

    for (limit, result) in [
      (SMALL_WITNESS_LIMIT, bounded_small),
      (MAX_WITNESS_ITEMS, bounded_max),
    ] {
      let over_limit = decoded.input.iter().any(|txin| txin.witness.len() > limit);
      let expected = if over_limit {
        Check::OverLimit
      } else {
        Check::Valid(())
      };
      assert_eq!(
        result, expected,
        "preflight::transaction_with_limit mismatch (limit={limit})"
      );
    }
  }
}

fn fuzz_psbt(data: &[u8]) {
  let unbounded = preflight::psbt_with_limit(data, None);
  let bounded_small = preflight::psbt_with_limit(data, Some(SMALL_WITNESS_LIMIT));
  let bounded_max = preflight::psbt(data);

  if let Check::Valid(shape) = bounded_small {
    assert_eq!(bounded_max, Check::Valid(shape));
  }
  if let Check::Valid(shape) = bounded_max {
    assert_eq!(unbounded, Check::Valid(shape));
  }

  let mut reader = data;
  if let Ok(decoded) = Psbt::deserialize_from_reader(&mut reader) {
    if data.len() <= MAX_ENCODING_SIZE {
      let shape = PsbtShape {
        inputs: decoded.inputs.len(),
        outputs: decoded.outputs.len(),
      };
      assert_eq!(
        unbounded,
        Check::Valid(shape),
        "unbounded preflight::psbt_with_limit mismatch on decoded PSBT ({shape:?})"
      );

      for (limit, result) in [
        (SMALL_WITNESS_LIMIT, bounded_small),
        (MAX_WITNESS_ITEMS, bounded_max),
      ] {
        let over_limit = decoded.inputs.iter().any(|input| {
          input
            .final_script_witness
            .as_ref()
            .is_some_and(|w| w.len() > limit)
            || input
              .non_witness_utxo
              .as_ref()
              .is_some_and(|tx| tx.input.iter().any(|txin| txin.witness.len() > limit))
        });

        let expected = if over_limit {
          Check::OverLimit
        } else {
          Check::Valid(shape)
        };
        assert_eq!(
          result, expected,
          "preflight::psbt_with_limit mismatch (limit={limit}, {shape:?})"
        );
      }
    }
  }
}
