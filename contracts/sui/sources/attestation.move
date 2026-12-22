/// Committee attestations of destination-chain fills.
///
/// The byte layout of the signed message is identical to the Solana escrow's
/// (docs/specs/solana-escrow.md), so one attester implementation and one secp256k1 key set
/// serve both chains. Replay across chains is prevented by the origin domain and the escrow
/// address, both of which are part of the message.
module hypermesh::attestation;

use sui::bcs;
use sui::ecdsa_k1;
use sui::hash;

// === Errors ===

/// Committee is empty, too large, unsorted, or its threshold is not a strict majority.
const EInvalidCommittee: u64 = 0;
/// Fewer signatures than the threshold.
const EInsufficientSignatures: u64 = 1;
/// Signatures are not in strictly ascending signer-address order (also rejects duplicates).
const ESignersNotSorted: u64 = 2;
/// A signature was made by a key outside the committee.
const EUnknownSigner: u64 = 3;
/// A signature has the wrong length or recovery id.
const EInvalidSignature: u64 = 4;
/// The signature's `s` is in the upper half of the curve order (malleable form).
const EHighS: u64 = 5;
/// A 32-byte field has another length.
const EInvalidLength: u64 = 6;

// === Constants ===

/// Same limit as the Solana escrow: the committee is shared by every chain.
const MAX_SIGNERS: u64 = 16;
const ADDRESS_LENGTH: u64 = 20;
const FILL_TAG: vector<u8> = b"HyperMesh:Fill:v1";
/// `sui::ecdsa_k1` hash selector.
const KECCAK256: u8 = 0;
/// secp256k1 group order / 2.
const SECP256K1_HALF_N: u256 =
    0x7fffffffffffffffffffffffffffffff5d576e7357a4501ddfe92f46681b20a0;

// === Structs ===

/// An M-of-N set of Ethereum-style addresses of the attesters' secp256k1 keys.
public struct Committee has copy, drop, store {
    signers: vector<vector<u8>>,
    threshold: u64,
}

/// A destination-chain fill as observed by the attesters (same fields as the EVM `Fill`).
public struct Fill has copy, drop, store {
    intent_id: vector<u8>,
    escrow: address,
    destination_domain: u64,
    destination_tx_ref: vector<u8>,
    output_token: vector<u8>,
    output_amount: u64,
    recipient: vector<u8>,
    solver: address,
    /// Unix seconds.
    fill_timestamp: u64,
}

// === Public functions ===

/// Builds a committee; signers must be 20-byte addresses in strictly ascending order.
public fun new_committee(signers: vector<vector<u8>>, threshold: u64): Committee {
    let n = signers.length();
    assert!(n >= 1 && n <= MAX_SIGNERS, EInvalidCommittee);
    assert!(is_strict_majority(threshold, n), EInvalidCommittee);
    let mut last = 0u256;
    signers.do_ref!(|signer| {
        assert!(signer.length() == ADDRESS_LENGTH, EInvalidCommittee);
        let value = be_to_u256(signer);
        assert!(value > last, EInvalidCommittee);
        last = value;
    });
    Committee { signers, threshold }
}

public fun new_fill(
    intent_id: vector<u8>,
    escrow: address,
    destination_domain: u64,
    destination_tx_ref: vector<u8>,
    output_token: vector<u8>,
    output_amount: u64,
    recipient: vector<u8>,
    solver: address,
    fill_timestamp: u64,
): Fill {
    // Fixed-width fields keep the message encoding unambiguous.
    assert!(
        intent_id.length() == 32
            && destination_tx_ref.length() == 32
            && output_token.length() == 32
            && recipient.length() == 32,
        EInvalidLength,
    );
    Fill {
        intent_id,
        escrow,
        destination_domain,
        destination_tx_ref,
        output_token,
        output_amount,
        recipient,
        solver,
        fill_timestamp,
    }
}

/// The bytes whose keccak256 the attesters sign.
public fun fill_message(origin_domain: u64, fill: &Fill): vector<u8> {
    let mut message = FILL_TAG;
    message.append(bcs::to_bytes(&origin_domain));
    message.append(fill.escrow.to_bytes());
    message.append(fill.intent_id);
    message.append(bcs::to_bytes(&fill.destination_domain));
    message.append(fill.destination_tx_ref);
    message.append(fill.output_token);
    message.append(bcs::to_bytes(&fill.output_amount));
    message.append(fill.recipient);
    message.append(fill.solver.to_bytes());
    message.append(bcs::to_bytes(&fill.fill_timestamp));
    message
}

public fun fill_digest(origin_domain: u64, fill: &Fill): vector<u8> {
    hash::keccak256(&fill_message(origin_domain, fill))
}

/// Requires at least `threshold` signatures over `message` by distinct committee members,
/// in strictly ascending signer order. Any invalid or unknown signature fails the whole call.
public fun verify(committee: &Committee, message: &vector<u8>, signatures: &vector<vector<u8>>) {
    assert!(signatures.length() >= committee.threshold, EInsufficientSignatures);
    let mut last = 0u256;
    signatures.do_ref!(|signature| {
        let signer = recover_signer(message, signature);
        let value = be_to_u256(&signer);
        assert!(value > last, ESignersNotSorted);
        assert!(committee.signers.contains(&signer), EUnknownSigner);
        last = value;
    });
}

/// Ethereum-style address that signed `keccak256(message)`. `signature` is `r || s || v`,
/// v ∈ {0, 1, 27, 28}. An unrecoverable signature aborts inside `sui::ecdsa_k1`.
public fun recover_signer(message: &vector<u8>, signature: &vector<u8>): vector<u8> {
    assert!(signature.length() == 65, EInvalidSignature);
    let mut s = 0u256;
    32u64.range_do!(64, |i| s = (s << 8) | (signature[i] as u256));
    assert!(s <= SECP256K1_HALF_N, EHighS);
    let v = signature[64];
    assert!(v == 0 || v == 1 || v == 27 || v == 28, EInvalidSignature);

    let mut normalized = *signature;
    *(&mut normalized[64]) = if (v >= 27) v - 27 else v;
    let compressed = ecdsa_k1::secp256k1_ecrecover(&normalized, message, KECCAK256);
    let uncompressed = ecdsa_k1::decompress_pubkey(&compressed);
    // Drop the 0x04 prefix, hash the 64-byte key, keep the last 20 bytes.
    let digest = hash::keccak256(&vector::tabulate!(64, |i| uncompressed[i + 1]));
    vector::tabulate!(ADDRESS_LENGTH, |i| digest[i + 12])
}

/// `threshold ≤ n` and `2 * threshold > n`, so two disjoint quorums can't exist.
public fun is_strict_majority(threshold: u64, n: u64): bool {
    threshold <= n && threshold > n / 2
}

// === View functions ===

public fun signers(self: &Committee): vector<vector<u8>> { self.signers }

public fun threshold(self: &Committee): u64 { self.threshold }

public fun intent_id(self: &Fill): vector<u8> { self.intent_id }

public fun escrow(self: &Fill): address { self.escrow }

public fun destination_domain(self: &Fill): u64 { self.destination_domain }

public fun destination_tx_ref(self: &Fill): vector<u8> { self.destination_tx_ref }

public fun output_token(self: &Fill): vector<u8> { self.output_token }

public fun output_amount(self: &Fill): u64 { self.output_amount }

public fun recipient(self: &Fill): vector<u8> { self.recipient }

public fun solver(self: &Fill): address { self.solver }

public fun fill_timestamp(self: &Fill): u64 { self.fill_timestamp }

// === Private functions ===

fun be_to_u256(bytes: &vector<u8>): u256 {
    let mut value = 0u256;
    bytes.do_ref!(|byte| value = (value << 8) | (*byte as u256));
    value
}
