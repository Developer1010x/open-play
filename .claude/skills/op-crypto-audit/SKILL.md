---
name: op-crypto-audit
description: Audit crypto and pairing constants against their specifications before a security release.
disable-model-invocation: true
---

Start `crypto-reviewer` and `appsec-auditor` on `openplay-crypto` and the AirPlay SRP/pairing code. The key question: is every constant verifiable against a published spec, independently of the round-trip? Start `verifier` on each finding. Read `docs/crypto.md`.
