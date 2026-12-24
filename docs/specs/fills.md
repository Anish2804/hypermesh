# Destination fills and attestation: spec

Programs: `contracts/solana/programs/intent_filler`, `contracts/sui/sources/intent_filler.move`.
Services: `crates/hm-attester`, `hm-relayer`, `hm-solver`; clients in `crates/hm-chains`, messages in `crates/hm-types`.

## Flow
1. A user opens an intent on the EVM escrow, and a solver claims it, which locks its bond.
2. The solver calls `fill` on the destination. The program pays the recipient and writes a **fill record**.
3. Each attester reads the record from its own node once it is final and signs an EIP-712 `Fill`.
4. A relayer collects a quorum and calls `settle`, or `reportInvalidFill` if the fill breaks a term. Without a fill
   it calls `refund` after the deadline (plus the grace period if the intent was claimed).

## The fill record
| | Solana | Sui |
|---|---|---|
| Where | PDA `["fill", intent_id, solver]` | Frozen object derived from (`Filler`, `FillKey{intent_id, solver}`) |
| Token | SPL mint | `token_id<T>` (sui-contracts.md) |
| Final when | Account visible at `finalized` | Creating transaction is in a checkpoint |
| `destinationTxRef` | Address of the record | Digest of the creating transaction |

- It is written once and never changes, so a solver can fill an intent only once.
- It says what was delivered. The program doesn't know the order, so it can't judge the fill. The escrow does that.
- On Solana the reference is the record address, not the transaction signature. Finding the signature means searching
  the address history, which anyone can fill with unrelated transactions.

## Who is the solver
The record names the solver by its EVM address. The program recovers that address from a signature over
`keccak256("HyperMesh:FillAuth:v1" || fill program || intent_id || filling account)`, where *fill program* is the
Solana program id or the Sui `Filler` address.

Without this, anyone could deliver one unit "as" the claiming solver, and the honest committee would attest a bad fill
and get the solver slashed. The message names the filling account, so a signature copied from the chain is useless to
others. A record by one solver doesn't block another, because the solver is part of the key.

## Recipient accounts on Solana
`fill` accepts any token account owned by the recipient, not only the associated one. A recipient can transfer
ownership of its associated account. If that account were required, a user could make its own intent impossible to fill
and collect the solver's bond. The reference solver uses the associated account when it can, and a new one otherwise.

## Trust
| Party | Can | Can't |
|---|---|---|
| Minority of attesters | Refuse to sign | Settle, slash, or block an honest quorum |
| Majority of attesters | Attest a fill that never happened (ADR-0005) | Move funds of unclaimed intents |
| Relayer | Delay; anyone can run another | Change what is settled |
| Attester's RPC node | Mislead that attester | Reach a quorum alone, **if attesters use different nodes** |

Services hold no state worth keeping. Intents are rebuilt from escrow events and fills from the records.
A solver should wait for `--confirmations` origin blocks before it pays, or a reorg can remove its claim.
