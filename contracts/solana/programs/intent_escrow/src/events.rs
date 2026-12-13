use anchor_lang::prelude::*;

use crate::state::Order;

#[event]
pub struct IntentOpened {
    pub intent_id: [u8; 32],
    pub order: Order,
}
#[event]
pub struct IntentClaimed {
    pub intent_id: [u8; 32],
    pub solver: Pubkey,
}
#[event]
pub struct IntentSettled {
    pub intent_id: [u8; 32],
    pub solver: Pubkey,
    pub destination_tx_ref: [u8; 32],
    pub output_amount: u64,
    pub attestation_digest: [u8; 32],
}
#[event]
pub struct IntentRefunded {
    pub intent_id: [u8; 32],
    pub user: Pubkey,
    pub solver_slashed: bool,
}
#[event]
pub struct IntentCancelled {
    pub intent_id: [u8; 32],
}
#[event]
pub struct InvalidFillReported {
    pub intent_id: [u8; 32],
    pub solver: Pubkey,
    pub destination_tx_ref: [u8; 32],
    pub attestation_digest: [u8; 32],
}
#[event]
pub struct CommitteeProposed {
    pub signers: Vec<[u8; 20]>,
    pub threshold: u8,
    pub eta: i64,
}
#[event]
pub struct CommitteeCancelled {}
#[event]
pub struct CommitteeUpdated {
    pub epoch: u64,
    pub signers: Vec<[u8; 20]>,
    pub threshold: u8,
}
#[event]
pub struct InputMintSet {
    pub mint: Pubkey,
    pub enabled: bool,
}
#[event]
pub struct DestinationDomainSet {
    pub domain: u64,
    pub supported: bool,
}
#[event]
pub struct PausedSet {
    pub paused: bool,
}
#[event]
pub struct AdminProposed {
    pub pending_admin: Pubkey,
}
#[event]
pub struct AdminTransferred {
    pub admin: Pubkey,
}
