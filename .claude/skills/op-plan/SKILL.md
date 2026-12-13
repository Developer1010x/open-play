---
name: op-plan
description: Turn an idea into an approved plan file before any code. Start of any non-trivial change.
disable-model-invocation: true
---

Produce a plan in `docs/formats/plan.md` shape and save it to `docs/work/<name>.md`. Start the `planner` agent to draft it and the `fact-checker` to confirm every path and symbol. A plan is not approved until the code owner adds their name and the date. For a security or protocol change, also start `architect` and `threat-modeler`.
