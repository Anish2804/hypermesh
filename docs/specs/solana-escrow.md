# Solana intent escrow and solver registry: spec

Programs (`contracts/solana`):
| Program | Id | Framework |
|---|---|---|
| `intent_escrow` | `5Y3Abs63A2AhSUsYaN4i21Pz1za9aPVmTmL8YYnZAbyp` | Anchor 1.2.2 |
| `solver_registry` | `3HX78ttUnDAA2xG7BtXCYeUbuwPXCkdNN1nRhC7we8TX` | Anchor 1.2.2 |
| `intent_escrow_pinocchio` (`open` only, CU comparison) | `8EARpjdBe2pnDwedmwteBca5hBB1dtk73nvzN3hgLAW5` | Pinocchio 0.12.0 |

The ids are public keys of keypairs generated for this project and kept outside the repo. These three
programs are **not deployed**: they run in LiteSVM in tests. Only `intent_filler` (fills.md) is on devnet.

The lifecycle, states, transitions and slashing rules are the same as the EVM escrow
(docs/specs/intent-lifecycle.md, slashing.md). This page covers only what is Solana-specific.

## Differences from the EVM implementation
| Topic | EVM | Solana | Why |
|---|---|---|---|
| Order authorization | EIP-712 signature (relayer may submit) or Permit2 | The user signs the `open` transaction; a relayer can be fee payer and rent payer | Native Solana signing; off-chain signed orders (ed25519 precompile) are a Phase 4 option |
| Replay protection | Nonce bitmap | The intent PDA is seeded by the intent id, which includes the nonce; intent accounts are never closed | A closed intent account would make the same id reusable, and with it its attestations |
| Verifier | Separate `SettlementVerifier` contract | Folded into `intent_escrow` (`EscrowConfig.committee`) | Saves one CPI and its accounts in a size-limited transaction |
| Committee keys | secp256k1 (Ethereum addresses) | The same secp256k1 keys and addresses, verified with the `secp256k1_recover` syscall | One committee and one key set for every chain (ADR-0005) |
| Low-s | OpenZeppelin ECDSA | Explicit `s ≤ n/2` check (the syscall does not enforce it) | Non-malleable attestations |
| Max committee | 32 | 16 (25,000 CU per signature; a legacy transaction fits about 5 signatures with the settle accounts) | CU and transaction size limits; larger committees need address lookup tables |
| Input tokens | Allow-listed ERC-20 with a balance-delta check | Allow-listed **SPL Token (classic)** mints, `transfer_checked`, and a vault balance-delta check | Token-2022 (transfer fees, hooks) is out of scope (ADR-0019) |
| Refund paths | One `refund` | `refund` (Open) and `refund_claimed` (Claimed, slashes) | Anchor account lists are static; the slash path needs registry accounts |
| Payout accounts | Addresses | Any token account of the right mint **owned by** the solver/user | Liveness: a closed ATA can't block a refund; anyone can create a new account |

## Intent id and attestation digest
```
intent_id = keccak256("HyperMesh:Order:v1" || origin_domain u64 LE || escrow_program_id (32) || encode(order))
encode(order) = user(32) input_mint(32) input_amount(u64 LE) destination_domain(u64 LE) output_token(32)
                min_output_amount(u64 LE) recipient(32) exclusive_solver(32) nonce(u64 LE)
                open_deadline(i64 LE) fill_deadline(i64 LE)                       -- 208 bytes
fill_digest = keccak256("HyperMesh:Fill:v1" || origin_domain LE || fill.escrow (32) || intent_id
                        || destination_domain LE || destination_tx_ref || output_token
                        || output_amount LE || recipient || solver (32) || fill_timestamp u64 LE)
```
Attesters sign `fill_digest` directly (65-byte `r||s||v`, v ∈ {27,28} or {0,1}), in strictly ascending
signer-address order. Domain separation from the EVM attestation: different tags, no `\x19\x01` prefix,
and `origin_domain` + escrow program id are both bound. Cross-domain and cross-escrow replay is tested
(`settle_rejects_bad_attestations`, `settle_rejects_wrong_target`, `intent_id_binds_program_domain_and_every_field`).

## Accounts (PDAs)
| Account | Program | Seeds | Notes |
|---|---|---|---|
| `EscrowConfig` | escrow | `["config"]` | admin (two-step), paused, origin domain, grace, committee + pending rotation |
| authority | escrow | `["authority"]` | Data-less signer PDA: vault authority and the registry's bound caller |
| `MintConfig` | escrow | `["mint", mint]` | enabled, `escrowed` (INV-1 accounting) |
| vault | escrow | `["vault", mint]` | SPL token account, authority = authority PDA |
| `DomainConfig` | escrow | `["domain", domain LE]` | supported flag |
| `Intent` | escrow | `["intent", intent_id]` | order, status, solver (282 bytes, never closed) |
| `RegistryConfig` | registry | `["registry"]` | stake mint, min stake, bond, cooldown, bound escrow authority |
| stake vault | registry | `["stake_vault"]` | authority = `RegistryConfig` PDA |
| `Solver` | registry | `["solver", authority]` | stake, locked, pending withdrawal, counters |
| `Bond` | registry | `["bond", intent_id]` | created on claim (rent paid by the solver), closed on release/slash |

Initialization of both programs is gated on the **program upgrade authority** (ProgramData check), so a
third party can't front-run `initialize` after deployment (`initialize_rejects_non_upgrade_authority`,
`initialize_rejects_when_program_is_immutable`).

## Pause
`set_paused` blocks only `open` and `claim`. `settle`, `report_invalid_fill`, `refund`, `refund_claimed`
and `cancel` always work (`pause_blocks_open_and_claim_but_not_exits`).
