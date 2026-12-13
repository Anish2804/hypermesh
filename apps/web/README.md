# @hypermesh/web: HyperMesh Terminal

Next.js 16 (App Router, React Server Components) + Tailwind 4, styled only through the tokens in
`src/styles/tokens.css` (see `docs/design/DESIGN_SYSTEM.md`).

```bash
pnpm install
pnpm dev          # http://localhost:18000
pnpm lint && pnpm typecheck && pnpm test && pnpm build
```

`pnpm test` currently runs the WCAG contrast gate on the design tokens; component and Playwright
tests arrive with the console phases (docs/PLAN.md).
