# Intent lifecycle (EVM origin): spec

Implementation: `contracts/evm/src/intents/IntentEscrow.sol`, `src/solvers/SolverRegistry.sol`,
`src/settlement/SettlementVerifier.sol`, `src/libraries/IntentTypes.sol`.

## Messages (EIP-712)
**Order** is signed by the user under domain `("HyperMesh IntentEscrow", "1", chainId, escrow)`:
```
Order(address user,address inputToken,uint256 inputAmount,uint64 destinationDomain,bytes32 outputToken,
      uint64 minOutputAmount,bytes32 recipient,address exclusiveSolver,uint256 nonce,uint64 openDeadline,
      uint64 fillDeadline)
```
- `intentId` = EIP-712 digest of the order: unique per chain and escrow, and fresh per nonce.
- Destination values are 32-byte (`outputToken`, `recipient`) and amounts are `u64`, matching SPL and Sui `Coin<T>`.
- Permit2 alternative: a single `PermitWitnessTransferFrom` signature with witness = order struct hash and
  witness type string `Order witness)Order(...)TokenPermissions(address token,uint256 amount)`
  (Permit2 `0x000000000022D473030F116dDEE9F6B43aC78BA3`; spender = escrow, nonce = order.nonce,
  deadline = openDeadline).

**Fill** is signed by attesters under domain `("HyperMesh SettlementVerifier", "1", chainId, verifier)`:
```
Fill(bytes32 intentId,address escrow,uint64 destinationDomain,bytes32 destinationTxRef,bytes32 outputToken,
     uint64 outputAmount,bytes32 recipient,address solver,uint64 fillTimestamp)
```
Attesters sign what they observed at destination finality, including bad fills. The escrow decides
whether the observed fill satisfies the order.

## States and transitions
| From | Action | Who | Condition | To | Funds | Bond |
|---|---|---|---|---|---|---|
| None | `open` / `openWithPermit2` | anyone (gasless) | valid signature, fresh nonce, allow-listed token, enabled domain, `now ≤ openDeadline`, `now < fillDeadline ≤ now + 7d`, exact amount received | Open | user → escrow | – |
| Open | `claim` | registered solver (or the `exclusiveSolver`) | `now ≤ fillDeadline`, free stake ≥ bond | Claimed | – | locked |
| Open | `cancel` | user | – | Cancelled | escrow → user | – |
| Open | `refund` | anyone | `now > fillDeadline` | Refunded | escrow → user | – |
| Claimed | `settle` | anyone | ≥ M-of-N attestation; fill is for this intent, escrow and solver; terms satisfied (domain, token, recipient, `outputAmount ≥ minOutputAmount`, `fillTimestamp ≤ fillDeadline`) | Settled | escrow → solver | released |
| Claimed | `reportInvalidFill` | anyone | ≥ M-of-N attestation of a fill by the claiming solver that violates a term | Refunded | escrow → user | slashed → user |
| Claimed | `refund` | anyone | `now > fillDeadline + settlementGrace` | Refunded | escrow → user | slashed → user |

Settled, Refunded and Cancelled are terminal. Each intent reaches exactly one terminal state, once.
`pause()` blocks only `open*` and `claim`. Exits (`settle`, `refund`, `cancel`, `reportInvalidFill`) always work.
