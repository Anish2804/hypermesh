# Security policy

HyperMesh is a portfolio and research project. **It is not audited** and must not be used with real funds.
All execution targets are local forks and public testnets (ADR-0001).

## Reporting
Please report vulnerabilities privately via GitHub Security Advisories on this repository
("Report a vulnerability"), not via public issues. Expect an acknowledgement within 7 days.

## Scope
In scope: contracts in `contracts/`, Rust services in `crates/`, `pipeline/`, `services/`, and the web console.
Out of scope: third-party dependencies (report upstream), testnet infrastructure we don't operate.

## Practices
- Secrets: only throwaway Anvil keys in `.env.example`; real keys in gitignored `.env`; gitleaks in CI.
- Static analysis: Slither, Aderyn, clippy, cargo-deny/audit, Trivy (see `.github/workflows/security.yml`).
- Threat model: [THREAT_MODEL.md](THREAT_MODEL.md).
