---
name: op-review
description: Review a diff across dimensions and return verified findings. Run before a PR, deeper for risky areas.
disable-model-invocation: true
---

Always start `code-reviewer` and `security`, and `contribution-reviewer` when the diff is a pull request or about to become one (give it the PR body or its draft). Add, by what the diff touches: `crypto-reviewer` (crates/core/openplay-crypto, SRP), `consent-reviewer` (receiver net/gate, prompt, handshake), `protocol-reviewer` (openplay-protocol), `pipeline-reviewer` (media), `portability-reviewer` (cfg/MSRV/new APIs), `license-reviewer` (new deps, third_party, fairplay), `performance`, `ui-reviewer` (ui/windows), `privacy-reviewer` (anything touching frames/audio/keys/logs), `ci-reviewer` (.github, packaging, flatpak), `android-parity` (wire messages or `fixtures/`), `fact-checker` (changed `.md` files, one run per document). Then start `verifier` on each CRITICAL/HIGH finding. Return verified findings, most-severe first, with a verdict. Read-only.
