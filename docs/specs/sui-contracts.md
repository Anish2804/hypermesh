# Sui contracts: spec

Package `contracts/sui` (Move 2024). Deployed on Sui testnet (`deployments/testnet.json`);
only the fill module is used there so far. The intent lifecycle, states and slashing rules are
those of the EVM escrow (intent-lifecycle.md, slashing.md). This page covers what is specific to Sui.

| Module | Purpose |
|---|---|
| `attestation` | Committee, `Fill`, message encoding, signature verification |
| `solver_registry` | Stakes, withdrawals, per-intent bonds |
| `intent_escrow` | Setup, admin, committee rotation, intent lifecycle |
| `orderbook` | Limit order book |
| `tick_bitmap` | Sorted set of price ticks used by the book |

## Objects
| Object | Kind | Notes |
|---|---|---|
| `Escrow<S>` | shared, one | Config, committee, enabled tokens and domains. `S` = stake coin |
| `Registry<S>` | shared, one | Stake parameters |
| `SolverAccount<S>` | shared, one per solver | Derived from (registry, solver address) |
| `Intent<T, S>` | shared, one per intent | Derived from (escrow, intent id). Holds the input coins and the bond. Never deleted |
| `SetupCap` / `AdminCap` / `BookCap` | owned | One-time setup / escrow admin / one book's fee and pause switch |
| `OrderBook<Base, Quote>` | shared | Permissionless creation |

## Differences from Solana
| Topic | Solana | Sui |
|---|---|---|
| Escrowed funds | One vault per mint plus a counter | Inside each `Intent` |
| Escrow identity in ids and attestations | Program id | `Escrow` object address |
| Bond | Counter plus `Bond` PDA | Coins moved into a `Bond` resource inside the `Intent` |
| Input tokens | Allow-listed SPL mints | Allow-listed coin types |
| Payouts | To a token account the party owns | Coins transferred to the party's address |

A regulated coin's issuer can block an address through the deny list. That can block payouts of that user's or
solver's own intents, never other intents. Admins should consider it before enabling such a coin.

## Encoding
Intent id and fill digest have the byte layout in solana-escrow.md, with `input_mint` = token id, `escrow` = `Escrow`
object address, and deadlines as u64 seconds.
`token_id<T>() = keccak256("<64 hex digits>::module::Name")`, using the package's original id.
Vectors: `scripts/attestation-vectors.py`.

## Order book
- Quantity in lots (`lot_size` base units), price in ticks (`tick × tick_size` quote units per lot, tick < 2^24).
- Best price first, then oldest first. Trades happen at the resting order's price.
- Modes: good-till-cancelled, immediate-or-cancel, fill-or-kill, post-only.
- Taker fee up to 1%, taken from what the taker receives, rounded up. Makers pay nothing.
- Self-trade: the older order is cancelled and its funds credited to its owner.
- `max_matches` (≤ 100) bounds the work per call. If it stops an order that still crosses, the remainder is returned
  to the taker, because resting it would leave a crossed book. A remainder below `min_lots` is returned too.
- Maker proceeds wait in the book until `withdraw_proceeds`. Pausing blocks new orders only.

## Formal verification
Sui Prover 3.1.1, CI job "formal specs", sources in `contracts/sui/specs`.

| Verified function | Property | Aborts specified |
|---|---|---|
| `orderbook::quote_amount`, `base_amount` | Exact product; aborts exactly when it doesn't fit in u64 | yes |
| `orderbook::fee_amount` | Exact ceiling, at most the amount, never aborts (fee ≤ 100%) | yes |
| `attestation::is_strict_majority` | True exactly when n ≥ threshold > n/2 | yes |
| `intent_escrow::valid_fill_deadline` | Exactly the documented window, never aborts | yes |
| `solver_registry::lock_bond` | Moves exactly one bond from free to locked | yes |
| `solver_registry::release`, `slash` | Exact bond accounting; other stake untouched | no |
| `intent_escrow::refund`, `cancel` | Required prior status, deadline or sender; nothing stays escrowed | no |

**Not formally verified** (unit, negative and fuzz tests only): `open`, `claim`, `settle`, `report_invalid_fill`,
`refund_claimed`, setup, admin and committee rotation, signature recovery and `verify`, `register`, `add_stake`,
withdrawals, order book matching and `tick_bitmap`. "Aborts specified: no" means the result is proved for calls that
succeed, not which calls succeed.

The proofs trust the prover's models of the Sui framework. The prover fetches those from moving upstream branches,
so only the prover binary is pinned, and a later run may use different models.
