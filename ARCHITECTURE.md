# HyperMesh architecture

> Status: Phase 0. This document describes the **target** architecture. Components are marked
> *planned* until their phase is complete; sequence diagrams are filled in as each flow is built.

## System overview

```mermaid
flowchart LR
  subgraph Origin["Origin chain (EVM: Anvil / Sepolia)"]
    U[User wallet] -- EIP-712 order --> ESC[IntentEscrow]
    ESC <--> REG[SolverRegistry]
    ESC <--> VER[SettlementVerifier]
  end
  subgraph Dest["Destination chains"]
    SOL[Solana intent_escrow program]
    SUI[Sui intent_escrow module]
  end
  SOLV[hm-solver] -- fill --> SOL & SUI
  SOL & SUI -- fill events --> ATT[hm-attester x3 (M-of-N)]
  ATT -- signatures --> REL[hm-relayer]
  REL -- settle(attestations) --> VER
  subgraph Engine["Trading engine (fork / testnet execution only)"]
    ING[hm-ingest] --> NORM[hm-normalizer] --> STR[hm-strategies]
    STR --> SIM[hm-evm-sim / hm-svm-sim] --> RISK[hm-risk] --> EXE[hm-executor]
  end
  subgraph Data["Data + ML"]
    IDX[hm-indexer] --> K[(Kafka)] --> CON[hm-sink] --> TS[(TimescaleDB)] & RD[(Redis)]
    TS --> FEAT[ml features] --> SERVE[FastAPI inference]
  end
  API[hm-api (Axum)] --> WEB[HyperMesh Terminal (Next.js)]
  TS & RD & SERVE & REL --> API
```

## Components
| Component | Path | Phase | Status |
|---|---|---|---|
| EVM intent core (IntentEscrow, SolverRegistry, SettlementVerifier) | contracts/evm | 1 | planned |
| Solana programs (intent_escrow, solver_registry, dex_router, Pinocchio hot path) | contracts/solana | 2 | planned |
| Sui Move modules (intent_escrow, solver_registry, orderbook) | contracts/sui | 3 | planned |
| Relayer, attesters, solver | crates/hm-relayer, hm-attester, hm-solver | 4 | planned |
| DeFi modules (v4 hooks, FlashArbRouter, LiquidationVault) | contracts/evm/src/{amm,flash,liquidation} | 5 | planned |
| Indexer, Kafka, sinks | pipeline/ | 6 | built (docs/specs/pipeline.md) |
| Searcher hot path | crates/hm-{ingest,normalizer,evm-sim,svm-sim,strategies,risk,executor} | 7 | built (docs/specs/searcher.md) |
| Backtester and paper engine | cpp/backtester, crates/hm-paper, ml/reference | 8 | built (docs/specs/backtester.md) |
| ML training and serving | ml/ | 9 | planned |
| API and console | services/api, apps/web | 10 | planned |

## Trust model (summary)
Settlement relies on an **M-of-N attester committee** (ADR-0005). It's not trustless: a colluding
majority of attesters could attest a fill that didn't happen. Mitigations and residual risk are in
THREAT_MODEL.md. A light-client or messaging-protocol adapter would replace committee trust with the
security of that protocol.

## Sequence diagrams (to be added as each flow is built)
- Intent lifecycle (Phase 4)
- Attestation and settlement (Phase 4)
- Searcher (Phase 7): docs/specs/searcher.md
- Pipeline with reorg handling (Phase 6): docs/specs/pipeline.md
- ML serving with fallback (Phase 9)
