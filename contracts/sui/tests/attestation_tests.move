#[test_only]
#[allow(implicit_const_copy)]
module hypermesh::attestation_tests;

use hypermesh::attestation::{Self, Fill};
use hypermesh::fixture::{filled, signers, sign_message};
use hypermesh::intent_escrow;
use sui::hash;

const MESSAGE: vector<u8> = b"attested message";

// Golden vectors from scripts/attestation-vectors.py (hashed and signed by Foundry's `cast`).
// The Solana suite checks the same intent id and digest (shared_vectors.rs).
const GOLDEN_INTENT_ID: vector<u8> =
    x"52807f6f835909fb70347ab1da3fc8bb3cd8602ec27c9d85e69b1e04f48d869a";
const GOLDEN_DIGEST: vector<u8> =
    x"bc3185b58d897b19aa8773343ef5ebf460eb8b2eaeeb14fa4cae10f029b6beaa";
const GOLDEN_SIGNATURES: vector<vector<u8>> = vector[
    x"7a01492f35586de638d4dcf670c58f5dda240f913610350c255dbfd91380a0475860f583a9ec4678d5e7ea05e38424525d33d24fed5dd74160f400da12f055061b",
    x"d0f47bf5fa2977e1b80384b2caf94036329043f5ab3cf66d5c24e3e86c0f20e762fda005b1659f3fec7e507c74a20ec8bbed0dcd67ceb5d37d4cd4e154d73d801c",
    x"40265846184ee16a4fab3acefecf712bf74f9b755f1ca2958c63a9667aa0e54662f076c0e6559f0d2336b2ecfaf71dd9e9d85ab411f3187bcb57d971b19893d01b",
];

fun address_of(byte: u8): address { sui::address::from_bytes(filled(byte)) }

#[test]
fun golden_vectors_match_independent_implementation() {
    let escrow = address_of(0xE5);
    let order = intent_escrow::new_order_for_testing(
        address_of(0xA1), filled(0xB2), 1_000_000, 1001, filled(0xC3), 990_000, filled(0xD4),
        @0x0, 7, 1_700_000_600, 1_700_003_600,
    );
    let intent_id = intent_escrow::compute_intent_id(2001, escrow, &order);
    assert!(intent_id == GOLDEN_INTENT_ID);
    let fill = attestation::new_fill(
        intent_id, escrow, 1001, filled(0xF6), filled(0xC3), 995_000, filled(0xD4),
        address_of(0x5A), 1_700_001_000,
    );
    assert!(attestation::fill_digest(2001, &fill) == GOLDEN_DIGEST);
    assert!(intent_escrow::terms_satisfied(&order, &fill));
    // Signatures made by `cast` over the digest verify against the Anvil addresses.
    let all = signers();
    let committee = attestation::new_committee(vector[all[1], all[2], all[4]], 3);
    committee.verify(&attestation::fill_message(2001, &fill), &GOLDEN_SIGNATURES);
}

/// Fields 1..9 take distinct values; field `i` is changed (0 = none).
fun fill_changing(i: u64): Fill {
    attestation::new_fill(
        filled(if (i == 1) 9 else 1), if (i == 2) @0x9 else @0x2, if (i == 3) 9 else 3,
        filled(if (i == 4) 9 else 4), filled(if (i == 5) 9 else 5), if (i == 6) 9 else 6,
        filled(if (i == 7) 99 else 7), if (i == 8) @0x9 else @0x8, if (i == 9) 99 else 9,
    )
}

#[test]
fun fill_getters_and_digest_bind_every_field() {
    let fill = fill_changing(0);
    assert!(fill.intent_id() == filled(1) && fill.escrow() == @0x2);
    assert!(fill.destination_domain() == 3 && fill.destination_tx_ref() == filled(4));
    assert!(fill.output_token() == filled(5) && fill.output_amount() == 6);
    assert!(fill.recipient() == filled(7) && fill.solver() == @0x8 && fill.fill_timestamp() == 9);
    let digest = attestation::fill_digest(1, &fill);
    assert!(digest == hash::keccak256(&attestation::fill_message(1, &fill)));
    assert!(digest != attestation::fill_digest(2, &fill));
    1u64.range_do!(10, |i| assert!(attestation::fill_digest(1, &fill_changing(i)) != digest));
}

fun verify(members: vector<u64>) {
    let committee = attestation::new_committee(signers(), 3);
    committee.verify(&MESSAGE, &sign_message(&MESSAGE, members));
}

#[test]
fun every_quorum_verifies() {
    verify(vector[0, 1, 2]);
    verify(vector[0, 2, 4]);
    verify(vector[2, 3, 4]);
    verify(vector[0, 1, 2, 3, 4]);
    let committee = attestation::new_committee(signers(), 3);
    assert!(committee.signers() == signers() && committee.threshold() == 3);
}

#[test, expected_failure(abort_code = attestation::EInsufficientSignatures)]
fun rejects_minority() { verify(vector[0, 1]) }

#[test, expected_failure(abort_code = attestation::EInsufficientSignatures)]
fun rejects_no_signatures() { verify(vector[]) }

#[test, expected_failure(abort_code = attestation::ESignersNotSorted)]
fun rejects_unsorted() { verify(vector[1, 0, 2]) }

#[test, expected_failure(abort_code = attestation::ESignersNotSorted)]
fun rejects_duplicate_signer() { verify(vector[0, 1, 1]) }

#[test, expected_failure(abort_code = attestation::EUnknownSigner)]
fun rejects_non_member() {
    let all = signers();
    let committee = attestation::new_committee(vector[all[0], all[1], all[2]], 2);
    committee.verify(&MESSAGE, &sign_message(&MESSAGE, vector[0, 3]));
}

/// A signature over other bytes recovers to some unrelated address.
#[test, expected_failure(abort_code = attestation::EUnknownSigner)]
fun rejects_signature_over_another_message() {
    let committee = attestation::new_committee(vector[signers()[0]], 1);
    committee.verify(&MESSAGE, &sign_message(&b"something else", vector[0]));
}

#[test]
fun accepts_both_recovery_id_conventions() {
    let mut signature = sign_message(&MESSAGE, vector[0])[0];
    assert!(attestation::recover_signer(&MESSAGE, &signature) == signers()[0]);
    let v = signature.pop_back();
    signature.push_back(v + 27);
    assert!(attestation::recover_signer(&MESSAGE, &signature) == signers()[0]);
}

fun recover_with_v(v: u8) {
    let mut signature = sign_message(&MESSAGE, vector[0])[0];
    signature.pop_back();
    signature.push_back(v);
    attestation::recover_signer(&MESSAGE, &signature);
}

#[test, expected_failure(abort_code = attestation::EInvalidSignature)]
fun rejects_recovery_id_2() { recover_with_v(2) }

#[test, expected_failure(abort_code = attestation::EInvalidSignature)]
fun rejects_recovery_id_29() { recover_with_v(29) }

#[test, expected_failure(abort_code = attestation::EInvalidSignature)]
fun rejects_short_signature() {
    let mut signature = sign_message(&MESSAGE, vector[0])[0];
    signature.pop_back();
    attestation::recover_signer(&MESSAGE, &signature);
}

/// `(r, n - s, v ^ 1)` is the malleated twin of a valid signature.
#[test, expected_failure(abort_code = attestation::EHighS)]
fun rejects_malleated_signature() {
    let signature = sign_message(&MESSAGE, vector[0])[0];
    let mut s = 0u256;
    32u64.range_do!(64, |i| s = (s << 8) | (signature[i] as u256));
    let order = 0xfffffffffffffffffffffffffffffffebaaedce6af48a03bbfd25e8cd0364141u256;
    let high = order - s;
    let malleated = vector::tabulate!(65, |i| {
        if (i < 32) signature[i]
        else if (i < 64) ((high >> ((8 * (63 - i)) as u8)) & 0xff) as u8
        else 1 - signature[64]
    });
    attestation::recover_signer(&MESSAGE, &malleated);
}

/// r = 0 is not on the curve: the native recovery itself aborts.
#[test, expected_failure(abort_code = sui::ecdsa_k1::EFailToRecoverPubKey)]
fun rejects_unrecoverable_signature() {
    attestation::recover_signer(&MESSAGE, &vector::tabulate!(65, |_| 0));
}

#[test]
fun committee_of_sixteen() {
    let many = vector::tabulate!(16, |i| vector::tabulate!(20, |_| (i + 1) as u8));
    assert!(attestation::new_committee(many, 9).signers().length() == 16);
}

#[test, expected_failure(abort_code = attestation::EInvalidCommittee)]
fun rejects_seventeen_signers() {
    attestation::new_committee(vector::tabulate!(17, |i| vector::tabulate!(20, |_| (i + 1) as u8)), 9);
}

#[test, expected_failure(abort_code = attestation::EInvalidCommittee)]
fun rejects_empty_committee() { attestation::new_committee(vector[], 0); }

#[test, expected_failure(abort_code = attestation::EInvalidCommittee)]
fun rejects_half_threshold() {
    let all = signers();
    attestation::new_committee(vector[all[0], all[1], all[2], all[3]], 2);
}

#[test, expected_failure(abort_code = attestation::EInvalidCommittee)]
fun rejects_threshold_above_size() { attestation::new_committee(signers(), 6); }

#[test, expected_failure(abort_code = attestation::EInvalidCommittee)]
fun rejects_unsorted_committee() {
    let all = signers();
    attestation::new_committee(vector[all[1], all[0]], 2);
}

#[test, expected_failure(abort_code = attestation::EInvalidCommittee)]
fun rejects_duplicate_member() {
    let all = signers();
    attestation::new_committee(vector[all[0], all[0]], 2);
}

#[test, expected_failure(abort_code = attestation::EInvalidCommittee)]
fun rejects_zero_address_member() {
    attestation::new_committee(vector[vector::tabulate!(20, |_| 0)], 1);
}

#[test, expected_failure(abort_code = attestation::EInvalidCommittee)]
fun rejects_wrong_address_length() { attestation::new_committee(vector[filled(1)], 1); }

fun field(short: bool): vector<u8> { if (short) vector[1] else filled(1) }

fun fill_with_short_field(i: u64) {
    attestation::new_fill(
        field(i == 0), @0x1, 1, field(i == 1), field(i == 2), 1, field(i == 3), @0x1, 1,
    );
}

#[test, expected_failure(abort_code = attestation::EInvalidLength)]
fun rejects_short_intent_id() { fill_with_short_field(0) }

#[test, expected_failure(abort_code = attestation::EInvalidLength)]
fun rejects_short_tx_ref() { fill_with_short_field(1) }

#[test, expected_failure(abort_code = attestation::EInvalidLength)]
fun rejects_short_output_token() { fill_with_short_field(2) }

#[test, expected_failure(abort_code = attestation::EInvalidLength)]
fun rejects_short_recipient() { fill_with_short_field(3) }

/// No threshold accepted by the rule allows two disjoint quorums.
#[test]
fun majority_rule_exhaustive() {
    1u64.range_do!(17, |n| 0u64.range_do!(20, |t| {
        assert!(attestation::is_strict_majority(t, n) == (t <= n && 2 * t > n));
    }));
}
