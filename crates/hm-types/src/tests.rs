//! Expected digests were computed with Foundry's `cast` from the type strings, not with this crate.
#![allow(clippy::unwrap_used)]
use super::*;
use alloy::primitives::{U256, address, b256};
use alloy::signers::{SignerSync, local::PrivateKeySigner};

const ORIGIN: Origin = Origin {
    chain_id: 31337,
    escrow: address!("0x1111111111111111111111111111111111111111"),
    verifier: address!("0x2222222222222222222222222222222222222222"),
};
const INTENT_ID: B256 = b256!("0x8b9961f7d262d51090591130de3d76fa2c9b9deb9a868c1f54cea8a4c6a07c94");

fn order() -> Order {
    Order {
        user: address!("0x3333333333333333333333333333333333333333"),
        inputToken: address!("0x4444444444444444444444444444444444444444"),
        inputAmount: U256::from(1_000_000),
        destinationDomain: domains::SOLANA_LOCALNET,
        outputToken: B256::repeat_byte(0xc3),
        minOutputAmount: 990_000,
        recipient: B256::repeat_byte(0xd4),
        exclusiveSolver: Address::ZERO,
        nonce: U256::from(7),
        openDeadline: 1_700_000_600,
        fillDeadline: 1_700_003_600,
    }
}

fn fill() -> Fill {
    ObservedFill {
        intent_id: INTENT_ID,
        tx_ref: B256::repeat_byte(0xf6),
        output_token: B256::repeat_byte(0xc3),
        output_amount: 995_000,
        recipient: B256::repeat_byte(0xd4),
        solver: address!("0x5555555555555555555555555555555555555555"),
        timestamp: 1_700_001_000,
    }
    .into_fill(ORIGIN.escrow, domains::SOLANA_LOCALNET)
}

#[test]
fn digests_match_independent_vectors() {
    assert_eq!(ORIGIN.intent_id(&order()), INTENT_ID);
    assert_eq!(
        ORIGIN.fill_digest(&fill()),
        b256!("0xc9d045740e08d47d0a2660053fd2241a6fe94523ec41da865559a9933671dd23")
    );
    assert_eq!(
        fill_auth_digest(B256::repeat_byte(0x0a), INTENT_ID, B256::repeat_byte(0x0b)),
        b256!("0xfc6df97422b233e04b14e4a06c88a42ee4ba6dd1fe4bf86748bc76811f25a3a5")
    );
}

#[test]
fn each_violated_term_is_detected() {
    let order = order();
    assert!(terms_satisfied(&order, &fill()));
    let changes: [fn(&mut Fill); 5] = [
        |f| f.destinationDomain += 1,
        |f| f.outputToken = B256::ZERO,
        |f| f.recipient = B256::ZERO,
        |f| f.outputAmount = 989_999,
        |f| f.fillTimestamp = 1_700_003_601,
    ];
    for change in changes {
        let mut bad = fill();
        change(&mut bad);
        assert!(!terms_satisfied(&order, &bad), "{bad:?}");
    }
    let boundary = Fill {
        outputAmount: 990_000,
        fillTimestamp: 1_700_003_600,
        ..fill()
    };
    assert!(terms_satisfied(&order, &boundary));
}

#[test]
fn attestations_bind_signer_fill_and_origin() {
    let key = PrivateKeySigner::random();
    let good = Attestation {
        fill: fill(),
        signer: key.address(),
        signature: key.sign_hash_sync(&ORIGIN.fill_digest(&fill())).unwrap(),
    };
    assert_eq!(good.verify(&ORIGIN), Ok(()));

    let mut tampered = good.clone();
    tampered.fill.outputAmount += 1;
    assert_eq!(
        tampered.verify(&ORIGIN),
        Err(AttestationError::BadSignature)
    );

    let mut impostor = good.clone();
    impostor.signer = Address::repeat_byte(1);
    assert_eq!(
        impostor.verify(&ORIGIN),
        Err(AttestationError::BadSignature)
    );

    let other_chain = Origin {
        chain_id: 1,
        ..ORIGIN
    };
    assert_eq!(
        good.verify(&other_chain),
        Err(AttestationError::BadSignature)
    );

    // The same signature with s replaced by n - s.
    let n = "0xfffffffffffffffffffffffffffffffebaaedce6af48a03bbfd25e8cd0364141";
    let s = n.parse::<U256>().unwrap() - good.signature.s();
    let high_s = Signature::new(good.signature.r(), s, !good.signature.v());
    let malleated = Attestation {
        signature: high_s,
        ..good
    };
    assert_eq!(malleated.verify(&ORIGIN), Err(AttestationError::HighS));
}
