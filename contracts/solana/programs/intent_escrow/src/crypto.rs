//! Intent ids and attestation verification. Pure functions: they run on SBF (syscalls) and on
//! the host (sha3 / k256), so the same code is unit-tested natively and exercised in LiteSVM.

use anchor_lang::prelude::*;
use solana_keccak_hasher::hashv;
use solana_secp256k1_recover::secp256k1_recover;

use crate::error::EscrowError;
use crate::state::{Fill, Order};

/// Domain tag for Solana-origin intent ids (docs/specs/solana-escrow.md).
pub const ORDER_TAG: &[u8] = b"HyperMesh:Order:v1";
/// Domain tag for attestations of fills of Solana-origin intents.
pub const FILL_TAG: &[u8] = b"HyperMesh:Fill:v1";

/// secp256k1 group order / 2, big-endian. Signatures with s above this are rejected
/// (the syscall itself does not enforce low-s).
pub const SECP256K1_HALF_N: [u8; 32] = [
    0x7f, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
    0x5d, 0x57, 0x6e, 0x73, 0x57, 0xa4, 0x50, 0x1d, 0xdf, 0xe9, 0x2f, 0x46, 0x68, 0x1b, 0x20, 0xa0,
];

/// `keccak256(ORDER_TAG || origin_domain_le || escrow_program || encode(order))`.
pub fn intent_id(escrow_program: &Pubkey, origin_domain: u64, order: &Order) -> [u8; 32] {
    hashv(&[
        ORDER_TAG,
        &origin_domain.to_le_bytes(),
        escrow_program.as_ref(),
        &order.encode(),
    ])
    .to_bytes()
}

/// The 32-byte message attesters sign for a fill of a Solana-origin intent.
pub fn fill_digest(origin_domain: u64, fill: &Fill) -> [u8; 32] {
    hashv(&[
        FILL_TAG,
        &origin_domain.to_le_bytes(),
        fill.escrow.as_ref(),
        &fill.intent_id,
        &fill.destination_domain.to_le_bytes(),
        &fill.destination_tx_ref,
        &fill.output_token,
        &fill.output_amount.to_le_bytes(),
        &fill.recipient,
        fill.solver.as_ref(),
        &fill.fill_timestamp.to_le_bytes(),
    ])
    .to_bytes()
}

/// keccak256 of a byte string.
pub fn keccak(data: &[u8]) -> [u8; 32] {
    hashv(&[data]).to_bytes()
}

/// Ethereum-style address of a 64-byte uncompressed secp256k1 public key.
pub fn eth_address(pubkey64: &[u8; 64]) -> [u8; 20] {
    let h = hashv(&[pubkey64]).to_bytes();
    let mut a = [0u8; 20];
    a.copy_from_slice(&h[12..]);
    a
}

/// Recovers the signer address of a 65-byte `r || s || v` signature (v ∈ {27, 28} or {0, 1}).
pub fn recover_signer(digest: &[u8; 32], sig: &[u8; 65]) -> Result<[u8; 20]> {
    let s: &[u8] = &sig[32..64];
    require!(s <= &SECP256K1_HALF_N[..], EscrowError::HighS);
    let v = match sig[64] {
        27 | 28 => sig[64] - 27,
        0 | 1 => sig[64],
        _ => return err!(EscrowError::InvalidSignature),
    };
    let pk = secp256k1_recover(digest, v, &sig[..64])
        .map_err(|_| error!(EscrowError::InvalidSignature))?;
    Ok(eth_address(&pk.to_bytes()))
}

/// Requires at least `threshold` signatures by distinct committee members, given in strictly
/// ascending signer-address order. Any invalid or unknown signature fails the whole attestation.
pub fn verify_attestation(
    committee: &[[u8; 20]],
    threshold: u8,
    digest: &[u8; 32],
    sigs: &[[u8; 65]],
) -> Result<()> {
    require!(
        sigs.len() >= threshold as usize,
        EscrowError::InsufficientSignatures
    );
    let mut last = [0u8; 20];
    for sig in sigs {
        let signer = recover_signer(digest, sig)?;
        require!(signer > last, EscrowError::SignersNotSorted);
        require!(committee.contains(&signer), EscrowError::UnknownSigner);
        last = signer;
    }
    Ok(())
}

/// Committee shape rule shared by initialize and rotation: 1 ≤ n ≤ MAX, strict majority, sorted, non-zero.
pub fn validate_committee(signers: &[[u8; 20]], threshold: u8) -> Result<()> {
    let n = signers.len();
    require!(
        (1..=crate::state::MAX_SIGNERS).contains(&n),
        EscrowError::InvalidCommittee
    );
    require!(
        (threshold as usize) <= n && 2 * (threshold as usize) > n,
        EscrowError::InvalidCommittee
    );
    let mut last = [0u8; 20];
    for s in signers {
        require!(*s > last, EscrowError::InvalidCommittee);
        last = *s;
    }
    Ok(())
}

/// Whether an attested fill satisfies the order's terms (EVM `_termsSatisfied`).
pub fn terms_satisfied(order: &Order, fill: &Fill) -> bool {
    fill.destination_domain == order.destination_domain
        && fill.output_token == order.output_token
        && fill.recipient == order.recipient
        && fill.output_amount >= order.min_output_amount
        && order.fill_deadline >= 0
        && fill.fill_timestamp <= order.fill_deadline as u64
}
