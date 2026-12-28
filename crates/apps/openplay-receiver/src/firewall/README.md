# crates/apps/openplay-receiver/src/firewall

The tests of `../firewall.rs`, kept in their own file.

| Name | What it holds |
|---|---|
| `tests.rs` | Tests of firewall detection, the planned commands and the helper behind the buttons. None of them runs pkexec, sudo, ufw, firewall-cmd, systemctl or ip. |

For status and usage see [the README of `src/`](../README.md).
