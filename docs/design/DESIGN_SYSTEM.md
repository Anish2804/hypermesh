# HyperMesh Terminal design system

Source of truth for tokens: `apps/web/src/styles/tokens.css`. Live reference: `/design-system`.
Contrast is gated in CI by `apps/web/scripts/check-contrast.mjs` (132 checks, both themes, WCAG 2.2 AA).

## 1. Brand idea
**"Instrument panel for cross-chain settlement."** HyperMesh should feel like a precise
instrument: calm, fast, institutional. The references are Linear (clarity, keyboard-first),
Bloomberg-lite (data density without clutter), Vercel (restraint) and research tooling like
Paradigm's. It must not look like a crypto casino.

Personality: **precise** (every number has a source and a unit), **fast** (instant feedback, no
decorative motion), **calm** (one accent color, neutral surfaces, color reserved for meaning),
**honest** (provenance badges, real finality states, plain-English errors).

Not allowed: stock purple/blue gradients, glassmorphism, glowing neon, emoji icons, lorem ipsum, fake
numbers, decorative charts, parallax, scroll-jacking, Lottie.

## 2. Color
Dark-first, with a polished light theme. Neutral surfaces stepped by elevation; one teal accent for
interaction only. Color carries meaning; it's never used as decoration.

| Role | Tokens | Rule |
|---|---|---|
| Surfaces | `bg`, `surface-1..3`, `border`, `border-strong`, `border-control` | Elevation is shown by surface step and border, not heavy shadows. Controls use `border-control` (≥ 3:1). |
| Text | `text`, `text-muted`, `text-subtle` | All ≥ 4.5:1 on `bg`, `surface-1`, `surface-2`. |
| Interaction | `accent`, `accent-hover`, `accent-fg`, `focus` | One primary action per screen uses `accent`. Focus ring is always visible (2 px `focus`). |
| Lifecycle | `status-filled / pending / failed / slashed / info` | Intent states: signed/escrowed = info, awaiting fill/attestation = pending, settled = filled, refunded = info, rejected = failed, slashed = slashed. Always paired with a label or icon. |
| PnL | `profit` (blue), `loss` (orange) | Colorblind-safe pair (not red/green). Always shown with a sign (+/−) and an arrow (▲/▼). |
| Provenance | `badge-live / simulated / replay / backtest` | Every figure carries exactly one: LIVE TESTNET, SIMULATED, REPLAY, BACKTEST. |
| Data viz | `viz-1..6` | Ordered categorical palette; ≥ 3:1 against `bg` in both themes. Sequential/diverging scales added with the first heatmap. |

## 3. Typography
| Role | Font | Use |
|---|---|---|
| Display | Inter Tight (variable) | Page titles and hero numbers only (`2xl`, `3xl`), semibold, tight tracking |
| UI | Inter (variable) | Everything else; default 14 px (`md`), dense tables 13 px (`sm`) |
| Mono | JetBrains Mono (variable) | Addresses, tx hashes, code, JSON, latency figures |

All fonts are self-hosted at build time via `next/font` (no runtime requests to Google), subset
to Latin, `font-display: swap`. **Tabular numerals everywhere for numbers** (`.num`, tables, code:
`font-variant-numeric: tabular-nums slashed-zero`) so live values never jitter.

Scale (rem): xs 0.75 · sm 0.8125 · md 0.875 · lg 1 · xl 1.25 · 2xl 1.75 · 3xl 2.5.

## 4. Space, radius, elevation, layout
- 4 px grid: `space-1,2,3,4,6,8,12,16` = 4, 8, 12, 16, 24, 32, 48, 64 px.
- Radius: `sm` 4 (badges, inputs), `md` 6 (buttons, cards), `lg` 10 (sheets, dialogs), `full` (pills).
- Elevation: `shadow-1` (raised controls), `shadow-2` (popovers, dialogs). Nothing else casts shadows.
- Touch targets ≥ 44 px (`touch-min`). Dense tables degrade to cards below 640 px.

## 5. Motion
- Durations: fast 120 ms (hover, press), base 180 ms (popover, tab), slow 240 ms (sheet, dialog).
- Easing: `cubic-bezier(0.2, 0, 0, 1)`.
- Transform and opacity only. **No animation on data refresh.** Lifecycle stepper transitions may animate the step that changed, once.
- `prefers-reduced-motion: reduce` sets every duration to 0.

## 6. Components (library built incrementally; each lands with its first real use)
Button, Input, Select, Dialog, Sheet, Tooltip, Toast, Tabs, virtualized DataTable (TanStack Virtual),
Badge (status + provenance), Stat card, ChainBadge (EVM / Solana / Sui, text label plus neutral mark;
no third-party logos without licence check), Address/TxHash chip (truncate middle, copy, per-chain
explorer link), Intent stepper, Sparkline, chart wrappers (uPlot), Code/JSON viewer (lazy), Skeleton,
EmptyState, Command palette (Cmd/Ctrl+K). Phase 0 ships tokens, the theme system and the `/design-system`
reference page. Components are added in Phase 4 (intent explorer MVP) and Phase 10, each with axe and
visual-regression coverage.

## 7. States (every screen)
Loading = skeletons with reserved dimensions (no layout shift) · Empty = what this is + how to make
something appear · Error = human sentence + Retry + expandable technical detail (error code, request id)
· Success = brief confirmation, no confetti. Finality is never faked: show pending → confirmed per chain,
and explain each chain's finality model in a tooltip.

## 8. Microcopy
- Plain English, sentence case, no exclamation marks, no hype ("blazing", "revolutionary").
- Name the actor and the chain: "Solver filled on Solana devnet", not "Success".
- Numbers carry units and provenance: "412 µs tick-to-decision (internal, SIMULATED)".
- Errors say what happened and what to do: "Attestation rejected: signer 0x12…ab isn't in the current committee. The relayer will retry with the rotated set."
- Never imply returns: backtest views always show "Backtest. Not a promise of returns."

## 9. Accessibility
WCAG 2.2 AA: token contrast gated in CI; visible focus; full keyboard support; live regions
(`aria-live="polite"`) for streams with rate limiting; status never by color alone; axe-core in CI with
0 violations on key pages (from the first console phase).

## 10. Performance guardrails (from brief §10.6 D)
RSC by default; client components only for interaction; dynamic import for charts, wallets and the JSON
viewer; one multiplexed live connection; ≤ 60 rendered updates/s; budgets enforced by size-limit and
Lighthouse CI. If an effect costs a metric, the effect is cut.
