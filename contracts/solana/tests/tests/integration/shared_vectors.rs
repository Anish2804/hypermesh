//! The Sui escrow uses the same order and fill encoding. These constants come from
//! scripts/attestation-vectors.py (packed in Python, hashed by Foundry's `cast`) and are also
//! checked by contracts/sui/tests/attestation_tests.move, so the three can't drift apart.

use hm_solana_tests::{crypto, Fill, Order, Pubkey};

const DOMAIN: u64 = 2001;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn encoding_matches_shared_golden_vectors() {
    let escrow = Pubkey::new_from_array([0xe5; 32]);
    let order = Order {
        user: Pubkey::new_from_array([0xa1; 32]),
        input_mint: Pubkey::new_from_array([0xb2; 32]),
        input_amount: 1_000_000,
        destination_domain: 1001,
        output_token: [0xc3; 32],
        min_output_amount: 990_000,
        recipient: [0xd4; 32],
        exclusive_solver: Pubkey::default(),
        nonce: 7,
        open_deadline: 1_700_000_600,
        fill_deadline: 1_700_003_600,
    };
    let intent_id = crypto::intent_id(&escrow, DOMAIN, &order);
    assert_eq!(
        hex(&intent_id),
        "52807f6f835909fb70347ab1da3fc8bb3cd8602ec27c9d85e69b1e04f48d869a"
    );
    let fill = Fill {
        intent_id,
        escrow,
        destination_domain: 1001,
        destination_tx_ref: [0xf6; 32],
        output_token: [0xc3; 32],
        output_amount: 995_000,
        recipient: [0xd4; 32],
        solver: Pubkey::new_from_array([0x5a; 32]),
        fill_timestamp: 1_700_001_000,
    };
    assert_eq!(
        hex(&crypto::fill_digest(DOMAIN, &fill)),
        "bc3185b58d897b19aa8773343ef5ebf460eb8b2eaeeb14fa4cae10f029b6beaa"
    );
}
