---
name: op-fix
description: Fix a bug cause-first: reproduce, fix the cause, re-run the same reproduction.
disable-model-invocation: true
---

Start `debugger`. It must paste the failing reproduction, fix the cause, and paste the same reproduction passing, plus a regression test. Max 2 attempts at the same cause, then report the blocker.
