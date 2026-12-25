# Environments: what runs where

## Dev laptop (detected 2026-12-13)
| Item | Value |
|---|---|
| Host | Windows + WSL2, kernel 6.18.33.2-microsoft-standard-WSL2, Ubuntu 26.04 LTS |
| CPU / RAM visible to WSL | 4 vCPU / 4.8 GiB (+ 8 GiB swap); ~3.2–3.6 GiB typically available |
| Disk | ext4 VHD, ~890 GB free; `/tmp` is a **2.5 GB RAM-backed tmpfs** |
| Docker | Docker Engine 29.7 inside WSL (not Docker Desktop) |
| Sharing | Two other Claude Code sessions build sibling projects concurrently (e.g. `paycore` on ports 5433/6380/9092) |
| Privileges | no passwordless sudo → user-space toolchains only (ADR-0013/0014) |

**Timer caveats (WSL2):** the TSC and clock sources are virtualized by Hyper-V; the CPU governor
can't be set and cores can't be isolated or pinned reliably; other VMs and sessions add jitter.
Latency numbers from this machine are labelled `dev laptop` and are never published.

### Rules on the laptop
1. `make up` = lite profile only (TimescaleDB + Redis + Anvil ≈ 1.4 GB limit total). Add `data`/`sui`/`svm`
   only when the current task needs them; `make down` afterwards.
2. `scripts/preflight.sh` runs before heavy targets and refuses below 1.5 GB available memory or 10 GB disk.
3. One heavy thing at a time (no Rust build while the stack is up, no fork tests while compiling).
4. Rust: `CARGO_BUILD_JOBS=2`, `cargo check` while iterating, full test at task boundaries.
5. Foundry: `FOUNDRY_PROFILE=local` (fuzz 256, invariants 64 × 15). Full depth only in CI.
6. Never download/extract large artifacts into `/tmp` (tmpfs = RAM). Use `~/.cache/`.
7. Never stop containers, processes or volumes this project didn't start.

## Where each kind of work runs
| Work | Dev laptop (8 GB) | GitHub Actions CI | Benchmark machine (on approval) |
|---|---|---|---|
| Writing code, `cargo check`, unit tests | ✅ | ✅ | |
| Lite stack (`make up`), smoke tests | ✅ | ✅ (`e2e.yml` stack-smoke) | |
| Short fuzz / invariants (local profile) | ✅ | | |
| Full-depth fuzz (≥ 10k) / invariants (≥ 1k × ≥ 50) | | ✅ nightly / dispatch | |
| Coverage, mutation testing, gas snapshots | | ✅ | |
| Slither, Aderyn, clippy, cargo-deny/audit, Trivy, gitleaks | partial | ✅ | |
| C++ sanitizers (ASan/UBSan/TSan), Clang builds | GCC only | ✅ | |
| Lighthouse CI, bundle budgets, axe, visual regression | | ✅ | |
| E2E on lightweight stacks | one at a time | ✅ | |
| Pipeline run (`make pipeline`, ~1 GB of containers) | ✅ on its own | ✅ (`e2e.yml` pipeline) | |
| Published latency / throughput / load numbers | ❌ never | ❌ (shared runners are noisy) | ✅ |
| k6 load, 30-min soak, heavy chaos, large pipeline runs | ❌ | | ✅ |

## Versions
See CLAUDE.md "Pinned versions". Laptop-only divergences: Solana CLI 4.1.2 (CI 4.5.0), Node 22 (CI 26 LTS).
