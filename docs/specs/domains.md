# HyperMesh destination domain ids

`uint64` ids carried in `Order.destinationDomain` and `Fill.destinationDomain`. They're
HyperMesh-local identifiers (not EVM chain ids); the escrow owner enables each one explicitly
(`setDestinationDomain`). Origin chain identity is bound separately by the EIP-712 domain (`chainId`).

| Id | Network | Status |
|---|---|---|
| 1001 | Solana localnet (`solana-test-validator`, `make svm-up`) | Phase 2 |
| 1002 | Solana devnet | in use (`deployments/testnet.json`) |
| 2001 | Sui localnet (`make up-sui`) | Phase 3 |
| 2002 | Sui testnet | in use (`deployments/testnet.json`) |

Ids 1–999 are reserved for EVM destinations (not used yet). Ids are never reused for another network.
