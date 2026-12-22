# Sui security checklist (Phase 3)

Test names are in `contracts/sui/tests`.

| Risk | Control | Evidence |
|---|---|---|
| Initialization front-running | `SetupCap` goes to the publisher and is consumed once | `stranger_has_no_setup_cap`, `setup_state_and_views` |
| Missing admin check | Admin functions require `&AdminCap` | `stranger_has_no_admin_cap`; enforced by type |
| Bond moved outside the escrow | `lock_bond`, `release`, `slash` are `public(package)` | Enforced by visibility |
| Bond applied to the wrong account | `Bond.account` check | `release_rejects_another_account`, `refund_claimed_rejects_another_solvers_account` |
| Bonding someone else's stake | Sender must own the account | `claim_rejects_foreign_account` |
| Double settlement or refund | Status check; funds and bond are extracted | `settle_rejects_duplicate`, escrow fuzz |
| Order replay | Derived object key stays claimed | `open_rejects_same_order_twice`, `open_rejects_reopening_after_cancel` |
| Attestation replay | Intent, escrow, solver and origin domain are all bound | `settle_rejects_replay_from_another_intent`, `…another_escrow`, `…another_solvers_fill`, `…another_origin_domain` |
| Signature malleability | Low-s check, ascending signers | `rejects_malleated_signature`, `rejects_duplicate_signer` |
| Minority of attesters compromised | Strict-majority threshold | `settle_rejects_minority`, `is_strict_majority_spec` |
| Pause traps funds | Exits don't read `paused` | `pause_never_blocks_exits`, `pause_keeps_exits_open` |
| Wrong coin type | Generic types tie funds to the object | Enforced by type; `open_rejects_unknown_token` |
| Price or quantity overflow | Wide arithmetic, explicit abort | `rejects_quote_overflow`, `quote_amount_spec`, `base_amount_spec` |
| Rounding leaks | Lots and ticks are exact; the fee rounds up | `fee_amount_spec`, order book fuzz |
| Unbounded loops | `max_matches` ≤ 100; best price costs at most three words | `rejects_large_match_limit` |
| Crossed book | Crossing remainder is returned | `match_limit_returns_crossing_remainder`, order book fuzz |

## Accepted risks
- The committee is trusted (ADR-0005).
- Losing the `AdminCap` can't trap user funds, but it ends configuration and committee rotation.
- The upgrade policy is undecided (ADR-0022 item 11). It must be settled before any deployment.
