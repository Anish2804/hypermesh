# Solana account-validation checklist (Phases 2 and 4)

For every instruction and every account, this lists the check that enforces it and the test that proves
the check fires. Anchor's `Account<T>` types check the **owner program** and the **8-byte discriminator**.
`Program<T>` checks the program id, `Signer` the signature. A test name `module::test` refers to
`contracts/solana/tests/tests/integration/<module>.rs`. Duplicate mutable accounts are rejected by
Anchor, except where `dup` is declared and justified.

Legend: **S** signer · **W** writable · **O/D** owner + discriminator (typed account) · **PDA** seeds (+ stored bump) · **A** address/has_one constraint · **T** SPL token mint/owner constraint.

## intent_escrow
| Instruction | Account | Checks | Negative test |
|---|---|---|---|
| initialize | admin | S, W; must equal ProgramData upgrade authority | `escrow_negative::initialize_rejects_non_upgrade_authority`, `…_when_program_is_immutable` |
| | config | PDA `["config"]`, `init` (once) | `escrow_negative::initialize_cannot_run_twice` |
| | program / program_data | A: `program.programdata_address == program_data` | (same as admin) |
| | args | origin ≠ 0; delay ∈ [1h, 30d]; grace ∈ [10m, 7d]; committee 1..16, 2t > n, t ≤ n, strictly ascending, non-zero | `escrow_negative::initialize_validates_parameters` (12 cases) |
| propose_admin / set_paused / propose_committee / cancel_committee | admin | S; A `has_one = admin` | `escrow_negative::admin_instructions_reject_non_admin`, `committee::proposal_is_validated_and_admin_only` |
| accept_admin | pending_admin | S; A `== config.pending_admin` | `escrow_negative::admin_transfer_is_two_step` |
| execute_committee | config | PDA; pending exists; `now ≥ eta` (permissionless) | `committee::rotation_flow_and_old_committee_rejected`, `…cancel_and_execute_require_pending` |
| set_input_mint | admin | S, W; `has_one` | `escrow_negative::admin_instructions_reject_non_admin` |
| | mint | O/D (`Account<Mint>`, classic SPL Token) | n/a: a Token-2022 mint fails the owner check |
| | mint_config / vault | PDA `["mint", mint]` / `["vault", mint]`; vault authority = authority PDA | `escrow_negative::open_rejects_spoofed_vault` |
| set_destination_domain | admin, domain_config | S + `has_one`; PDA `["domain", d]`; d ≠ 0 | `escrow_negative::set_domain_rejects_zero` |
| open | payer | S, W | n/a: fee and rent payer |
| | user | S; A `== order.user` | `escrow_negative::open_requires_order_user_signature` |
| | config | O/D, PDA; not paused | `escrow_lifecycle::pause_blocks_open_and_claim_but_not_exits` |
| | mint_config | O/D, PDA `["mint", order.input_mint]`; `enabled` | `escrow_negative::open_rejects_disallowed_or_unknown_mint` |
| | domain_config | O/D, PDA `["domain", order.destination_domain]`; `supported` | `escrow_negative::open_rejects_unsupported_domain` |
| | intent | PDA `["intent", intent_id]`, `init`; `intent_id == keccak(order…)` | `escrow_negative::open_rejects_mismatched_intent_id`, `…open_rejects_replay_of_same_order` |
| | user_token | T: mint = `mint`, owner = `user` | `escrow_negative::open_rejects_foreign_token_account` |
| | vault | PDA `["vault", mint]` | `escrow_negative::open_rejects_spoofed_vault` |
| | mint | A `== order.input_mint`; O/D | `escrow_negative::open_rejects_disallowed_or_unknown_mint` |
| | args | amounts > 0; recipient/output token ≠ 0; deadlines (open ≥ now, now < fill ≤ now+7d, open ≤ fill) | `escrow_negative::open_rejects_invalid_orders` (8 cases), `…open_accepts_boundaries` |
| | effect | vault balance delta == amount | Classic SPL Token never deviates; kept as defense in depth |
| claim | solver | S, W (pays bond rent) | |
| | intent | O/D, PDA from stored id; status Open; `now ≤ fill_deadline`; exclusivity | `escrow_negative::claim_rejects_wrong_status_deadline_exclusivity_and_unregistered` |
| | authority | PDA (CPI signer) | |
| | registry_config / registry_solver / bond | unchecked here, **validated by solver_registry** in the CPI: PDA seeds, `solver.authority == signer`, `escrow_authority == bound PDA`, bond `init` | `escrow_negative::claim_rejects_…_unregistered`, `…claim_rejects_solver_without_free_stake`, `escrow_negative::registry_bond_instructions_reject_direct_callers` |
| | registry_program | `Program<SolverRegistry>` (no arbitrary CPI) | |
| settle | intent | O/D, PDA; status Claimed | `escrow_negative::settle_rejects_unclaimed_and_duplicate` |
| | fill/sigs | fill targets this intent, this program, the claiming solver; terms satisfied; ≥ t sigs, sorted, unique, committee members, low-s, v valid | `escrow_negative::settle_rejects_wrong_target`, `…each_term_violation`, `…bad_attestations`, `…high_s` |
| | mint_config / vault / mint | PDA / A from the stored order | |
| | solver_token | T: mint; owner == `intent.solver` | `escrow_negative::settle_rejects_payout_to_non_solver_account` |
| | solver_authority | A `== intent.solver` (bond rent receiver) | |
| report_invalid_fill | fill/sigs | as settle, but terms must **not** be satisfied | `escrow_negative::report_invalid_fill_rejects_satisfying_fill_and_wrong_status` |
| | user_token | T: mint; owner == `intent.order.user` | `escrow_negative::refund_only_to_user_owned_account` (same constraint) |
| | user_stake_token | T: owner == user (mint checked by registry `has_one = stake_mint`); `dup` allowed because stake mint may equal input mint | `escrow_negative::slash_recipient_must_be_user_owned`, `escrow_lifecycle::same_stake_and_input_mint_slash_path_works` |
| refund | intent | status Open; `now > fill_deadline`; permissionless | `escrow_negative::refund_timing_and_status` |
| | user_token | T: owner == order.user | `escrow_negative::refund_only_to_user_owned_account` |
| refund_claimed | intent | status Claimed; `now ≥ fill_deadline + grace + 1` | `escrow_negative::refund_claimed_timing_and_status` |
| | user_stake_token | as report_invalid_fill | `escrow_negative::slash_recipient_must_be_user_owned` |
| cancel | user | S; A `== intent.order.user`; status Open | `escrow_negative::cancel_rejects_non_user_and_claimed` |

## solver_registry
| Instruction | Account | Checks | Negative test |
|---|---|---|---|
| initialize | admin | S; ProgramData upgrade authority | `escrow_negative::initialize_rejects_non_upgrade_authority` |
| | args | bond > 0; min_stake ≥ bond; cooldown ∈ [0, 30d] | `registry::initialize_validates_config` |
| bind_escrow | admin | S; `has_one`; once; non-zero | `registry::bind_escrow_is_admin_only_once_and_nonzero` |
| register | authority / solver | S, W; solver PDA `["solver", authority]` `init` (once); amount ≥ min | `registry::register_rules` |
| | authority_token | T: mint = stake mint, owner = authority | `registry::register_rules` (owner and mint cases) |
| | vault | PDA `["stake_vault"]` | |
| add_stake | solver | PDA + `has_one = authority`; amount > 0 | `registry::add_stake_rules` |
| request_withdrawal | solver | as above; 0 < amount ≤ stake − locked | `registry::withdrawal_lifecycle_and_cooldown`, `registry::withdrawal_cannot_touch_locked_bond` |
| withdraw | solver / token | pending > 0; `now ≥ withdrawable_at`; T: owner = authority | `registry::withdrawal_lifecycle_and_cooldown` |
| lock_bond | escrow_authority | S; A `== config.escrow_authority` | `escrow_negative::registry_bond_instructions_reject_direct_callers` |
| | solver | PDA from signer; stake ≥ min; free ≥ bond | `escrow_negative::claim_rejects_solver_without_free_stake`, `registry::withdrawal_cannot_touch_locked_bond` |
| | bond | PDA `["bond", intent_id]` `init` (one bond per intent) | `escrow_negative::claim_rejects_wrong_status…` (second claim) |
| release_bond / slash | escrow_authority | S; A bound | `escrow_negative::registry_bond_instructions_reject_direct_callers` (direct calls on a live bond) |
| | bond | PDA; `bond.solver == solver.authority`; closed to the solver | `escrow_lifecycle::settle_pays_solver_and_releases_bond`, `…refund_claimed_after_grace…` |
| | recipient_token (slash) | T: mint = stake mint (owner checked by the escrow) | `escrow_negative::slash_recipient_must_be_user_owned` |

Instruction coverage: all 16 escrow and 9 registry instructions are exercised by a passing test and by at
least one negative test. Registry `lock_bond`, `release_bond` and `slash` run via escrow CPI. The
stateful fuzz (`stateful_fuzz.rs`) covers every lifecycle instruction under random interleavings.

## intent_filler (Phase 4)
| Instruction | Account | Checks | Negative test |
|---|---|---|---|
| fill | filler | S, W | n/a: pays the output, rent and fee |
| | mint | O/D | `filler::token_accounts_must_match_mint_and_owner` |
| | filler_token | T: mint = `mint`, owner = `filler` | `filler::token_accounts_must_match_mint_and_owner` |
| | recipient | unchecked; only its key is used, as owner of `recipient_token` | n/a: any address may receive |
| | recipient_token | T: mint = `mint`, owner = `recipient`; any account, not only the associated one | `filler::token_accounts_must_match_mint_and_owner`, `…paying_yourself_from_the_same_account_is_rejected` |
| | record | PDA `["fill", intent_id, solver]`, `init` (once) | `filler::second_fill_by_the_same_solver_fails`, `…another_solver_cannot_block_the_claiming_solver` |
| | args | amount > 0; signature recovers to `solver` over program, intent and filler; low s | `filler::zero_amount_is_rejected`, `…a_fill_cannot_be_recorded_in_another_solvers_name`, `…malformed_signatures_are_rejected` |
