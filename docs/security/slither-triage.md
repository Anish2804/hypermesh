# Slither triage (EVM)

Tool: Slither 0.11.6 (`cd contracts/evm && slither .`, config `contracts/evm/slither.config.json`).
Scope: `src/` excluding `src/mocks/`. CI fails on any **untriaged** medium or high finding.
Every suppression below has an inline `slither-disable-next-line` comment pointing here.

| ID | Detector | Impact | Location | Verdict | Justification and test evidence |
|---|---|---|---|---|---|
| S-1 | arbitrary-send-erc20 | High | `IntentEscrow._receive` (`safeTransferFrom(order.user, …)`) | False positive | `from` is `order.user`, and `_receive` runs only after `open` verified an EIP-712 (or ERC-1271) signature by `order.user` over the full order, or `msg.sender == order.user`. A third party can't pull funds without the user's signature over those exact terms. Tests: `test_open_revertsOnBadSignature`, `test_open_revertsWhenSignedOrderIsTampered`, `testFuzz_tamperedOrderRejected` (10,000 runs). |
| S-2 | incorrect-equality | Medium | `SettlementVerifier._validateCommittee` (`n == 0`), `executeCommittee` (`eta == 0`) | False positive | The detector targets equality on balances/timestamps an attacker can steer. These are an array-length bound and a "no pending proposal" zero sentinel. Tests: `test_constructor_validation`, `test_rotation_cancel`, `testFuzz_committeeShape`. |
| S-3 | timestamp | Low | deadline comparisons in escrow, registry, verifier | Accepted | Deadlines are time-based by design (minutes to days). Validator timestamp skew of seconds doesn't change outcomes meaningfully. ADR-0017. |
| S-4 | reentrancy-balance | High | `FlashExecutor._execute` (balance before and after `unlock`) | False positive | Only the owner can start an execution, so a pool or hook called on the way can't re-enter it. Tokens sent in meanwhile can only add to the owner's profit. Tests: `test_accessAndCallbacks`, `test_strayTokensAreNotProfit`. |
| S-5 | incorrect-equality | Medium | `FlashExecutor._execute` (`profit == 0`) | False positive | Rejects break-even trades. A donation can turn zero into a profit, which the owner receives. Test: `test_zeroProfitReverts`. |
| S-6 | uninitialized-local | Medium | `VolatilityFeeHook` constructor (`permissions`) | False positive | All permissions start as false on purpose; the two that are used are set. Test: `test_rejectsAddressWithOtherPermissions`. |
| S-7 | calls-loop, unused-return | Low/Medium | `FlashExecutor` | Accepted | The owner chooses the hops, and one failing hop must undo the whole trade. The ignored values are the amount just paid and a timestamp. |

Last run: 2026-12-24, dev laptop. After triage: 0 open high, 0 open medium.
