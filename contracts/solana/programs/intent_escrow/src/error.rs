use anchor_lang::prelude::*;

#[error_code]
pub enum EscrowError {
    #[msg("invalid configuration")]
    InvalidConfig,
    #[msg("signer is not the program upgrade authority")]
    NotUpgradeAuthority,
    #[msg("signer is not the admin")]
    NotAdmin,
    #[msg("signer is not the pending admin")]
    NotPendingAdmin,
    #[msg("escrow is paused")]
    Paused,
    #[msg("zero amount")]
    ZeroAmount,
    #[msg("zero address or empty field")]
    ZeroAddress,
    #[msg("input mint not allowed")]
    TokenNotAllowed,
    #[msg("destination domain not supported")]
    DomainNotSupported,
    #[msg("open deadline passed")]
    OpenDeadlinePassed,
    #[msg("invalid fill deadline")]
    InvalidFillDeadline,
    #[msg("intent id does not match the order")]
    IntentIdMismatch,
    #[msg("vault received an unexpected amount")]
    UnexpectedTransferAmount,
    #[msg("intent is not in the required status")]
    InvalidStatus,
    #[msg("fill deadline passed")]
    FillDeadlinePassed,
    #[msg("intent is exclusive to another solver")]
    NotExclusiveSolver,
    #[msg("signer is not the intent's user")]
    NotUser,
    #[msg("refund not yet available")]
    RefundNotYetAvailable,
    #[msg("attested fill does not satisfy the order")]
    FillMismatch,
    #[msg("attested fill satisfies the order; nothing to report")]
    FillMatchesOrder,
    #[msg("attestation is for another intent, escrow or solver")]
    WrongAttestationTarget,
    #[msg("not enough valid signatures")]
    InsufficientSignatures,
    #[msg("signers must be in strictly ascending address order")]
    SignersNotSorted,
    #[msg("signer is not a committee member")]
    UnknownSigner,
    #[msg("invalid signature")]
    InvalidSignature,
    #[msg("signature s value is not low-order")]
    HighS,
    #[msg("invalid committee")]
    InvalidCommittee,
    #[msg("a committee proposal is already pending")]
    PendingCommitteeExists,
    #[msg("no pending committee")]
    NoPendingCommittee,
    #[msg("committee timelock not elapsed")]
    TimelockNotElapsed,
    #[msg("arithmetic overflow")]
    Overflow,
}
