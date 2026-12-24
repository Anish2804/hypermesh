//! Destination side of a HyperMesh intent (docs/specs/fills.md).
//!
//! `fill` pays the recipient and writes a `FillRecord` that attesters read at finality. The record
//! states what happened, not whether it satisfies the order: only the origin escrow knows the order.
//!
//! The solver is identified by its origin (EVM) address, recovered from a signature that names the
//! filling account. Otherwise anyone could record a bad fill in another solver's name and get it slashed.
#![allow(unexpected_cfgs)]

use anchor_lang::prelude::*;
use anchor_spl::token::{self, Mint, Token, TokenAccount, TransferChecked};
use solana_keccak_hasher::hashv;
use solana_secp256k1_recover::secp256k1_recover;

declare_id!("HidvRzwEa8Avn5TSff8KX26s8yyvKVA4gg4zNbN2NmMU");

/// Domain tag of the message a solver's EVM key signs.
pub const FILL_AUTH_TAG: &[u8] = b"HyperMesh:FillAuth:v1";
pub const FILL_SEED: &[u8] = b"fill";

/// secp256k1 group order / 2, big-endian (the syscall does not enforce low-s).
const SECP256K1_HALF_N: [u8; 32] = [
    0x7f, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
    0x5d, 0x57, 0x6e, 0x73, 0x57, 0xa4, 0x50, 0x1d, 0xdf, 0xe9, 0x2f, 0x46, 0x68, 0x1b, 0x20, 0xa0,
];

#[program]
pub mod intent_filler {
    use super::*;

    /// Transfers `amount` to a token account owned by the recipient and records the fill.
    /// One record per (intent, solver): a second fill by the same solver fails.
    pub fn fill(
        ctx: Context<FillIntent>,
        intent_id: [u8; 32],
        solver: [u8; 20],
        amount: u64,
        solver_signature: [u8; 65],
    ) -> Result<()> {
        require!(amount > 0, FillerError::ZeroAmount);
        let digest = fill_auth_digest(&intent_id, &ctx.accounts.filler.key());
        require!(
            recover_signer(&digest, &solver_signature)? == solver,
            FillerError::WrongSolver
        );

        let before = ctx.accounts.recipient_token.amount;
        token::transfer_checked(
            CpiContext::new(
                ctx.accounts.token_program.key(),
                TransferChecked {
                    from: ctx.accounts.filler_token.to_account_info(),
                    mint: ctx.accounts.mint.to_account_info(),
                    to: ctx.accounts.recipient_token.to_account_info(),
                    authority: ctx.accounts.filler.to_account_info(),
                },
            ),
            amount,
            ctx.accounts.mint.decimals,
        )?;
        ctx.accounts.recipient_token.reload()?;
        require!(
            ctx.accounts.recipient_token.amount.checked_sub(before) == Some(amount),
            FillerError::UnexpectedTransferAmount
        );

        let clock = Clock::get()?;
        let record = &mut ctx.accounts.record;
        record.intent_id = intent_id;
        record.solver = solver;
        record.filler = ctx.accounts.filler.key();
        record.output_token = ctx.accounts.mint.key();
        record.output_amount = amount;
        record.recipient = ctx.accounts.recipient.key();
        record.fill_timestamp = clock.unix_timestamp;
        emit!(IntentFilled {
            intent_id,
            solver,
            output_token: record.output_token,
            output_amount: amount,
            recipient: record.recipient,
            fill_timestamp: record.fill_timestamp,
        });
        Ok(())
    }
}

/// `keccak256(tag || program id || intent id || filler)`. Naming the filler makes a published
/// signature useless to anyone else.
pub fn fill_auth_digest(intent_id: &[u8; 32], filler: &Pubkey) -> [u8; 32] {
    hashv(&[
        FILL_AUTH_TAG,
        crate::ID.as_ref(),
        intent_id,
        filler.as_ref(),
    ])
    .to_bytes()
}

fn recover_signer(digest: &[u8; 32], signature: &[u8; 65]) -> Result<[u8; 20]> {
    require!(
        signature[32..64] <= SECP256K1_HALF_N[..],
        FillerError::InvalidSignature
    );
    let v = match signature[64] {
        27 | 28 => signature[64] - 27,
        0 | 1 => signature[64],
        _ => return err!(FillerError::InvalidSignature),
    };
    let key = secp256k1_recover(digest, v, &signature[..64])
        .map_err(|_| error!(FillerError::InvalidSignature))?;
    let hash = hashv(&[&key.to_bytes()]).to_bytes();
    let mut address = [0u8; 20];
    address.copy_from_slice(&hash[12..]);
    Ok(address)
}

#[derive(Accounts)]
#[instruction(intent_id: [u8; 32], solver: [u8; 20])]
pub struct FillIntent<'info> {
    #[account(mut)]
    pub filler: Signer<'info>,
    pub mint: Account<'info, Mint>,
    #[account(mut, token::mint = mint, token::authority = filler)]
    pub filler_token: Account<'info, TokenAccount>,
    /// CHECK: any address can receive; only its key is used, as the owner of `recipient_token`.
    pub recipient: UncheckedAccount<'info>,
    /// Any token account the recipient owns, not only the associated one: a recipient could give
    /// away its associated account to make the fill impossible and collect the solver's bond.
    #[account(mut, token::mint = mint, token::authority = recipient)]
    pub recipient_token: Account<'info, TokenAccount>,
    #[account(
        init, payer = filler, space = 8 + FillRecord::INIT_SPACE,
        seeds = [FILL_SEED, intent_id.as_ref(), solver.as_ref()], bump,
    )]
    pub record: Account<'info, FillRecord>,
    pub token_program: Program<'info, Token>,
    pub system_program: Program<'info, System>,
}

/// What was delivered. Never modified or closed.
#[account]
#[derive(InitSpace)]
pub struct FillRecord {
    pub intent_id: [u8; 32],
    /// Origin-chain (EVM) address of the solver.
    pub solver: [u8; 20],
    pub filler: Pubkey,
    pub output_token: Pubkey,
    pub output_amount: u64,
    pub recipient: Pubkey,
    pub fill_timestamp: i64,
}

#[event]
pub struct IntentFilled {
    pub intent_id: [u8; 32],
    pub solver: [u8; 20],
    pub output_token: Pubkey,
    pub output_amount: u64,
    pub recipient: Pubkey,
    pub fill_timestamp: i64,
}

#[error_code]
pub enum FillerError {
    #[msg("fill amount is zero")]
    ZeroAmount,
    #[msg("malformed, malleable or unrecoverable signature")]
    InvalidSignature,
    #[msg("the signature is not by the named solver for this filler and intent")]
    WrongSolver,
    #[msg("the recipient did not receive exactly the fill amount")]
    UnexpectedTransferAmount,
}
