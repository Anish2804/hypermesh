//! Account validation for every instruction (checklist: docs/security/solana-account-validation.md).

use anchor_lang::prelude::*;
use anchor_spl::token::{Mint, Token, TokenAccount};
use solver_registry::program::SolverRegistry;

use crate::error::EscrowError;
use crate::state::*;

#[derive(Accounts)]
pub struct Initialize<'info> {
    #[account(mut)]
    pub admin: Signer<'info>,
    #[account(init, payer = admin, space = 8 + EscrowConfig::INIT_SPACE, seeds = [CONFIG_SEED], bump)]
    pub config: Box<Account<'info, EscrowConfig>>,
    /// CHECK: signing-only PDA (no data); address fixed by seeds.
    #[account(seeds = [AUTHORITY_SEED], bump)]
    pub authority: UncheckedAccount<'info>,
    #[account(constraint = program.programdata_address()? == Some(program_data.key()) @ EscrowError::NotUpgradeAuthority)]
    pub program: Program<'info, crate::program::IntentEscrow>,
    #[account(constraint = program_data.upgrade_authority_address == Some(admin.key()) @ EscrowError::NotUpgradeAuthority)]
    pub program_data: Account<'info, ProgramData>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct AdminConfig<'info> {
    pub admin: Signer<'info>,
    #[account(mut, seeds = [CONFIG_SEED], bump = config.bump, has_one = admin @ EscrowError::NotAdmin)]
    pub config: Box<Account<'info, EscrowConfig>>,
}

#[derive(Accounts)]
pub struct AcceptAdmin<'info> {
    pub pending_admin: Signer<'info>,
    #[account(
        mut, seeds = [CONFIG_SEED], bump = config.bump,
        constraint = config.pending_admin == pending_admin.key() @ EscrowError::NotPendingAdmin,
    )]
    pub config: Box<Account<'info, EscrowConfig>>,
}

#[derive(Accounts)]
pub struct ExecuteCommittee<'info> {
    #[account(mut, seeds = [CONFIG_SEED], bump = config.bump)]
    pub config: Box<Account<'info, EscrowConfig>>,
}

#[derive(Accounts)]
pub struct SetMint<'info> {
    #[account(mut)]
    pub admin: Signer<'info>,
    #[account(seeds = [CONFIG_SEED], bump = config.bump, has_one = admin @ EscrowError::NotAdmin)]
    pub config: Box<Account<'info, EscrowConfig>>,
    pub mint: Account<'info, Mint>,
    #[account(
        init_if_needed, payer = admin, space = 8 + MintConfig::INIT_SPACE,
        seeds = [MINT_SEED, mint.key().as_ref()], bump,
    )]
    pub mint_config: Account<'info, MintConfig>,
    #[account(
        init_if_needed, payer = admin, seeds = [VAULT_SEED, mint.key().as_ref()], bump,
        token::mint = mint, token::authority = authority,
    )]
    pub vault: Account<'info, TokenAccount>,
    /// CHECK: signing-only PDA.
    #[account(seeds = [AUTHORITY_SEED], bump = config.authority_bump)]
    pub authority: UncheckedAccount<'info>,
    pub token_program: Program<'info, Token>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
#[instruction(domain: u64)]
pub struct SetDomain<'info> {
    #[account(mut)]
    pub admin: Signer<'info>,
    #[account(seeds = [CONFIG_SEED], bump = config.bump, has_one = admin @ EscrowError::NotAdmin)]
    pub config: Box<Account<'info, EscrowConfig>>,
    #[account(
        init_if_needed, payer = admin, space = 8 + DomainConfig::INIT_SPACE,
        seeds = [DOMAIN_SEED, &domain.to_le_bytes()], bump,
    )]
    pub domain_config: Account<'info, DomainConfig>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
#[instruction(order: Order, intent_id: [u8; 32])]
pub struct Open<'info> {
    /// Pays the intent account rent (may be a relayer).
    #[account(mut)]
    pub payer: Signer<'info>,
    #[account(address = order.user @ EscrowError::NotUser)]
    pub user: Signer<'info>,
    #[account(seeds = [CONFIG_SEED], bump = config.bump)]
    pub config: Box<Account<'info, EscrowConfig>>,
    #[account(
        mut, seeds = [MINT_SEED, order.input_mint.as_ref()], bump = mint_config.bump,
        constraint = mint_config.enabled @ EscrowError::TokenNotAllowed,
    )]
    pub mint_config: Box<Account<'info, MintConfig>>,
    #[account(
        seeds = [DOMAIN_SEED, &order.destination_domain.to_le_bytes()], bump = domain_config.bump,
        constraint = domain_config.supported @ EscrowError::DomainNotSupported,
    )]
    pub domain_config: Account<'info, DomainConfig>,
    #[account(
        init, payer = payer, space = 8 + Intent::INIT_SPACE,
        seeds = [INTENT_SEED, intent_id.as_ref()], bump,
    )]
    pub intent: Box<Account<'info, Intent>>,
    #[account(mut, token::mint = mint, token::authority = user)]
    pub user_token: Box<Account<'info, TokenAccount>>,
    #[account(mut, seeds = [VAULT_SEED, mint.key().as_ref()], bump = mint_config.vault_bump)]
    pub vault: Box<Account<'info, TokenAccount>>,
    #[account(address = order.input_mint @ EscrowError::TokenNotAllowed)]
    pub mint: Box<Account<'info, Mint>>,
    pub token_program: Program<'info, Token>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct Claim<'info> {
    #[account(mut)]
    pub solver: Signer<'info>,
    #[account(seeds = [CONFIG_SEED], bump = config.bump)]
    pub config: Box<Account<'info, EscrowConfig>>,
    #[account(mut, seeds = [INTENT_SEED, intent.intent_id.as_ref()], bump = intent.bump)]
    pub intent: Box<Account<'info, Intent>>,
    /// CHECK: signing-only PDA.
    #[account(seeds = [AUTHORITY_SEED], bump = config.authority_bump)]
    pub authority: UncheckedAccount<'info>,
    /// CHECK: registry config PDA; validated by solver_registry (seeds) during the CPI.
    pub registry_config: UncheckedAccount<'info>,
    /// CHECK: solver PDA in the registry; validated by solver_registry (seeds + authority).
    #[account(mut)]
    pub registry_solver: UncheckedAccount<'info>,
    /// CHECK: bond PDA created by solver_registry (seeds = [bond, intent_id]).
    #[account(mut)]
    pub bond: UncheckedAccount<'info>,
    pub registry_program: Program<'info, SolverRegistry>,
    pub system_program: Program<'info, System>,
}

/// Accounts shared by every path that moves the escrowed input out of the vault.
#[derive(Accounts)]
pub struct Settle<'info> {
    pub caller: Signer<'info>,
    #[account(seeds = [CONFIG_SEED], bump = config.bump)]
    pub config: Box<Account<'info, EscrowConfig>>,
    #[account(mut, seeds = [INTENT_SEED, intent.intent_id.as_ref()], bump = intent.bump)]
    pub intent: Box<Account<'info, Intent>>,
    #[account(mut, seeds = [MINT_SEED, intent.order.input_mint.as_ref()], bump = mint_config.bump)]
    pub mint_config: Box<Account<'info, MintConfig>>,
    #[account(mut, seeds = [VAULT_SEED, intent.order.input_mint.as_ref()], bump = mint_config.vault_bump)]
    pub vault: Box<Account<'info, TokenAccount>>,
    /// Payout account: any token account of the input mint owned by the claiming solver.
    #[account(mut, token::mint = mint, constraint = solver_token.owner == intent.solver @ EscrowError::WrongAttestationTarget)]
    pub solver_token: Box<Account<'info, TokenAccount>>,
    #[account(address = intent.order.input_mint)]
    pub mint: Box<Account<'info, Mint>>,
    /// CHECK: signing-only PDA.
    #[account(seeds = [AUTHORITY_SEED], bump = config.authority_bump)]
    pub authority: UncheckedAccount<'info>,
    /// CHECK: validated by solver_registry during the CPI.
    pub registry_config: UncheckedAccount<'info>,
    /// CHECK: validated by solver_registry during the CPI.
    #[account(mut)]
    pub registry_solver: UncheckedAccount<'info>,
    /// CHECK: validated by solver_registry during the CPI.
    #[account(mut)]
    pub bond: UncheckedAccount<'info>,
    /// CHECK: receives the closed bond's rent; must be the claiming solver.
    #[account(mut, address = intent.solver @ EscrowError::WrongAttestationTarget)]
    pub solver_authority: UncheckedAccount<'info>,
    pub registry_program: Program<'info, SolverRegistry>,
    pub token_program: Program<'info, Token>,
}

#[derive(Accounts)]
pub struct Cancel<'info> {
    #[account(address = intent.order.user @ EscrowError::NotUser)]
    pub user: Signer<'info>,
    #[account(seeds = [CONFIG_SEED], bump = config.bump)]
    pub config: Box<Account<'info, EscrowConfig>>,
    #[account(mut, seeds = [INTENT_SEED, intent.intent_id.as_ref()], bump = intent.bump)]
    pub intent: Box<Account<'info, Intent>>,
    #[account(mut, seeds = [MINT_SEED, intent.order.input_mint.as_ref()], bump = mint_config.bump)]
    pub mint_config: Box<Account<'info, MintConfig>>,
    #[account(mut, seeds = [VAULT_SEED, intent.order.input_mint.as_ref()], bump = mint_config.vault_bump)]
    pub vault: Box<Account<'info, TokenAccount>>,
    /// Any token account of the input mint owned by the user.
    #[account(mut, token::mint = mint, token::authority = intent.order.user)]
    pub user_token: Box<Account<'info, TokenAccount>>,
    #[account(address = intent.order.input_mint)]
    pub mint: Box<Account<'info, Mint>>,
    /// CHECK: signing-only PDA.
    #[account(seeds = [AUTHORITY_SEED], bump = config.authority_bump)]
    pub authority: UncheckedAccount<'info>,
    pub token_program: Program<'info, Token>,
}

/// Permissionless refund of an unclaimed intent after its fill deadline.
#[derive(Accounts)]
pub struct Refund<'info> {
    pub caller: Signer<'info>,
    #[account(seeds = [CONFIG_SEED], bump = config.bump)]
    pub config: Box<Account<'info, EscrowConfig>>,
    #[account(mut, seeds = [INTENT_SEED, intent.intent_id.as_ref()], bump = intent.bump)]
    pub intent: Box<Account<'info, Intent>>,
    #[account(mut, seeds = [MINT_SEED, intent.order.input_mint.as_ref()], bump = mint_config.bump)]
    pub mint_config: Box<Account<'info, MintConfig>>,
    #[account(mut, seeds = [VAULT_SEED, intent.order.input_mint.as_ref()], bump = mint_config.vault_bump)]
    pub vault: Box<Account<'info, TokenAccount>>,
    #[account(mut, token::mint = mint, token::authority = intent.order.user)]
    pub user_token: Box<Account<'info, TokenAccount>>,
    #[account(address = intent.order.input_mint)]
    pub mint: Box<Account<'info, Mint>>,
    /// CHECK: signing-only PDA.
    #[account(seeds = [AUTHORITY_SEED], bump = config.authority_bump)]
    pub authority: UncheckedAccount<'info>,
    pub token_program: Program<'info, Token>,
}

/// Refund paths that also slash the claiming solver's bond to the user
/// (`refund_claimed` after deadline + grace, `report_invalid_fill` on an attested bad fill).
#[derive(Accounts)]
pub struct RefundAndSlash<'info> {
    pub caller: Signer<'info>,
    #[account(seeds = [CONFIG_SEED], bump = config.bump)]
    pub config: Box<Account<'info, EscrowConfig>>,
    #[account(mut, seeds = [INTENT_SEED, intent.intent_id.as_ref()], bump = intent.bump)]
    pub intent: Box<Account<'info, Intent>>,
    #[account(mut, seeds = [MINT_SEED, intent.order.input_mint.as_ref()], bump = mint_config.bump)]
    pub mint_config: Box<Account<'info, MintConfig>>,
    #[account(mut, seeds = [VAULT_SEED, intent.order.input_mint.as_ref()], bump = mint_config.vault_bump)]
    pub vault: Box<Account<'info, TokenAccount>>,
    #[account(mut, token::mint = mint, token::authority = intent.order.user)]
    pub user_token: Box<Account<'info, TokenAccount>>,
    #[account(address = intent.order.input_mint)]
    pub mint: Box<Account<'info, Mint>>,
    /// Slash recipient: a stake-mint token account owned by the user (mint checked by the registry).
    /// `dup`: when the stake mint equals the input mint this may be the same account as `user_token`.
    #[account(mut, dup, token::authority = intent.order.user)]
    pub user_stake_token: Box<Account<'info, TokenAccount>>,
    /// CHECK: stake mint; validated by solver_registry (`has_one = stake_mint`).
    pub stake_mint: UncheckedAccount<'info>,
    /// CHECK: signing-only PDA.
    #[account(seeds = [AUTHORITY_SEED], bump = config.authority_bump)]
    pub authority: UncheckedAccount<'info>,
    /// CHECK: validated by solver_registry during the CPI.
    pub registry_config: UncheckedAccount<'info>,
    /// CHECK: validated by solver_registry during the CPI.
    #[account(mut)]
    pub registry_solver: UncheckedAccount<'info>,
    /// CHECK: validated by solver_registry during the CPI.
    #[account(mut)]
    pub bond: UncheckedAccount<'info>,
    /// CHECK: validated by solver_registry during the CPI.
    #[account(mut)]
    pub registry_vault: UncheckedAccount<'info>,
    /// CHECK: receives the closed bond's rent; must be the claiming solver.
    #[account(mut, address = intent.solver @ EscrowError::WrongAttestationTarget)]
    pub solver_authority: UncheckedAccount<'info>,
    pub registry_program: Program<'info, SolverRegistry>,
    pub token_program: Program<'info, Token>,
}
