//! Bounds checks on attacker-supplied encodings, run before rust-bitcoin
//! decodes them.
//!
//! rust-bitcoin allocates from CompactSize counts and lengths before reading
//! the data they describe, so every count and length is first checked against
//! the bytes actually present. These checks never allocate. The unbounded
//! witness and transaction checks accept every encoding rust-bitcoin decodes,
//! reporting the same shape. The bounded preflights additionally report
//! witnesses with more items than a caller-supplied limit, leaving the caller
//! to decide whether that limit is a required rule or an upgradeable one.

use super::*;

/// PSBT key types whose values rust-bitcoin decodes into allocating types.
const PSBT_GLOBAL_UNSIGNED_TX: u8 = 0x00;
const PSBT_IN_NON_WITNESS_UTXO: u8 = 0x00;
const PSBT_IN_FINAL_SCRIPTWITNESS: u8 = 0x08;

/// The input and output counts of a PSBT's unsigned transaction, which are
/// also the numbers of input and output maps rust-bitcoin allocates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PsbtShape {
  pub inputs: usize,
  pub outputs: usize,
}

/// Structural scan summary of a PSBT, produced without allocating.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PsbtScan {
  pub shape: PsbtShape,
  pub pairs: usize,
  pub max_witness_items: usize,
  pub total_witness_items: usize,
  pub trailing_bytes: bool,
}

/// The result of a preflight check.
#[cfg(any(test, feature = "fuzzing"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Check<T> {
  /// The value is structurally valid.
  Valid(T),
  /// The value is structurally malformed.
  Malformed,
  /// The value is structurally valid but exceeds the witness item limit.
  OverLimit,
}

/// Checks a consensus-encoded witness.
pub fn witness(bytes: &[u8]) -> bool {
  Cursor::new(bytes).witness().is_some()
}

/// Checks a consensus-encoded witness with at most `max_items` items when
/// `max_items` is set. Structural validation always runs to completion before
/// reporting [`Check::OverLimit`], so malformed witnesses always return
/// [`Check::Malformed`].
#[cfg(any(test, feature = "fuzzing"))]
pub fn witness_with_limit(bytes: &[u8], max_items: Option<usize>) -> Check<()> {
  match Cursor::new(bytes).witness() {
    None => Check::Malformed,
    Some(count) if max_items.is_some_and(|limit| count > limit) => Check::OverLimit,
    Some(_) => Check::Valid(()),
  }
}

/// Checks a consensus-encoded transaction.
pub fn transaction(bytes: &[u8]) -> bool {
  Cursor::new(bytes).transaction().is_some()
}

/// Checks a consensus-encoded transaction with at most `max_items` items per
/// witness when `max_items` is set. Structural validation always runs to
/// completion before reporting [`Check::OverLimit`].
#[cfg(any(test, feature = "fuzzing"))]
pub fn transaction_with_limit(bytes: &[u8], max_items: Option<usize>) -> Check<()> {
  match Cursor::new(bytes).transaction() {
    None => Check::Malformed,
    Some(tx) if max_items.is_some_and(|limit| tx.max_witness_items > limit) => Check::OverLimit,
    Some(_) => Check::Valid(()),
  }
}

/// Whether `bytes` is an exact (no trailing bytes) consensus encoding of a
/// transaction with at least one input and one output. Never allocates.
pub(crate) fn is_exact_non_empty_transaction(bytes: &[u8]) -> bool {
  let mut cursor = Cursor::new(bytes);
  matches!(
    cursor.transaction(),
    Some(tx) if tx.inputs > 0 && tx.outputs > 0 && cursor.remaining() == 0
  )
}

/// Whether `bytes` is an exact (no trailing bytes) consensus encoding of a
/// witness. Never allocates.
pub(crate) fn is_exact_witness(bytes: &[u8]) -> bool {
  let mut cursor = Cursor::new(bytes);
  cursor.witness().is_some() && cursor.remaining() == 0
}

/// Checks a PSBT and returns the shape of its unsigned transaction. Witness
/// item counts are bounded to [`MAX_WITNESS_ITEMS`]; `OverLimit` reports a PSBT
/// whose final witness or previous transaction exceeds the limit while remaining
/// structurally valid.
#[cfg(any(test, feature = "fuzzing"))]
pub fn psbt(bytes: &[u8]) -> Check<PsbtShape> {
  psbt_with_limit(bytes, Some(MAX_WITNESS_ITEMS))
}

/// Checks a PSBT with at most `max_items` items per witness when `max_items`
/// is set. Structural validation always runs to completion before reporting
/// [`Check::OverLimit`].
#[cfg(any(test, feature = "fuzzing"))]
pub fn psbt_with_limit(bytes: &[u8], max_items: Option<usize>) -> Check<PsbtShape> {
  match psbt_scan(bytes) {
    None => Check::Malformed,
    Some(scan) if max_items.is_some_and(|limit| scan.max_witness_items > limit) => Check::OverLimit,
    Some(scan) => Check::Valid(scan.shape),
  }
}

/// Returns `(pairs, trailing_bytes)` for a structurally valid PSBT, or `None`
/// if malformed.
#[cfg(feature = "fuzzing")]
pub fn psbt_pair_count(bytes: &[u8]) -> Option<(usize, bool)> {
  psbt_scan(bytes).map(|scan| (scan.pairs, scan.trailing_bytes))
}

/// Scans a PSBT structurally without allocating, returning its shape, total
/// key-value pair count, witness item statistics, and whether trailing bytes
/// follow the output maps.
pub(crate) fn psbt_scan(bytes: &[u8]) -> Option<PsbtScan> {
  let mut cursor = Cursor::new(bytes);
  if cursor.take(5)? != b"psbt\xff" {
    return None;
  }

  let mut pairs: usize = 0;
  let mut max_witness_items: usize = 0;
  let mut total_witness_items: usize = 0;

  let mut shape = None;
  while let Some(pair) = cursor.pair()? {
    pairs = pairs.saturating_add(1);
    if pair.key_type == PSBT_GLOBAL_UNSIGNED_TX && pair.key_data.is_empty() {
      // rust-bitcoin rejects a second unsigned transaction.
      if shape.is_some() {
        return None;
      }
      let mut unsigned_tx = Cursor::new(pair.value);
      shape = Some(unsigned_tx.unsigned_transaction()?);
      if unsigned_tx.remaining() != 0 {
        return None;
      }
    }
  }
  let shape = shape?;

  for _ in 0..shape.inputs {
    let mut seen_non_witness = false;
    let mut seen_final_witness = false;
    while let Some(pair) = cursor.pair()? {
      pairs = pairs.saturating_add(1);
      if !pair.key_data.is_empty() {
        continue;
      }
      match pair.key_type {
        PSBT_IN_NON_WITNESS_UTXO => {
          if seen_non_witness || pair.value.len() > MAX_ENCODING_SIZE {
            return None;
          }
          seen_non_witness = true;
          let mut value = Cursor::new(pair.value);
          let tx = value.transaction()?;
          if value.remaining() != 0 {
            return None;
          }
          max_witness_items = max_witness_items.max(tx.max_witness_items);
          total_witness_items = total_witness_items.saturating_add(tx.total_witness_items);
        }
        PSBT_IN_FINAL_SCRIPTWITNESS => {
          if seen_final_witness || pair.value.len() > MAX_ENCODING_SIZE {
            return None;
          }
          seen_final_witness = true;
          let mut value = Cursor::new(pair.value);
          let count = value.witness()?;
          if value.remaining() != 0 {
            return None;
          }
          max_witness_items = max_witness_items.max(count);
          total_witness_items = total_witness_items.saturating_add(count);
        }
        _ => {}
      }
    }
  }

  for _ in 0..shape.outputs {
    while cursor.pair()?.is_some() {
      pairs = pairs.saturating_add(1);
    }
  }

  Some(PsbtScan {
    shape,
    pairs,
    max_witness_items,
    total_witness_items,
    trailing_bytes: cursor.remaining() != 0,
  })
}

struct TxScan {
  inputs: u64,
  outputs: u64,
  max_witness_items: usize,
  total_witness_items: usize,
}

/// A key-value pair of a PSBT map.
struct Pair<'a> {
  key_type: u8,
  key_data: &'a [u8],
  value: &'a [u8],
}

/// A reader that checks every count and length against the bytes left
/// before skipping over them.
struct Cursor<'a> {
  bytes: &'a [u8],
  position: usize,
}

impl<'a> Cursor<'a> {
  fn new(bytes: &'a [u8]) -> Self {
    Self { bytes, position: 0 }
  }

  fn remaining(&self) -> usize {
    self.bytes.len() - self.position
  }

  fn take(&mut self, length: u64) -> Option<&'a [u8]> {
    let end = self.position.checked_add(usize::try_from(length).ok()?)?;
    let bytes = self.bytes.get(self.position..end)?;
    self.position = end;
    Some(bytes)
  }

  fn skip(&mut self, length: u64) -> Option<()> {
    self.take(length).map(drop)
  }

  /// A CompactSize, which rust-bitcoin requires to be minimally encoded.
  fn compact_size(&mut self) -> Option<u64> {
    let (value, minimum) = match *self.take(1)?.first()? {
      0xfd => (
        u64::from(u16::from_le_bytes(self.take(2)?.try_into().ok()?)),
        0xfd,
      ),
      0xfe => (
        u64::from(u32::from_le_bytes(self.take(4)?.try_into().ok()?)),
        0x1_0000,
      ),
      0xff => (
        u64::from_le_bytes(self.take(8)?.try_into().ok()?),
        0x1_0000_0000,
      ),
      value => return Some(u64::from(value)),
    };
    (value >= minimum).then_some(value)
  }

  /// A count of items each at least `size` bytes long, which the remaining
  /// bytes must be able to hold.
  fn count(&mut self, size: u64) -> Option<u64> {
    let count = self.compact_size()?;
    count
      .checked_mul(size)
      .filter(|min| *min <= self.remaining() as u64)
      .map(|_| count)
  }

  fn witness(&mut self) -> Option<usize> {
    // Every item needs at least its length prefix.
    let count = self.count(1)?;
    for _ in 0..count {
      let length = self.compact_size()?;
      self.skip(length)?;
    }
    usize::try_from(count).ok()
  }

  fn inputs(&mut self) -> Option<u64> {
    // An input needs at least its 36-byte outpoint, a script length, and its
    // 4-byte sequence.
    let count = self.count(41)?;
    for _ in 0..count {
      self.skip(36)?;
      let length = self.compact_size()?;
      self.skip(length)?;
      self.skip(4)?;
    }
    Some(count)
  }

  fn outputs(&mut self) -> Option<u64> {
    // An output needs at least its 8-byte value and a script length.
    let count = self.count(9)?;
    for _ in 0..count {
      self.skip(8)?;
      let length = self.compact_size()?;
      self.skip(length)?;
    }
    Some(count)
  }

  /// A transaction, which rust-bitcoin reads in the BIP-144 witness
  /// serialization when the input count is zero.
  fn transaction(&mut self) -> Option<TxScan> {
    self.skip(4)?;
    let first_inputs = self.inputs()?;
    let mut max_witness_items: usize = 0;
    let mut total_witness_items: usize = 0;
    let (inputs, outputs) = if first_inputs == 0 {
      if self.take(1)? != [1] {
        return None;
      }
      let inputs = self.inputs()?;
      let outputs = self.outputs()?;
      for _ in 0..inputs {
        let count = self.witness()?;
        max_witness_items = max_witness_items.max(count);
        total_witness_items = total_witness_items.saturating_add(count);
      }
      (inputs, outputs)
    } else {
      let outputs = self.outputs()?;
      (first_inputs, outputs)
    };
    self.skip(4)?;
    Some(TxScan {
      inputs,
      outputs,
      max_witness_items,
      total_witness_items,
    })
  }

  /// A PSBT's unsigned transaction, which rust-bitcoin reads without the
  /// witness serialization, so zero inputs are just zero inputs.
  fn unsigned_transaction(&mut self) -> Option<PsbtShape> {
    self.skip(4)?;
    let inputs = self.inputs()?;
    let outputs = self.outputs()?;
    self.skip(4)?;
    Some(PsbtShape {
      inputs: usize::try_from(inputs).ok()?,
      outputs: usize::try_from(outputs).ok()?,
    })
  }

  /// The next pair of a map, or `None` at its separator.
  fn pair(&mut self) -> Option<Option<Pair<'a>>> {
    let key_length = self.compact_size()?;
    let Some((&key_type, key_data)) = self.take(key_length)?.split_first() else {
      return Some(None);
    };
    let value_length = self.compact_size()?;
    let value = self.take(value_length)?;
    Some(Some(Pair {
      key_type,
      key_data,
      value,
    }))
  }
}
