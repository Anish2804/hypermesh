//! HyperMesh intent escrow (Solana). Mirrors `contracts/evm/src/intents/IntentEscrow.sol`
//! with the settlement verifier folded in (docs/specs/solana-escrow.md).
//!
//! Lifecycle: `open` (user escrows SPL tokens) → `claim` (registered solver locks a bond) →
//! `settle` (M-of-N secp256k1 attestation of a satisfying fill pays the solver and releases
//! the bond). Exits: `cancel` (user, before claim), `refund` (after fill deadline, unclaimed),
//! `refund_claimed` (after deadline + grace; slashes the bond to the user) and
//! `report_invalid_fill` (attested fill that violates the order; refunds and slashes).
#![allow(unexpected_cfgs)]

use anchor_lang::prelude::*;
use anchor_spl::token::{self, TransferChecked};
use solver_registry::SlashReason;

pub mod contexts;
pub mod crypto;
pub mod error;
pub mod events;
pub mod state;

use contexts::*;
use error::EscrowError;
use events::*;
use state::*;

declare_id!("5Y3Abs63A2AhSUsYaN4i21Pz1za9aPVmTmL8YYnZAbyp");

#[program]
pub mod intent_escrow {
    use super::*;

    // ------------------------------------------------------------------ admin

    /// Creates the escrow config. Only the program's upgrade authority may call it.
    pub fn initialize(
        ctx: Context<Initialize>,
        origin_domain: u64,
        signers: Vec<[u8; 20]>,
        threshold: u8,
        rotation_delay: i64,
        settlement_grace: i64,
    ) -> Result<()> {
        require!(origin_domain != 0, EscrowError::InvalidConfig);
        require!(
            (MIN_ROTATION_DELAY..=MAX_ROTATION_DELAY).contains(&rotation_delay),
            EscrowError::InvalidConfig
        );
        require!(
            (MIN_GRACE..=MAX_GRACE).contains(&settlement_grace),
            EscrowError::InvalidConfig
        );
        crypto::validate_committee(&signers, threshold)?;
        let cfg = &mut ctx.accounts.config;
        cfg.admin = ctx.accounts.admin.key();
        cfg.origin_domain = origin_domain;
        cfg.rotation_delay = rotation_delay;
        cfg.settlement_grace = settlement_grace;
        cfg.bump = ctx.bumps.config;
        cfg.authority_bump = ctx.bumps.authority;
        set_committee(cfg, &signers, threshold);
        Ok(())
    }

    pub fn propose_admin(ctx: Context<AdminConfig>, new_admin: Pubkey) -> Result<()> {
        ctx.accounts.config.pending_admin = new_admin;
        emit!(AdminProposed {
            pending_admin: new_admin
        });
        Ok(())
    }

    pub fn accept_admin(ctx: Context<AcceptAdmin>) -> Result<()> {
        let cfg = &mut ctx.accounts.config;
        cfg.admin = cfg.pending_admin;
        cfg.pending_admin = Pubkey::default();
        emit!(AdminTransferred { admin: cfg.admin });
        Ok(())
    }

    /// Pausing blocks only `open` and `claim`; every exit path keeps working.
    pub fn set_paused(ctx: Context<AdminConfig>, paused: bool) -> Result<()> {
        ctx.accounts.config.paused = paused;
        emit!(PausedSet { paused });
        Ok(())
    }

    /// Allow-lists (or disables) an SPL Token input mint and creates its vault.
    pub fn set_input_mint(ctx: Context<SetMint>, enabled: bool) -> Result<()> {
        let mc = &mut ctx.accounts.mint_config;
        mc.mint = ctx.accounts.mint.key();
        mc.enabled = enabled;
        mc.bump = ctx.bumps.mint_config;
        mc.vault_bump = ctx.bumps.vault;
        emit!(InputMintSet {
            mint: mc.mint,
            enabled
        });
        Ok(())
    }

    pub fn set_destination_domain(
        ctx: Context<SetDomain>,
        domain: u64,
        supported: bool,
    ) -> Result<()> {
        require!(domain != 0, EscrowError::InvalidConfig);
        let dc = &mut ctx.accounts.domain_config;
        dc.domain = domain;
        dc.supported = supported;
        dc.bump = ctx.bumps.domain_config;
        emit!(DestinationDomainSet { domain, supported });
        Ok(())
    }

    /// Starts a timelocked committee rotation.
    pub fn propose_committee(
        ctx: Context<AdminConfig>,
        signers: Vec<[u8; 20]>,
        threshold: u8,
    ) -> Result<()> {
        crypto::validate_committee(&signers, threshold)?;
        let cfg = &mut ctx.accounts.config;
        require!(cfg.pending_eta == 0, EscrowError::PendingCommitteeExists);
        let eta = Clock::get()?.unix_timestamp + cfg.rotation_delay;
        cfg.pending_committee = [[0u8; 20]; MAX_SIGNERS];
        cfg.pending_committee[..signers.len()].copy_from_slice(&signers);
        cfg.pending_len = signers.len() as u8;
        cfg.pending_threshold = threshold;
        cfg.pending_eta = eta;
        emit!(CommitteeProposed {
            signers,
            threshold,
            eta
        });
        Ok(())
    }

    pub fn cancel_committee(ctx: Context<AdminConfig>) -> Result<()> {
        let cfg = &mut ctx.accounts.config;
        require!(cfg.pending_eta != 0, EscrowError::NoPendingCommittee);
        clear_pending(cfg);
        emit!(CommitteeCancelled {});
        Ok(())
    }

    /// Applies the pending committee once its timelock has elapsed. Permissionless.
    pub fn execute_committee(ctx: Context<ExecuteCommittee>) -> Result<()> {
        let cfg = &mut ctx.accounts.config;
        require!(cfg.pending_eta != 0, EscrowError::NoPendingCommittee);
        require!(
            Clock::get()?.unix_timestamp >= cfg.pending_eta,
            EscrowError::TimelockNotElapsed
        );
        let signers: Vec<[u8; 20]> = cfg.pending_committee[..cfg.pending_len as usize].to_vec();
        let threshold = cfg.pending_threshold;
        set_committee(cfg, &signers, threshold);
        clear_pending(cfg);
        Ok(())
    }

    // ------------------------------------------------------------------ lifecycle

    /// Escrows `order.input_amount` from the user. `intent_id` must equal
    /// `crypto::intent_id(program_id, origin_domain, order)`; it is the intent PDA seed, so the
    /// same order (same nonce) can never be opened twice.
    pub fn open(ctx: Context<Open>, order: Order, intent_id: [u8; 32]) -> Result<()> {
        let cfg = &ctx.accounts.config;
        require!(!cfg.paused, EscrowError::Paused);
        require!(
            intent_id == crypto::intent_id(&crate::ID, cfg.origin_domain, &order),
            EscrowError::IntentIdMismatch
        );
        validate_order(&order, Clock::get()?.unix_timestamp)?;

        let intent = &mut ctx.accounts.intent;
        intent.intent_id = intent_id;
        intent.order = order;
        intent.status = IntentStatus::Open;
        intent.bump = ctx.bumps.intent;

        let mc = &mut ctx.accounts.mint_config;
        mc.escrowed = mc
            .escrowed
            .checked_add(order.input_amount)
            .ok_or(EscrowError::Overflow)?;
        emit!(IntentOpened { intent_id, order });

        let before = ctx.accounts.vault.amount;
        token::transfer_checked(
            CpiContext::new(
                ctx.accounts.token_program.key(),
                TransferChecked {
                    from: ctx.accounts.user_token.to_account_info(),
                    mint: ctx.accounts.mint.to_account_info(),
                    to: ctx.accounts.vault.to_account_info(),
                    authority: ctx.accounts.user.to_account_info(),
                },
            ),
            order.input_amount,
            ctx.accounts.mint.decimals,
        )?;
        ctx.accounts.vault.reload()?;
        require!(
            ctx.accounts.vault.amount == before + order.input_amount,
            EscrowError::UnexpectedTransferAmount
        );
        Ok(())
    }

    /// A registered solver commits to fill the intent; locks one bond in the registry.
    pub fn claim(ctx: Context<Claim>) -> Result<()> {
        require!(!ctx.accounts.config.paused, EscrowError::Paused);
        let solver = ctx.accounts.solver.key();
        let intent = &mut ctx.accounts.intent;
        require!(
            intent.status == IntentStatus::Open,
            EscrowError::InvalidStatus
        );
        require!(
            Clock::get()?.unix_timestamp <= intent.order.fill_deadline,
            EscrowError::FillDeadlinePassed
        );
        let excl = intent.order.exclusive_solver;
        require!(
            excl == Pubkey::default() || excl == solver,
            EscrowError::NotExclusiveSolver
        );
        intent.status = IntentStatus::Claimed;
        intent.solver = solver;
        let intent_id = intent.intent_id;
        emit!(IntentClaimed { intent_id, solver });

        let seeds: &[&[u8]] = &[AUTHORITY_SEED, &[ctx.accounts.config.authority_bump]];
        solver_registry::cpi::lock_bond(
            CpiContext::new_with_signer(
                solver_registry::ID,
                solver_registry::cpi::accounts::LockBond {
                    escrow_authority: ctx.accounts.authority.to_account_info(),
                    solver_authority: ctx.accounts.solver.to_account_info(),
                    config: ctx.accounts.registry_config.to_account_info(),
                    solver: ctx.accounts.registry_solver.to_account_info(),
                    bond: ctx.accounts.bond.to_account_info(),
                    system_program: ctx.accounts.system_program.to_account_info(),
                },
                &[seeds],
            ),
            intent_id,
        )
    }

    /// Pays the claiming solver once a committee attestation shows a fill that satisfies the order.
    pub fn settle(ctx: Context<Settle>, fill: Fill, signatures: Vec<[u8; 65]>) -> Result<()> {
        let cfg = &ctx.accounts.config;
        let intent = &ctx.accounts.intent;
        require!(
            intent.status == IntentStatus::Claimed,
            EscrowError::InvalidStatus
        );
        check_attestation_target(intent, &fill)?;
        require!(
            crypto::terms_satisfied(&intent.order, &fill),
            EscrowError::FillMismatch
        );
        let digest = crypto::fill_digest(cfg.origin_domain, &fill);
        crypto::verify_attestation(cfg.committee(), cfg.threshold, &digest, &signatures)?;

        let intent = &mut ctx.accounts.intent;
        intent.status = IntentStatus::Settled;
        let (intent_id, amount, solver) =
            (intent.intent_id, intent.order.input_amount, intent.solver);
        let mc = &mut ctx.accounts.mint_config;
        mc.escrowed -= amount;
        emit!(IntentSettled {
            intent_id,
            solver,
            destination_tx_ref: fill.destination_tx_ref,
            output_amount: fill.output_amount,
            attestation_digest: digest,
        });

        let bump = ctx.accounts.config.authority_bump;
        let seeds: &[&[u8]] = &[AUTHORITY_SEED, &[bump]];
        token::transfer_checked(
            CpiContext::new_with_signer(
                ctx.accounts.token_program.key(),
                TransferChecked {
                    from: ctx.accounts.vault.to_account_info(),
                    mint: ctx.accounts.mint.to_account_info(),
                    to: ctx.accounts.solver_token.to_account_info(),
                    authority: ctx.accounts.authority.to_account_info(),
                },
                &[seeds],
            ),
            amount,
            ctx.accounts.mint.decimals,
        )?;
        solver_registry::cpi::release_bond(
            CpiContext::new_with_signer(
                solver_registry::ID,
                solver_registry::cpi::accounts::ReleaseBond {
                    escrow_authority: ctx.accounts.authority.to_account_info(),
                    config: ctx.accounts.registry_config.to_account_info(),
                    solver: ctx.accounts.registry_solver.to_account_info(),
                    bond: ctx.accounts.bond.to_account_info(),
                    solver_authority: ctx.accounts.solver_authority.to_account_info(),
                },
                &[seeds],
            ),
            intent_id,
        )
    }

    /// Refunds the user and slashes the solver when the committee attests a fill by the claiming
    /// solver that violates the order (wrong domain/token/recipient, short amount, late).
    pub fn report_invalid_fill(
        ctx: Context<RefundAndSlash>,
        fill: Fill,
        signatures: Vec<[u8; 65]>,
    ) -> Result<()> {
        let cfg = &ctx.accounts.config;
        let intent = &ctx.accounts.intent;
        require!(
            intent.status == IntentStatus::Claimed,
            EscrowError::InvalidStatus
        );
        check_attestation_target(intent, &fill)?;
        require!(
            !crypto::terms_satisfied(&intent.order, &fill),
            EscrowError::FillMatchesOrder
        );
        let digest = crypto::fill_digest(cfg.origin_domain, &fill);
        crypto::verify_attestation(cfg.committee(), cfg.threshold, &digest, &signatures)?;
        emit!(InvalidFillReported {
            intent_id: intent.intent_id,
            solver: intent.solver,
            destination_tx_ref: fill.destination_tx_ref,
            attestation_digest: digest,
        });
        refund_and_slash(ctx, SlashReason::InvalidFill)
    }

    /// Refunds a claimed intent the solver failed to settle by `fill_deadline + settlement_grace`,
    /// slashing its bond to the user. Permissionless.
    pub fn refund_claimed(ctx: Context<RefundAndSlash>) -> Result<()> {
        let intent = &ctx.accounts.intent;
        require!(
            intent.status == IntentStatus::Claimed,
            EscrowError::InvalidStatus
        );
        let available_at = intent.order.fill_deadline + ctx.accounts.config.settlement_grace + 1;
        require!(
            Clock::get()?.unix_timestamp >= available_at,
            EscrowError::RefundNotYetAvailable
        );
        refund_and_slash(ctx, SlashReason::FailedToFill)
    }

    /// Refunds an unclaimed intent after its fill deadline. Permissionless.
    pub fn refund(ctx: Context<Refund>) -> Result<()> {
        let intent = &mut ctx.accounts.intent;
        require!(
            intent.status == IntentStatus::Open,
            EscrowError::InvalidStatus
        );
        require!(
            Clock::get()?.unix_timestamp > intent.order.fill_deadline,
            EscrowError::RefundNotYetAvailable
        );
        intent.status = IntentStatus::Refunded;
        let (intent_id, user, amount) = (
            intent.intent_id,
            intent.order.user,
            intent.order.input_amount,
        );
        ctx.accounts.mint_config.escrowed -= amount;
        emit!(IntentRefunded {
            intent_id,
            user,
            solver_slashed: false
        });
        let bump = ctx.accounts.config.authority_bump;
        pay_out(
            &ctx.accounts.vault,
            &ctx.accounts.user_token,
            &ctx.accounts.mint,
            &ctx.accounts.authority,
            &ctx.accounts.token_program,
            bump,
            amount,
        )
    }

    /// The user withdraws an intent nobody has claimed yet.
    pub fn cancel(ctx: Context<Cancel>) -> Result<()> {
        let intent = &mut ctx.accounts.intent;
        require!(
            intent.status == IntentStatus::Open,
            EscrowError::InvalidStatus
        );
        intent.status = IntentStatus::Cancelled;
        let (intent_id, amount) = (intent.intent_id, intent.order.input_amount);
        ctx.accounts.mint_config.escrowed -= amount;
        emit!(IntentCancelled { intent_id });
        let bump = ctx.accounts.config.authority_bump;
        pay_out(
            &ctx.accounts.vault,
            &ctx.accounts.user_token,
            &ctx.accounts.mint,
            &ctx.accounts.authority,
            &ctx.accounts.token_program,
            bump,
            amount,
        )
    }
}

// ============================================================================ helpers

fn set_committee(cfg: &mut EscrowConfig, signers: &[[u8; 20]], threshold: u8) {
    cfg.committee = [[0u8; 20]; MAX_SIGNERS];
    cfg.committee[..signers.len()].copy_from_slice(signers);
    cfg.committee_len = signers.len() as u8;
    cfg.threshold = threshold;
    cfg.epoch += 1;
    emit!(CommitteeUpdated {
        epoch: cfg.epoch,
        signers: signers.to_vec(),
        threshold
    });
}

fn clear_pending(cfg: &mut EscrowConfig) {
    cfg.pending_committee = [[0u8; 20]; MAX_SIGNERS];
    cfg.pending_len = 0;
    cfg.pending_threshold = 0;
    cfg.pending_eta = 0;
}

/// Order checks at open time (EVM `_prepareOpen`).
pub fn validate_order(order: &Order, now: i64) -> Result<()> {
    require!(
        order.input_amount > 0 && order.min_output_amount > 0,
        EscrowError::ZeroAmount
    );
    require!(
        order.recipient != [0u8; 32] && order.output_token != [0u8; 32],
        EscrowError::ZeroAddress
    );
    require!(now <= order.open_deadline, EscrowError::OpenDeadlinePassed);
    require!(
        order.fill_deadline > now
            && order.fill_deadline <= now + MAX_FILL_WINDOW
            && order.open_deadline <= order.fill_deadline,
        EscrowError::InvalidFillDeadline
    );
    Ok(())
}

/// The attestation must be for this intent, this escrow and the claiming solver.
fn check_attestation_target(intent: &Intent, fill: &Fill) -> Result<()> {
    require!(
        fill.intent_id == intent.intent_id
            && fill.escrow == crate::ID
            && fill.solver == intent.solver,
        EscrowError::WrongAttestationTarget
    );
    Ok(())
}

fn pay_out<'info>(
    vault: &Account<'info, anchor_spl::token::TokenAccount>,
    to: &Account<'info, anchor_spl::token::TokenAccount>,
    mint: &Account<'info, anchor_spl::token::Mint>,
    authority: &UncheckedAccount<'info>,
    token_program: &Program<'info, anchor_spl::token::Token>,
    authority_bump: u8,
    amount: u64,
) -> Result<()> {
    let seeds: &[&[u8]] = &[AUTHORITY_SEED, &[authority_bump]];
    token::transfer_checked(
        CpiContext::new_with_signer(
            token_program.key(),
            TransferChecked {
                from: vault.to_account_info(),
                mint: mint.to_account_info(),
                to: to.to_account_info(),
                authority: authority.to_account_info(),
            },
            &[seeds],
        ),
        amount,
        mint.decimals,
    )
}

fn refund_and_slash(ctx: Context<RefundAndSlash>, reason: SlashReason) -> Result<()> {
    let intent = &mut ctx.accounts.intent;
    intent.status = IntentStatus::Refunded;
    let (intent_id, user, amount) = (
        intent.intent_id,
        intent.order.user,
        intent.order.input_amount,
    );
    ctx.accounts.mint_config.escrowed -= amount;
    emit!(IntentRefunded {
        intent_id,
        user,
        solver_slashed: true
    });

    let bump = ctx.accounts.config.authority_bump;
    pay_out(
        &ctx.accounts.vault,
        &ctx.accounts.user_token,
        &ctx.accounts.mint,
        &ctx.accounts.authority,
        &ctx.accounts.token_program,
        bump,
        amount,
    )?;
    let seeds: &[&[u8]] = &[AUTHORITY_SEED, &[bump]];
    solver_registry::cpi::slash(
        CpiContext::new_with_signer(
            solver_registry::ID,
            solver_registry::cpi::accounts::Slash {
                escrow_authority: ctx.accounts.authority.to_account_info(),
                config: ctx.accounts.registry_config.to_account_info(),
                solver: ctx.accounts.registry_solver.to_account_info(),
                bond: ctx.accounts.bond.to_account_info(),
                solver_authority: ctx.accounts.solver_authority.to_account_info(),
                recipient_token: ctx.accounts.user_stake_token.to_account_info(),
                vault: ctx.accounts.registry_vault.to_account_info(),
                stake_mint: ctx.accounts.stake_mint.to_account_info(),
                token_program: ctx.accounts.token_program.to_account_info(),
            },
            &[seeds],
        ),
        intent_id,
        reason,
    )
}
