//! HyperMesh solver registry (Solana). Mirrors `contracts/evm/src/solvers/SolverRegistry.sol`.
//!
//! Solvers stake `stake_mint`; claiming an intent (via the bound escrow program) locks
//! `bond_per_intent` of free stake in a per-intent `Bond` account. The bond is released on a
//! valid settlement or slashed to the affected user on objective failure (docs/specs/slashing.md).
//! Only the escrow program's authority PDA (bound once) may lock, release or slash.
#![allow(unexpected_cfgs)]

use anchor_lang::prelude::*;
use anchor_spl::token::{self, Mint, Token, TokenAccount, TransferChecked};

declare_id!("3HX78ttUnDAA2xG7BtXCYeUbuwPXCkdNN1nRhC7we8TX");

pub const CONFIG_SEED: &[u8] = b"registry";
pub const VAULT_SEED: &[u8] = b"stake_vault";
pub const SOLVER_SEED: &[u8] = b"solver";
pub const BOND_SEED: &[u8] = b"bond";
/// Upper bound on the withdrawal cooldown, matching the EVM registry.
pub const MAX_COOLDOWN: i64 = 30 * 24 * 60 * 60;

#[program]
pub mod solver_registry {
    use super::*;

    /// Creates the registry. Only the program's upgrade authority may call it (prevents
    /// initialization front-running).
    pub fn initialize(
        ctx: Context<Initialize>,
        min_stake: u64,
        bond_per_intent: u64,
        withdrawal_cooldown: i64,
    ) -> Result<()> {
        require!(bond_per_intent > 0, RegistryError::InvalidConfig);
        require!(min_stake >= bond_per_intent, RegistryError::InvalidConfig);
        require!(
            (0..=MAX_COOLDOWN).contains(&withdrawal_cooldown),
            RegistryError::InvalidConfig
        );
        let cfg = &mut ctx.accounts.config;
        cfg.admin = ctx.accounts.admin.key();
        cfg.stake_mint = ctx.accounts.stake_mint.key();
        cfg.min_stake = min_stake;
        cfg.bond_per_intent = bond_per_intent;
        cfg.withdrawal_cooldown = withdrawal_cooldown;
        cfg.escrow_authority = Pubkey::default();
        cfg.bump = ctx.bumps.config;
        cfg.vault_bump = ctx.bumps.vault;
        Ok(())
    }

    /// Binds the escrow program's authority PDA. One-time, admin only.
    pub fn bind_escrow(ctx: Context<AdminOnly>, escrow_authority: Pubkey) -> Result<()> {
        let cfg = &mut ctx.accounts.config;
        require_keys_neq!(
            escrow_authority,
            Pubkey::default(),
            RegistryError::ZeroAddress
        );
        require_keys_eq!(
            cfg.escrow_authority,
            Pubkey::default(),
            RegistryError::EscrowAlreadyBound
        );
        cfg.escrow_authority = escrow_authority;
        emit!(EscrowBound { escrow_authority });
        Ok(())
    }

    /// Registers the signer as a solver with an initial stake of at least `min_stake`.
    pub fn register(ctx: Context<Register>, amount: u64) -> Result<()> {
        require!(
            amount >= ctx.accounts.config.min_stake,
            RegistryError::StakeBelowMinimum
        );
        let s = &mut ctx.accounts.solver;
        s.authority = ctx.accounts.authority.key();
        s.bump = ctx.bumps.solver;
        s.stake = amount;
        emit!(SolverRegistered {
            solver: s.authority,
            stake: amount
        });
        transfer_in(
            &ctx.accounts.authority_token,
            &ctx.accounts.vault,
            &ctx.accounts.stake_mint,
            &ctx.accounts.authority,
            &ctx.accounts.token_program,
            amount,
        )
    }

    /// Adds stake to an existing registration.
    pub fn add_stake(ctx: Context<AddStake>, amount: u64) -> Result<()> {
        require!(amount > 0, RegistryError::ZeroAmount);
        let s = &mut ctx.accounts.solver;
        s.stake = s.stake.checked_add(amount).ok_or(RegistryError::Overflow)?;
        emit!(StakeAdded {
            solver: s.authority,
            amount,
            stake: s.stake
        });
        transfer_in(
            &ctx.accounts.authority_token,
            &ctx.accounts.vault,
            &ctx.accounts.stake_mint,
            &ctx.accounts.authority,
            &ctx.accounts.token_program,
            amount,
        )
    }

    /// Moves free (unlocked) stake into a pending withdrawal and restarts the cooldown.
    pub fn request_withdrawal(ctx: Context<SolverOnly>, amount: u64) -> Result<()> {
        require!(amount > 0, RegistryError::ZeroAmount);
        let cooldown = ctx.accounts.config.withdrawal_cooldown;
        let s = &mut ctx.accounts.solver;
        let free = s.stake - s.locked;
        require!(amount <= free, RegistryError::InsufficientFreeStake);
        s.stake -= amount;
        s.pending_withdrawal = s
            .pending_withdrawal
            .checked_add(amount)
            .ok_or(RegistryError::Overflow)?;
        s.withdrawable_at = Clock::get()?.unix_timestamp + cooldown;
        emit!(WithdrawalRequested {
            solver: s.authority,
            amount,
            withdrawable_at: s.withdrawable_at
        });
        Ok(())
    }

    /// Withdraws the whole pending amount once the cooldown has elapsed.
    pub fn withdraw(ctx: Context<Withdraw>) -> Result<()> {
        let s = &mut ctx.accounts.solver;
        let amount = s.pending_withdrawal;
        require!(amount > 0, RegistryError::NothingToWithdraw);
        require!(
            Clock::get()?.unix_timestamp >= s.withdrawable_at,
            RegistryError::WithdrawalNotReady
        );
        s.pending_withdrawal = 0;
        emit!(Withdrawn {
            solver: s.authority,
            amount
        });
        let cfg = &ctx.accounts.config;
        transfer_out(
            &ctx.accounts.vault,
            &ctx.accounts.authority_token,
            &ctx.accounts.stake_mint,
            cfg,
            &ctx.accounts.token_program,
            amount,
        )
    }

    /// Locks one bond for `intent_id`. Escrow authority only.
    pub fn lock_bond(ctx: Context<LockBond>, intent_id: [u8; 32]) -> Result<()> {
        let cfg = &ctx.accounts.config;
        let (min_stake, bond_amount) = (cfg.min_stake, cfg.bond_per_intent);
        let s = &mut ctx.accounts.solver;
        require!(s.stake >= min_stake, RegistryError::StakeBelowMinimum);
        require!(
            s.stake - s.locked >= bond_amount,
            RegistryError::InsufficientFreeStake
        );
        s.locked += bond_amount;
        let b = &mut ctx.accounts.bond;
        b.solver = s.authority;
        b.intent_id = intent_id;
        b.amount = bond_amount;
        b.bump = ctx.bumps.bond;
        emit!(BondLocked {
            solver: s.authority,
            intent_id,
            amount: bond_amount
        });
        Ok(())
    }

    /// Releases the bond after a valid settlement. Escrow authority only.
    pub fn release_bond(ctx: Context<ReleaseBond>, intent_id: [u8; 32]) -> Result<()> {
        let amount = ctx.accounts.bond.amount;
        let s = &mut ctx.accounts.solver;
        s.locked -= amount;
        s.successful_fills = s.successful_fills.saturating_add(1);
        emit!(BondReleased {
            solver: s.authority,
            intent_id,
            amount
        });
        Ok(())
    }

    /// Slashes the bond to `recipient_token` (the affected user's stake-mint account).
    /// Escrow authority only; the escrow decides when the objective condition holds.
    pub fn slash(ctx: Context<Slash>, intent_id: [u8; 32], reason: SlashReason) -> Result<()> {
        let amount = ctx.accounts.bond.amount;
        let s = &mut ctx.accounts.solver;
        s.locked -= amount;
        s.stake -= amount;
        s.slashes = s.slashes.saturating_add(1);
        emit!(Slashed {
            solver: s.authority,
            intent_id,
            amount,
            recipient: ctx.accounts.recipient_token.owner,
            reason
        });
        let cfg = &ctx.accounts.config;
        transfer_out(
            &ctx.accounts.vault,
            &ctx.accounts.recipient_token,
            &ctx.accounts.stake_mint,
            cfg,
            &ctx.accounts.token_program,
            amount,
        )
    }
}

fn transfer_in<'info>(
    from: &Account<'info, TokenAccount>,
    vault: &Account<'info, TokenAccount>,
    mint: &Account<'info, Mint>,
    authority: &Signer<'info>,
    token_program: &Program<'info, Token>,
    amount: u64,
) -> Result<()> {
    token::transfer_checked(
        CpiContext::new(
            token_program.key(),
            TransferChecked {
                from: from.to_account_info(),
                mint: mint.to_account_info(),
                to: vault.to_account_info(),
                authority: authority.to_account_info(),
            },
        ),
        amount,
        mint.decimals,
    )
}

fn transfer_out<'info>(
    vault: &Account<'info, TokenAccount>,
    to: &Account<'info, TokenAccount>,
    mint: &Account<'info, Mint>,
    cfg: &Account<'info, RegistryConfig>,
    token_program: &Program<'info, Token>,
    amount: u64,
) -> Result<()> {
    let seeds: &[&[u8]] = &[CONFIG_SEED, &[cfg.bump]];
    token::transfer_checked(
        CpiContext::new_with_signer(
            token_program.key(),
            TransferChecked {
                from: vault.to_account_info(),
                mint: mint.to_account_info(),
                to: to.to_account_info(),
                authority: cfg.to_account_info(),
            },
            &[seeds],
        ),
        amount,
        mint.decimals,
    )
}

// ============================================================================ state

#[account]
#[derive(InitSpace)]
pub struct RegistryConfig {
    pub admin: Pubkey,
    pub stake_mint: Pubkey,
    pub min_stake: u64,
    pub bond_per_intent: u64,
    pub withdrawal_cooldown: i64,
    /// Escrow program authority PDA allowed to lock/release/slash. Default = unbound.
    pub escrow_authority: Pubkey,
    pub bump: u8,
    pub vault_bump: u8,
}

#[account]
#[derive(InitSpace)]
pub struct Solver {
    pub authority: Pubkey,
    /// Total staked (includes locked bonds; excludes pending withdrawals).
    pub stake: u64,
    pub locked: u64,
    pub pending_withdrawal: u64,
    pub withdrawable_at: i64,
    pub successful_fills: u32,
    pub slashes: u32,
    pub bump: u8,
}

#[account]
#[derive(InitSpace)]
pub struct Bond {
    pub solver: Pubkey,
    pub intent_id: [u8; 32],
    pub amount: u64,
    pub bump: u8,
}

#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum SlashReason {
    FailedToFill,
    InvalidFill,
}

// ============================================================================ accounts

#[derive(Accounts)]
pub struct Initialize<'info> {
    #[account(mut)]
    pub admin: Signer<'info>,
    #[account(init, payer = admin, space = 8 + RegistryConfig::INIT_SPACE, seeds = [CONFIG_SEED], bump)]
    pub config: Account<'info, RegistryConfig>,
    pub stake_mint: Account<'info, Mint>,
    #[account(
        init, payer = admin, seeds = [VAULT_SEED], bump,
        token::mint = stake_mint, token::authority = config,
    )]
    pub vault: Account<'info, TokenAccount>,
    #[account(constraint = program.programdata_address()? == Some(program_data.key()) @ RegistryError::NotUpgradeAuthority)]
    pub program: Program<'info, crate::program::SolverRegistry>,
    #[account(constraint = program_data.upgrade_authority_address == Some(admin.key()) @ RegistryError::NotUpgradeAuthority)]
    pub program_data: Account<'info, ProgramData>,
    pub token_program: Program<'info, Token>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct AdminOnly<'info> {
    pub admin: Signer<'info>,
    #[account(mut, seeds = [CONFIG_SEED], bump = config.bump, has_one = admin @ RegistryError::NotAdmin)]
    pub config: Account<'info, RegistryConfig>,
}

#[derive(Accounts)]
pub struct Register<'info> {
    #[account(mut)]
    pub authority: Signer<'info>,
    #[account(seeds = [CONFIG_SEED], bump = config.bump, has_one = stake_mint)]
    pub config: Account<'info, RegistryConfig>,
    #[account(
        init, payer = authority, space = 8 + Solver::INIT_SPACE,
        seeds = [SOLVER_SEED, authority.key().as_ref()], bump,
    )]
    pub solver: Account<'info, Solver>,
    #[account(mut, token::mint = stake_mint, token::authority = authority)]
    pub authority_token: Account<'info, TokenAccount>,
    #[account(mut, seeds = [VAULT_SEED], bump = config.vault_bump)]
    pub vault: Account<'info, TokenAccount>,
    pub stake_mint: Account<'info, Mint>,
    pub token_program: Program<'info, Token>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct AddStake<'info> {
    pub authority: Signer<'info>,
    #[account(seeds = [CONFIG_SEED], bump = config.bump, has_one = stake_mint)]
    pub config: Account<'info, RegistryConfig>,
    #[account(mut, seeds = [SOLVER_SEED, authority.key().as_ref()], bump = solver.bump, has_one = authority)]
    pub solver: Account<'info, Solver>,
    #[account(mut, token::mint = stake_mint, token::authority = authority)]
    pub authority_token: Account<'info, TokenAccount>,
    #[account(mut, seeds = [VAULT_SEED], bump = config.vault_bump)]
    pub vault: Account<'info, TokenAccount>,
    pub stake_mint: Account<'info, Mint>,
    pub token_program: Program<'info, Token>,
}

#[derive(Accounts)]
pub struct SolverOnly<'info> {
    pub authority: Signer<'info>,
    #[account(seeds = [CONFIG_SEED], bump = config.bump)]
    pub config: Account<'info, RegistryConfig>,
    #[account(mut, seeds = [SOLVER_SEED, authority.key().as_ref()], bump = solver.bump, has_one = authority)]
    pub solver: Account<'info, Solver>,
}

#[derive(Accounts)]
pub struct Withdraw<'info> {
    pub authority: Signer<'info>,
    #[account(seeds = [CONFIG_SEED], bump = config.bump, has_one = stake_mint)]
    pub config: Account<'info, RegistryConfig>,
    #[account(mut, seeds = [SOLVER_SEED, authority.key().as_ref()], bump = solver.bump, has_one = authority)]
    pub solver: Account<'info, Solver>,
    #[account(mut, token::mint = stake_mint, token::authority = authority)]
    pub authority_token: Account<'info, TokenAccount>,
    #[account(mut, seeds = [VAULT_SEED], bump = config.vault_bump)]
    pub vault: Account<'info, TokenAccount>,
    pub stake_mint: Account<'info, Mint>,
    pub token_program: Program<'info, Token>,
}

#[derive(Accounts)]
#[instruction(intent_id: [u8; 32])]
pub struct LockBond<'info> {
    /// Escrow program authority PDA (signs via CPI).
    #[account(address = config.escrow_authority @ RegistryError::OnlyEscrow)]
    pub escrow_authority: Signer<'info>,
    /// The claiming solver; signs the claim transaction and pays the bond account rent.
    #[account(mut)]
    pub solver_authority: Signer<'info>,
    #[account(seeds = [CONFIG_SEED], bump = config.bump)]
    pub config: Account<'info, RegistryConfig>,
    #[account(
        mut, seeds = [SOLVER_SEED, solver_authority.key().as_ref()], bump = solver.bump,
        constraint = solver.authority == solver_authority.key() @ RegistryError::NotRegistered,
    )]
    pub solver: Account<'info, Solver>,
    #[account(
        init, payer = solver_authority, space = 8 + Bond::INIT_SPACE,
        seeds = [BOND_SEED, intent_id.as_ref()], bump,
    )]
    pub bond: Account<'info, Bond>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
#[instruction(intent_id: [u8; 32])]
pub struct ReleaseBond<'info> {
    #[account(address = config.escrow_authority @ RegistryError::OnlyEscrow)]
    pub escrow_authority: Signer<'info>,
    #[account(seeds = [CONFIG_SEED], bump = config.bump)]
    pub config: Account<'info, RegistryConfig>,
    #[account(mut, seeds = [SOLVER_SEED, solver.authority.as_ref()], bump = solver.bump)]
    pub solver: Account<'info, Solver>,
    #[account(
        mut, close = solver_authority, seeds = [BOND_SEED, intent_id.as_ref()], bump = bond.bump,
        constraint = bond.solver == solver.authority @ RegistryError::NoBond,
    )]
    pub bond: Account<'info, Bond>,
    /// CHECK: rent receiver for the closed bond; must be the bonded solver.
    #[account(mut, address = solver.authority @ RegistryError::NoBond)]
    pub solver_authority: UncheckedAccount<'info>,
}

#[derive(Accounts)]
#[instruction(intent_id: [u8; 32])]
pub struct Slash<'info> {
    #[account(address = config.escrow_authority @ RegistryError::OnlyEscrow)]
    pub escrow_authority: Signer<'info>,
    #[account(seeds = [CONFIG_SEED], bump = config.bump, has_one = stake_mint)]
    pub config: Account<'info, RegistryConfig>,
    #[account(mut, seeds = [SOLVER_SEED, solver.authority.as_ref()], bump = solver.bump)]
    pub solver: Account<'info, Solver>,
    #[account(
        mut, close = solver_authority, seeds = [BOND_SEED, intent_id.as_ref()], bump = bond.bump,
        constraint = bond.solver == solver.authority @ RegistryError::NoBond,
    )]
    pub bond: Account<'info, Bond>,
    /// CHECK: rent receiver for the closed bond; must be the bonded solver.
    #[account(mut, address = solver.authority @ RegistryError::NoBond)]
    pub solver_authority: UncheckedAccount<'info>,
    #[account(mut, token::mint = stake_mint)]
    pub recipient_token: Account<'info, TokenAccount>,
    #[account(mut, seeds = [VAULT_SEED], bump = config.vault_bump)]
    pub vault: Account<'info, TokenAccount>,
    pub stake_mint: Account<'info, Mint>,
    pub token_program: Program<'info, Token>,
}

// ============================================================================ events / errors

#[event]
pub struct EscrowBound {
    pub escrow_authority: Pubkey,
}
#[event]
pub struct SolverRegistered {
    pub solver: Pubkey,
    pub stake: u64,
}
#[event]
pub struct StakeAdded {
    pub solver: Pubkey,
    pub amount: u64,
    pub stake: u64,
}
#[event]
pub struct WithdrawalRequested {
    pub solver: Pubkey,
    pub amount: u64,
    pub withdrawable_at: i64,
}
#[event]
pub struct Withdrawn {
    pub solver: Pubkey,
    pub amount: u64,
}
#[event]
pub struct BondLocked {
    pub solver: Pubkey,
    pub intent_id: [u8; 32],
    pub amount: u64,
}
#[event]
pub struct BondReleased {
    pub solver: Pubkey,
    pub intent_id: [u8; 32],
    pub amount: u64,
}
#[event]
pub struct Slashed {
    pub solver: Pubkey,
    pub intent_id: [u8; 32],
    pub amount: u64,
    pub recipient: Pubkey,
    pub reason: SlashReason,
}

#[error_code]
pub enum RegistryError {
    #[msg("invalid configuration")]
    InvalidConfig,
    #[msg("signer is not the program upgrade authority")]
    NotUpgradeAuthority,
    #[msg("signer is not the admin")]
    NotAdmin,
    #[msg("zero address")]
    ZeroAddress,
    #[msg("escrow already bound")]
    EscrowAlreadyBound,
    #[msg("only the bound escrow may call this")]
    OnlyEscrow,
    #[msg("stake below minimum")]
    StakeBelowMinimum,
    #[msg("insufficient free stake")]
    InsufficientFreeStake,
    #[msg("zero amount")]
    ZeroAmount,
    #[msg("withdrawal cooldown not elapsed")]
    WithdrawalNotReady,
    #[msg("nothing to withdraw")]
    NothingToWithdraw,
    #[msg("solver not registered")]
    NotRegistered,
    #[msg("no bond for this intent and solver")]
    NoBond,
    #[msg("arithmetic overflow")]
    Overflow,
}
