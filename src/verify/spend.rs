use {
  super::*,
  bitcoin::{taproot::TAPROOT_ANNEX_PREFIX, PubkeyHash, WPubkeyHash, WitnessVersion},
};

/// Stack elements of the script-number opcodes `OP_1NEGATE` and `OP_1` to
/// `OP_16`, so a scriptSig's stack can borrow them like its data pushes.
static SCRIPT_NUMBERS: [[u8; 1]; 17] = [
  [0x81],
  [1],
  [2],
  [3],
  [4],
  [5],
  [6],
  [7],
  [8],
  [9],
  [10],
  [11],
  [12],
  [13],
  [14],
  [15],
  [16],
];

/// An input of `to_sign`, parsed against the output it spends.
///
/// Only [`Spend::parse`] builds one, and it enforces the structural consensus
/// rules of the output type. Every script and key hash a `Spend` holds is
/// either taken from the spent scriptPubKey or checked against it.
pub(crate) struct Spend<'a> {
  to_sign: &'a Transaction,
  input_index: usize,
  prevouts: &'a [TxOut],
  kind: SpendKind<'a>,
}

pub(crate) enum SpendKind<'a> {
  /// P2PKH, with the key hash from the spent scriptPubKey.
  P2pkh(PubkeyHash),
  /// Bare P2SH: the committed redeem script, and the scriptSig's stack below
  /// it.
  P2sh {
    redeem: CommittedScript<'a>,
    pushes: Vec<&'a [u8]>,
  },
  /// P2WPKH, native or nested. The key hash comes from the spent scriptPubKey
  /// or a committed redeem script.
  P2wpkh(WPubkeyHash),
  /// P2WSH, native or nested.
  P2wsh(CommittedScript<'a>),
  /// P2TR, with the output key from the spent scriptPubKey.
  P2tr {
    output_key: BoundXOnlyKey,
    annex: Option<&'a [u8]>,
    path: TaprootPath<'a>,
  },
  /// A witness program reserved for upgrades.
  UnknownWitness,
  /// Any other scriptPubKey, which only the interpreter can evaluate.
  Bare,
}

pub(crate) enum TaprootPath<'a> {
  Key { signature: &'a [u8] },
  Script(TapLeaf<'a>),
}

impl<'a> Spend<'a> {
  /// Parses input `input_index` of `to_sign` against `prevouts[input_index]`.
  pub(crate) fn parse(
    to_sign: &'a Transaction,
    prevouts: &'a [TxOut],
    input_index: usize,
  ) -> Result<Self> {
    let (Some(txin), Some(prevout)) = (to_sign.input.get(input_index), prevouts.get(input_index))
    else {
      return Err(Error::ToSignInvalid);
    };
    let script_pubkey = prevout.script_pubkey.as_script();

    check_script(&txin.script_sig)?;
    check_script(script_pubkey)?;

    let kind = if let Some(version) = script_pubkey.witness_version() {
      if !txin.script_sig.is_empty() {
        return Err(Error::ToSignInvalid);
      }
      witness_kind(&txin.witness, version, script_pubkey, false)?
    } else if script_pubkey.is_p2sh() {
      p2sh_kind(txin, script_pubkey)?
    } else if !txin.witness.is_empty() {
      return Err(Error::InvalidWitness);
    } else if script_pubkey.is_p2pkh() {
      SpendKind::P2pkh(
        PubkeyHash::from_slice(&script_pubkey.as_bytes()[3..23])
          .map_err(|_| Error::ToSignInvalid)?,
      )
    } else {
      SpendKind::Bare
    };

    Ok(Self {
      to_sign,
      input_index,
      prevouts,
      kind,
    })
  }

  pub(crate) fn to_sign(&self) -> &'a Transaction {
    self.to_sign
  }

  pub(crate) fn input_index(&self) -> usize {
    self.input_index
  }

  /// The previous outputs of every input of `to_sign`.
  pub(crate) fn prevouts(&self) -> &'a [TxOut] {
    self.prevouts
  }

  pub(crate) fn txin(&self) -> &'a TxIn {
    &self.to_sign.input[self.input_index]
  }

  /// The previous output this input spends.
  pub(crate) fn prevout(&self) -> &'a TxOut {
    &self.prevouts[self.input_index]
  }

  pub(crate) fn kind(&self) -> &SpendKind<'a> {
    &self.kind
  }

  /// Whether this is a segwit spend, for which BIP-174 accepts a
  /// `witness_utxo` without the previous transaction.
  pub(crate) fn is_witness(&self) -> bool {
    matches!(
      self.kind,
      SpendKind::P2wpkh(_)
        | SpendKind::P2wsh(_)
        | SpendKind::P2tr { .. }
        | SpendKind::UnknownWitness
    )
  }

  /// The initial stack of a Taproot script-path spend: the witness without
  /// the leaf script, control block and annex.
  pub(crate) fn taproot_stack(&self) -> std::iter::Take<bitcoin::witness::Iter<'a>> {
    let stack_len = match &self.kind {
      SpendKind::P2tr {
        path: TaprootPath::Script(leaf),
        ..
      } => leaf.stack_len(),
      _ => 0,
    };
    self.txin().witness.iter().take(stack_len)
  }

  /// Whether this input executes a script containing OP_CODESEPARATOR.
  pub(crate) fn spends_codeseparator(&self) -> bool {
    [
      Some(self.txin().script_sig.as_script()),
      Some(self.prevout().script_pubkey.as_script()),
      self.inner_script(),
    ]
    .into_iter()
    .flatten()
    .any(contains_codeseparator)
  }

  /// Miniscript rejects zero-valued timelocks during decoding, so these exact
  /// naked scripts would otherwise be classified as inconclusive. Under
  /// Bitcoin consensus they execute to a false zero and fail, so reject them as
  /// known-invalid rather than leaving them unverifiable.
  pub(crate) fn has_naked_zero_timelock(&self) -> bool {
    [
      Some(self.prevout().script_pubkey.as_script()),
      self.inner_script(),
    ]
    .into_iter()
    .flatten()
    .any(is_naked_zero_timelock)
  }

  /// The signature operation cost of this input's P2SH redeem script or
  /// witness v0 program, per BIP-141 (`GetTransactionSigOpCost`).
  pub(crate) fn input_sigops_cost(&self) -> usize {
    match &self.kind {
      SpendKind::P2sh { redeem, .. } => {
        script_sigops(redeem.script(), true).saturating_mul(WITNESS_SCALE_FACTOR)
      }
      SpendKind::P2wpkh(_) => 1,
      SpendKind::P2wsh(witness_script) => script_sigops(witness_script.script(), true),
      SpendKind::P2pkh(_)
      | SpendKind::P2tr { .. }
      | SpendKind::UnknownWitness
      | SpendKind::Bare => 0,
    }
  }

  /// Estimated legacy sighash count for a dedicated legacy template spend
  /// (`P2pkh` or `P2sh` multisig). Returns `0` for SegWit and non-template
  /// spends so uncommitted tapscripts never affect the pre-loop template cap.
  pub(crate) fn legacy_template_sighashes(&self) -> usize {
    match &self.kind {
      SpendKind::P2pkh(_) => 1,
      SpendKind::P2sh { redeem, .. } if redeem.multisig().is_some() => 1,
      _ => 0,
    }
  }

  /// Estimated signature-checking operations the miniscript fallback
  /// interpreter would execute for this non-template spend. Called only after
  /// static checks and Taproot leaf commitment have succeeded.
  pub(crate) fn interpreter_sigops(&self) -> usize {
    match &self.kind {
      SpendKind::P2sh { redeem, .. } => script_sigops(redeem.script(), true).max(1),
      SpendKind::Bare => script_sigops(&self.prevout().script_pubkey, true).max(1),
      SpendKind::P2wsh(witness_script) => script_sigops(witness_script.script(), true).max(1),
      SpendKind::P2tr {
        path: TaprootPath::Script(leaf),
        ..
      } => leaf
        .claimed_tapscript()
        .map_or(1, |script| tapscript_sigops(script).max(1)),
      SpendKind::P2pkh(_)
      | SpendKind::P2wpkh(_)
      | SpendKind::P2tr { .. }
      | SpendKind::UnknownWitness => 0,
    }
  }

  /// Byte length of the script the miniscript interpreter would parse for this
  /// input (the redeem/witness/tapscript when present, otherwise `scriptPubKey`).
  pub(crate) fn interpreter_script_len(&self) -> usize {
    self
      .inner_script()
      .map_or_else(|| self.prevout().script_pubkey.len(), Script::len)
  }

  /// The script this input executes after its scriptPubKey: the committed
  /// redeem or witness script, or the tapscript a script-path witness claims.
  /// The tapscript is not committed to yet, so this may only feed
  /// required-rule scans, which can reject a proof but never accept one.
  fn inner_script(&self) -> Option<&'a Script> {
    match &self.kind {
      SpendKind::P2sh { redeem, .. } => Some(redeem.script()),
      SpendKind::P2wsh(witness_script) => Some(witness_script.script()),
      SpendKind::P2tr {
        path: TaprootPath::Script(leaf),
        ..
      } => leaf.claimed_tapscript(),
      _ => None,
    }
  }
}

/// Classifies a witness program, native or nested in P2SH, and enforces the
/// structural rules of its witness.
fn witness_kind<'a>(
  witness: &'a Witness,
  version: WitnessVersion,
  script: &'a Script,
  nested: bool,
) -> Result<SpendKind<'a>> {
  let program = &script.as_bytes()[2..];
  match (nested, version, program.len()) {
    (_, WitnessVersion::V0, 20) => {
      if witness.is_empty() {
        return Err(Error::WitnessEmpty);
      }
      if witness.len() != 2 {
        return Err(Error::InvalidWitness);
      }
      check_witness_stack(witness.iter())?;

      Ok(SpendKind::P2wpkh(
        WPubkeyHash::from_slice(program).map_err(|_| Error::ToSignInvalid)?,
      ))
    }
    (_, WitnessVersion::V0, 32) => {
      let witness_script = witness
        .last()
        .map(Script::from_bytes)
        .ok_or(Error::InvalidWitness)?;
      let witness_script =
        CommittedScript::p2wsh(program, witness_script).ok_or(Error::ToSignInvalid)?;
      check_witness_stack(witness.iter().take(witness.len() - 1))?;
      check_script(witness_script.script())?;

      Ok(SpendKind::P2wsh(witness_script))
    }
    (_, WitnessVersion::V0, _) => Err(Error::ToSignInvalid),
    (false, WitnessVersion::V1, 32) => taproot_kind(witness, script),
    _ => Ok(SpendKind::UnknownWitness),
  }
}

/// Splits a Taproot witness into its annex and spending path.
fn taproot_kind<'a>(witness: &'a Witness, script_pubkey: &Script) -> Result<SpendKind<'a>> {
  use bitcoin::taproot::ControlBlock;

  let output_key = BoundXOnlyKey::p2tr(script_pubkey)?;

  let annex = witness
    .last()
    .filter(|last| witness.len() >= 2 && last.first() == Some(&TAPROOT_ANNEX_PREFIX));
  let spend_len = witness.len() - usize::from(annex.is_some());

  let path = match spend_len {
    0 => return Err(Error::WitnessEmpty),
    1 => TaprootPath::Key {
      signature: witness.nth(0).ok_or(Error::WitnessEmpty)?,
    },
    _ => {
      let script = witness
        .nth(spend_len - 2)
        .map(Script::from_bytes)
        .ok_or(Error::InvalidWitness)?;
      let control = witness
        .nth(spend_len - 1)
        .and_then(|control| ControlBlock::decode(control).ok())
        .ok_or(Error::InvalidWitness)?;
      TaprootPath::Script(TapLeaf::new(control, script, spend_len - 2))
    }
  };

  Ok(SpendKind::P2tr {
    output_key,
    annex,
    path,
  })
}

/// Classifies a P2SH spend from its scriptSig, the last push of which is the
/// redeem script.
fn p2sh_kind<'a>(txin: &'a TxIn, script_pubkey: &Script) -> Result<SpendKind<'a>> {
  let mut pushes = Vec::new();
  let mut push_only = true;
  let mut ends_with_data = false;
  for instruction in txin.script_sig.instructions_minimal() {
    match instruction.map_err(|_| Error::InvalidWitness)? {
      Instruction::PushBytes(bytes) => {
        pushes.push(bytes.as_bytes());
        ends_with_data = true;
      }
      Instruction::Op(opcode) => {
        match opcode.to_u8() {
          0x4f => pushes.push(&SCRIPT_NUMBERS[0][..]),
          number @ 0x51..=0x60 => pushes.push(&SCRIPT_NUMBERS[usize::from(number - 0x50)][..]),
          _ => push_only = false,
        }
        ends_with_data = false;
      }
    }

    if pushes.len() > MAX_STACK_SIZE {
      return Err(Error::InvalidWitness);
    }
  }

  let redeem_script = if ends_with_data {
    pushes.pop().map(Script::from_bytes)
  } else {
    None
  };

  if let Some((redeem_script, version)) =
    redeem_script.and_then(|redeem| Some((redeem, redeem.witness_version()?)))
  {
    // Nested segwit: the scriptSig must be exactly the push of the program.
    let redeem_script =
      CommittedScript::p2sh(script_pubkey, redeem_script).ok_or(Error::ToSignInvalid)?;
    if txin.script_sig != push_only_script(redeem_script.script()) {
      return Err(Error::ToSignInvalid);
    }
    return witness_kind(&txin.witness, version, redeem_script.script(), true);
  }

  if !txin.witness.is_empty() {
    return Err(Error::InvalidWitness);
  }
  let redeem_script = redeem_script.ok_or(Error::InvalidWitness)?;
  if !push_only
    || redeem_script.len() > MAX_SCRIPT_ELEMENT_SIZE
    || pushes
      .iter()
      .any(|push| push.len() > MAX_SCRIPT_ELEMENT_SIZE)
  {
    return Err(Error::InvalidWitness);
  }
  let redeem = CommittedScript::p2sh(script_pubkey, redeem_script).ok_or(Error::ToSignInvalid)?;
  check_script(redeem.script())?;

  Ok(SpendKind::P2sh { redeem, pushes })
}

/// Whether a push instruction at `offset` in `script_bytes` uses a minimal
/// encoding per Bitcoin Core's `CheckMinimalPush` (`SCRIPT_VERIFY_MINIMALDATA`).
///
/// `OP_PUSHDATA4` (`0x4e`) requires `data.len() > 0xffff` to be minimal, which
/// always exceeds `MAX_SCRIPT_ELEMENT_SIZE` (520 bytes), so an unconditionally
/// executed `OP_PUSHDATA4` is never consensus-valid.
fn is_minimal_push(opcode_byte: u8, data: &[u8]) -> bool {
  match opcode_byte {
    0x01 => !matches!(data, [0x81 | 1..=16]),
    0x4c => data.len() >= 76,
    0x4d => data.len() > 0xff,
    0x4e => false,
    _ => true,
  }
}

/// Checks static script syntax: every push must be decodable, any push outside
/// `OP_IF`/`OP_NOTIF`...`OP_ENDIF` (i.e. unconditionally executed) must obey
/// `MINIMALDATA`, and when `max_ops` is `Some(limit)`, at most `limit`
/// non-push opcodes may appear. Non-minimal pushes inside conditional branches
/// are allowed here so unexecuted branches remain consensus-valid.
fn check_script_instructions(script: &Script, max_ops: Option<usize>) -> Result<()> {
  let bytes = script.as_bytes();
  let mut non_push_opcodes = 0;
  let mut if_depth: usize = 0;
  for instruction in script.instruction_indices() {
    match instruction {
      Ok((offset, Instruction::PushBytes(push))) => {
        if if_depth == 0 && !is_minimal_push(bytes[offset], push.as_bytes()) {
          return Err(Error::InvalidWitness);
        }
      }
      Ok((_, Instruction::Op(opcode))) => {
        match opcode {
          opcodes::all::OP_IF | opcodes::all::OP_NOTIF => {
            if_depth = if_depth.saturating_add(1);
          }
          opcodes::all::OP_ENDIF => {
            if_depth = if_depth.saturating_sub(1);
          }
          _ => {}
        }
        if let Some(limit) = max_ops {
          if opcode.to_u8() > opcodes::all::OP_PUSHNUM_16.to_u8() {
            non_push_opcodes += 1;
            if non_push_opcodes > limit {
              return Err(Error::InvalidWitness);
            }
          }
        }
      }
      Err(_) => return Err(Error::InvalidWitness),
    }
  }
  Ok(())
}

/// Checks tapscript static syntax (decodable pushes and unconditional
/// `MINIMALDATA`, with no size or opcode count cap per BIP-342).
pub(crate) fn check_tapscript_syntax(script: &Script) -> Result<()> {
  check_script_instructions(script, None)
}

/// Enforces the static consensus limits every executed legacy and v0 witness
/// script obeys: at most `MAX_SCRIPT_SIZE` bytes, decodable pushes (enforcing
/// `MINIMALDATA` only on unconditionally executed pushes outside
/// `OP_IF`/`OP_NOTIF`...`OP_ENDIF`), and at most `MAX_OPS_PER_SCRIPT` non-push
/// opcodes.
fn check_script(script: &Script) -> Result<()> {
  if script.len() > MAX_SCRIPT_SIZE {
    return Err(Error::InvalidWitness);
  }

  check_script_instructions(script, Some(MAX_OPS_PER_SCRIPT))
}

/// Enforces the v0 witness stack limits: at most `MAX_STACK_SIZE` items of
/// at most `MAX_SCRIPT_ELEMENT_SIZE` bytes each.
fn check_witness_stack<'a>(mut stack: impl ExactSizeIterator<Item = &'a [u8]>) -> Result<()> {
  if stack.len() > MAX_STACK_SIZE || stack.any(|item| item.len() > MAX_SCRIPT_ELEMENT_SIZE) {
    return Err(Error::InvalidWitness);
  }
  Ok(())
}

/// Consensus signature operation cost of `to_sign`, per BIP-141
/// (`GetTransactionSigOpCost`).
pub(crate) fn transaction_sigops_cost(to_sign: &Transaction, spends: &[Spend]) -> usize {
  let legacy_inputs: usize = to_sign
    .input
    .iter()
    .map(|input| script_sigops(&input.script_sig, false))
    .fold(0usize, usize::saturating_add);
  let legacy_outputs: usize = to_sign
    .output
    .iter()
    .map(|output| script_sigops(&output.script_pubkey, false))
    .fold(0usize, usize::saturating_add);
  let legacy_cost = legacy_inputs
    .saturating_add(legacy_outputs)
    .saturating_mul(WITNESS_SCALE_FACTOR);

  spends.iter().fold(legacy_cost, |acc, spend| {
    acc.saturating_add(spend.input_sigops_cost())
  })
}

/// Counts signature operations in `script`, matching Bitcoin Core's
/// `CScript::GetSigOpCount(accurate)`.
fn script_sigops(script: &Script, accurate: bool) -> usize {
  let mut count: usize = 0;
  let mut last_opcode = None;
  for instruction in script.instructions() {
    match instruction {
      Ok(Instruction::Op(opcode)) => {
        match opcode {
          opcodes::all::OP_CHECKSIG | opcodes::all::OP_CHECKSIGVERIFY => {
            count = count.saturating_add(1);
          }
          opcodes::all::OP_CHECKMULTISIG | opcodes::all::OP_CHECKMULTISIGVERIFY => {
            let sigops = if accurate {
              match last_opcode.map(bitcoin::Opcode::to_u8) {
                Some(number @ 0x51..=0x60) => usize::from(number - 0x50),
                _ => MAX_PUBKEYS_PER_MULTISIG,
              }
            } else {
              MAX_PUBKEYS_PER_MULTISIG
            };
            count = count.saturating_add(sigops);
          }
          _ => {}
        }
        last_opcode = Some(opcode);
      }
      Ok(Instruction::PushBytes(_)) => {
        last_opcode = None;
      }
      Err(_) => break,
    }
  }
  count
}

/// Counts signature-checking opcodes in a tapscript (`OP_CHECKSIG`,
/// `OP_CHECKSIGVERIFY`, `OP_CHECKSIGADD`).
fn tapscript_sigops(script: &Script) -> usize {
  let mut count: usize = 0;
  for instruction in script.instructions() {
    match instruction {
      Ok(Instruction::Op(
        opcodes::all::OP_CHECKSIG | opcodes::all::OP_CHECKSIGVERIFY | opcodes::all::OP_CHECKSIGADD,
      )) => {
        count = count.saturating_add(1);
      }
      Ok(_) => {}
      Err(_) => break,
    }
  }
  count
}

/// Extracts the pushed key bytes of a minimal `<key> OP_CHECKSIG` tapscript
/// template, if `script` matches that exact two-instruction shape.
pub(super) fn single_key_tapscript_push(script: &Script) -> Option<&PushBytes> {
  let mut instructions = script.instructions_minimal();
  match (
    instructions.next(),
    instructions.next(),
    instructions.next(),
  ) {
    (
      Some(Ok(Instruction::PushBytes(key))),
      Some(Ok(Instruction::Op(opcodes::all::OP_CHECKSIG))),
      None,
    ) => Some(key),
    _ => None,
  }
}

/// Whether a script contains OP_CODESEPARATOR as an opcode (occurrences
/// inside pushed data do not count).
fn contains_codeseparator(script: &Script) -> bool {
  script.instructions().any(
    |instruction| matches!(instruction, Ok(Instruction::Op(opcode)) if opcode == opcodes::all::OP_CODESEPARATOR),
  )
}

/// Whether a script is exactly `0 OP_CHECKSEQUENCEVERIFY` or
/// `0 OP_CHECKLOCKTIMEVERIFY`.
fn is_naked_zero_timelock(script: &Script) -> bool {
  let mut instructions = script.instructions();
  matches!(
    (instructions.next(), instructions.next(), instructions.next()),
    (
      Some(Ok(Instruction::PushBytes(empty))),
      Some(Ok(Instruction::Op(opcode))),
      None
    ) if empty.is_empty()
      && (opcode == opcodes::all::OP_CSV || opcode == opcodes::all::OP_CLTV)
  )
}
