//! Pinocchio implementation of the HyperMesh escrow `open` instruction.
//!
//! Purpose: a like-for-like compute-unit comparison with the Anchor `intent_escrow::open`
//! (docs/BENCHMARKS.md, "Solana CU: Anchor vs Pinocchio"). It accepts the same instruction data
//! (Anchor discriminator + borsh `Order` + intent id), the same account list in the same order,
//! performs the same checks, writes byte-identical account layouts (Anchor discriminators +
//! borsh), emits the same `IntentOpened` event, and does the same token CPI and balance-delta
//! check. It is **not** part of the production flow: its config/mint/domain accounts must be
//! owned by this program, so it runs against its own fixture (see tests `cu.rs`).
#![allow(unexpected_cfgs)]

use pinocchio::error::ProgramError;
#[cfg(target_os = "solana")]
use pinocchio::{AccountView, Address, ProgramResult};

pinocchio::address::declare_id!("8EARpjdBe2pnDwedmwteBca5hBB1dtk73nvzN3hgLAW5");

// Anchor discriminators: sha256("account:<Name>")[..8], sha256("global:open")[..8],
// sha256("event:IntentOpened")[..8]. A host test asserts they equal the Anchor-generated ones.
pub const DISC_CONFIG: [u8; 8] = [138, 174, 227, 187, 239, 148, 1, 44];
pub const DISC_MINT_CONFIG: [u8; 8] = [168, 252, 88, 182, 219, 205, 39, 53];
pub const DISC_DOMAIN_CONFIG: [u8; 8] = [201, 232, 212, 229, 59, 241, 106, 197];
pub const DISC_INTENT: [u8; 8] = [247, 162, 35, 165, 254, 111, 129, 109];
pub const DISC_IX_OPEN: [u8; 8] = [228, 220, 155, 71, 199, 189, 60, 45];
pub const DISC_EVENT_OPENED: [u8; 8] = [138, 14, 44, 106, 146, 137, 132, 137];

pub const ORDER_LEN: usize = 208;
pub const INTENT_LEN: usize = 8 + 32 + ORDER_LEN + 1 + 32 + 1;
#[cfg(target_os = "solana")]
pub const MAX_FILL_WINDOW: i64 = 7 * 24 * 60 * 60;
pub const ORDER_TAG: &[u8] = b"HyperMesh:Order:v1";

// EscrowConfig field offsets (after the 8-byte discriminator; borsh, packed).
#[cfg(target_os = "solana")]
const CFG_PAUSED: usize = 8 + 32 + 32;
#[cfg(target_os = "solana")]
const CFG_ORIGIN: usize = CFG_PAUSED + 1;
#[cfg(target_os = "solana")]
const CFG_BUMP: usize = CFG_ORIGIN + 8 * 4 + 1 + 1 + 320 + 1 + 1 + 320 + 8;
// MintConfig
#[cfg(target_os = "solana")]
const MC_ENABLED: usize = 8 + 32;
#[cfg(target_os = "solana")]
const MC_ESCROWED: usize = MC_ENABLED + 1;
#[cfg(target_os = "solana")]
const MC_BUMP: usize = MC_ESCROWED + 8;
#[cfg(target_os = "solana")]
const MC_VAULT_BUMP: usize = MC_BUMP + 1;
// DomainConfig
#[cfg(target_os = "solana")]
const DC_SUPPORTED: usize = 8 + 8;
#[cfg(target_os = "solana")]
const DC_BUMP: usize = DC_SUPPORTED + 1;
// SPL token layouts
#[cfg(target_os = "solana")]
const TOKEN_ACCOUNT_LEN: usize = 165;
#[cfg(target_os = "solana")]
const MINT_LEN: usize = 82;
#[cfg(target_os = "solana")]
const MINT_DECIMALS: usize = 44;

/// Custom errors use the same numeric codes as the Anchor program (6000 + index).
#[repr(u32)]
pub enum Err {
    Paused = 6004,
    ZeroAmount = 6005,
    ZeroAddress = 6006,
    TokenNotAllowed = 6007,
    DomainNotSupported = 6008,
    OpenDeadlinePassed = 6009,
    InvalidFillDeadline = 6010,
    IntentIdMismatch = 6011,
    UnexpectedTransferAmount = 6012,
    NotUser = 6016,
    Overflow = 6030,
}

impl From<Err> for ProgramError {
    fn from(e: Err) -> Self {
        ProgramError::Custom(e as u32)
    }
}

#[cfg(target_os = "solana")]
mod entry {
    use super::*;
    pinocchio::entrypoint!(process_instruction, 16);
}

#[cfg(target_os = "solana")]
fn rd_u64(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}
#[cfg(target_os = "solana")]
fn rd_i64(b: &[u8], at: usize) -> i64 {
    i64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}
#[cfg(target_os = "solana")]
fn rd_addr(b: &[u8], at: usize) -> Address {
    Address::new_from_array(b[at..at + 32].try_into().unwrap())
}

/// Order offsets inside the borsh encoding (identical to `Order::encode` in the Anchor program).
pub mod order {
    pub const USER: usize = 0;
    pub const INPUT_MINT: usize = 32;
    pub const INPUT_AMOUNT: usize = 64;
    pub const DEST_DOMAIN: usize = 72;
    pub const OUTPUT_TOKEN: usize = 80;
    pub const MIN_OUTPUT: usize = 112;
    pub const RECIPIENT: usize = 120;
    pub const OPEN_DEADLINE: usize = 192;
    pub const FILL_DEADLINE: usize = 200;
}

#[cfg(target_os = "solana")]
#[inline(never)]
pub fn process_instruction(
    program_id: &Address,
    accounts: &mut [AccountView],
    data: &[u8],
) -> ProgramResult {
    if data.len() != 8 + ORDER_LEN + 32 || data[..8] != DISC_IX_OPEN {
        return Err(ProgramError::InvalidInstructionData);
    }
    open(
        program_id,
        accounts,
        &data[8..8 + ORDER_LEN],
        data[8 + ORDER_LEN..].try_into().unwrap(),
    )
}

#[cfg(target_os = "solana")]
#[inline(never)]
fn open(
    program_id: &Address,
    accounts: &mut [AccountView],
    ord: &[u8],
    intent_id: &[u8; 32],
) -> ProgramResult {
    let [payer, user, config, mint_config, domain_config, intent, user_token, vault, mint, token_program, system_program, ..] =
        accounts
    else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };

    // --- signers / programs
    if !payer.is_signer() || !payer.is_writable() || !user.is_signer() {
        return Err(ProgramError::MissingRequiredSignature);
    }
    if user.address() != &rd_addr(ord, order::USER) {
        return Err(Err::NotUser.into());
    }
    if token_program.address() != &pinocchio_token::ID
        || system_program.address() != &pinocchio_system::ID
    {
        return Err(ProgramError::IncorrectProgramId);
    }

    // --- config: owner, discriminator, canonical PDA, not paused
    let origin_domain;
    {
        let c = config.try_borrow()?;
        if !config.owned_by(program_id) || c.len() <= CFG_BUMP || c[..8] != DISC_CONFIG {
            return Err(ProgramError::InvalidAccountData);
        }
        expect_pda(config, &[b"config", &[c[CFG_BUMP]]], program_id)?;
        if c[CFG_PAUSED] != 0 {
            return Err(Err::Paused.into());
        }
        origin_domain = rd_u64(&c, CFG_ORIGIN);
    }

    let input_mint = rd_addr(ord, order::INPUT_MINT);
    let amount = rd_u64(ord, order::INPUT_AMOUNT);
    let dest = rd_u64(ord, order::DEST_DOMAIN);

    // --- intent id = keccak(tag || origin_le || program || order)
    let id = keccak(&[
        ORDER_TAG,
        &origin_domain.to_le_bytes(),
        program_id.as_ref(),
        ord,
    ]);
    if &id != intent_id {
        return Err(Err::IntentIdMismatch.into());
    }
    validate_order(ord)?;

    // --- mint config: PDA, enabled
    let vault_bump;
    {
        let m = mint_config.try_borrow()?;
        if !mint_config.owned_by(program_id)
            || m.len() <= MC_VAULT_BUMP
            || m[..8] != DISC_MINT_CONFIG
        {
            return Err(ProgramError::InvalidAccountData);
        }
        expect_pda(
            mint_config,
            &[b"mint", input_mint.as_ref(), &[m[MC_BUMP]]],
            program_id,
        )?;
        if m[MC_ENABLED] == 0 {
            return Err(Err::TokenNotAllowed.into());
        }
        vault_bump = m[MC_VAULT_BUMP];
    }
    if !mint_config.is_writable() {
        return Err(ProgramError::InvalidAccountData);
    }
    // --- domain config: PDA, supported
    {
        let d = domain_config.try_borrow()?;
        if !domain_config.owned_by(program_id) || d.len() <= DC_BUMP || d[..8] != DISC_DOMAIN_CONFIG
        {
            return Err(ProgramError::InvalidAccountData);
        }
        expect_pda(
            domain_config,
            &[b"domain", &dest.to_le_bytes(), &[d[DC_BUMP]]],
            program_id,
        )?;
        if d[DC_SUPPORTED] == 0 {
            return Err(Err::DomainNotSupported.into());
        }
    }
    // --- mint, user token account, vault
    let decimals = {
        if mint.address() != &input_mint || !mint.owned_by(&pinocchio_token::ID) {
            return Err(Err::TokenNotAllowed.into());
        }
        let m = mint.try_borrow()?;
        if m.len() != MINT_LEN {
            return Err(ProgramError::InvalidAccountData);
        }
        m[MINT_DECIMALS]
    };
    {
        if !user_token.owned_by(&pinocchio_token::ID) {
            return Err(ProgramError::InvalidAccountOwner);
        }
        let t = user_token.try_borrow()?;
        if t.len() != TOKEN_ACCOUNT_LEN
            || rd_addr(&t, 0) != input_mint
            || &rd_addr(&t, 32) != user.address()
        {
            return Err(ProgramError::InvalidAccountData);
        }
    }
    let vault_before = {
        expect_pda(
            vault,
            &[b"vault", input_mint.as_ref(), &[vault_bump]],
            program_id,
        )?;
        if !vault.owned_by(&pinocchio_token::ID) {
            return Err(ProgramError::InvalidAccountOwner);
        }
        let v = vault.try_borrow()?;
        rd_u64(&v, 64)
    };

    // --- create the intent PDA (canonical bump, like Anchor `init` with `bump`)
    let (expected, bump) = Address::find_program_address(&[b"intent", intent_id], program_id);
    if intent.address() != &expected {
        return Err(ProgramError::InvalidSeeds);
    }
    let bump_arr = [bump];
    let seeds = pinocchio::instruction::seeds!(b"intent", intent_id.as_ref(), &bump_arr);
    let signer = pinocchio::cpi::Signer::from(&seeds);
    let rent = <pinocchio::sysvars::rent::Rent as pinocchio::sysvars::Sysvar>::get()?;
    pinocchio_system::instructions::CreateAccount {
        from: payer,
        to: intent,
        lamports: rent.try_minimum_balance(INTENT_LEN)?,
        space: INTENT_LEN as u64,
        owner: program_id,
    }
    .invoke_signed(&[signer])?;
    {
        let mut d = intent.try_borrow_mut()?;
        d[..8].copy_from_slice(&DISC_INTENT);
        d[8..40].copy_from_slice(intent_id);
        d[40..40 + ORDER_LEN].copy_from_slice(ord);
        d[248] = 0; // IntentStatus::Open
        d[249..281].fill(0); // solver = default
        d[281] = bump;
    }
    {
        let mut m = mint_config.try_borrow_mut()?;
        let escrowed = rd_u64(&m, MC_ESCROWED)
            .checked_add(amount)
            .ok_or(Err::Overflow)?;
        m[MC_ESCROWED..MC_ESCROWED + 8].copy_from_slice(&escrowed.to_le_bytes());
    }
    emit_opened(intent_id, ord);

    pinocchio_token::instructions::TransferChecked::new(
        user_token, mint, vault, user, amount, decimals,
    )
    .invoke()?;
    let after = rd_u64(&vault.try_borrow()?, 64);
    if after != vault_before + amount {
        return Err(Err::UnexpectedTransferAmount.into());
    }
    Ok(())
}

#[cfg(target_os = "solana")]
fn validate_order(ord: &[u8]) -> ProgramResult {
    if rd_u64(ord, order::INPUT_AMOUNT) == 0 || rd_u64(ord, order::MIN_OUTPUT) == 0 {
        return Err(Err::ZeroAmount.into());
    }
    if ord[order::RECIPIENT..order::RECIPIENT + 32] == [0u8; 32]
        || ord[order::OUTPUT_TOKEN..order::OUTPUT_TOKEN + 32] == [0u8; 32]
    {
        return Err(Err::ZeroAddress.into());
    }
    let now =
        <pinocchio::sysvars::clock::Clock as pinocchio::sysvars::Sysvar>::get()?.unix_timestamp;
    let (open_dl, fill_dl) = (
        rd_i64(ord, order::OPEN_DEADLINE),
        rd_i64(ord, order::FILL_DEADLINE),
    );
    if now > open_dl {
        return Err(Err::OpenDeadlinePassed.into());
    }
    if fill_dl <= now || fill_dl > now + MAX_FILL_WINDOW || open_dl > fill_dl {
        return Err(Err::InvalidFillDeadline.into());
    }
    Ok(())
}

#[cfg(target_os = "solana")]
fn expect_pda(acct: &AccountView, seeds: &[&[u8]], program_id: &Address) -> ProgramResult {
    let derived = Address::create_program_address(seeds, program_id)
        .map_err(|_| ProgramError::InvalidSeeds)?;
    if acct.address() != &derived {
        return Err(ProgramError::InvalidSeeds);
    }
    Ok(())
}

#[cfg(target_os = "solana")]
fn keccak(vals: &[&[u8]]) -> [u8; 32] {
    let mut out = [0u8; 32];
    // SAFETY: the syscall reads `vals.len()` (ptr, len) pairs and writes exactly 32 bytes.
    unsafe {
        pinocchio::syscalls::sol_keccak256(
            vals as *const _ as *const u8,
            vals.len() as u64,
            out.as_mut_ptr(),
        );
    }
    out
}

/// Same event bytes as Anchor's `emit!(IntentOpened { intent_id, order })`.
#[cfg(target_os = "solana")]
fn emit_opened(intent_id: &[u8; 32], ord: &[u8]) {
    let mut buf = [0u8; 8 + 32 + ORDER_LEN];
    buf[..8].copy_from_slice(&DISC_EVENT_OPENED);
    buf[8..40].copy_from_slice(intent_id);
    buf[40..].copy_from_slice(ord);
    {
        let slices: [&[u8]; 1] = [&buf];
        // SAFETY: one (ptr, len) pair describing `buf`.
        unsafe { pinocchio::syscalls::sol_log_data(slices.as_ptr() as *const u8, 1) };
    }
}
