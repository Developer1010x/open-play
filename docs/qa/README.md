# docs/qa

Release QA sheets: test plans, go/no-go sheets, the feature-label table and the regression list. The formats are in [`../formats/`](../formats/README.md).

| File | What it holds |
|---|---|
| `beta-labels.md` | The feature-label table for the beta: one label per feature with its evidence. Checked by `scripts/check-beta-labels`. |
| `regression-tests.txt` | One line per bug or rule that must not come back: an ID, the crate, the test target and the test name. Read by `scripts/regression`. |
| `v0.2.0-go-no-go.md` | The go/no-go sheet for v0.2.0, in PROVEN and PERSON TO CONFIRM rows. |
| `v0.2.0-test-plan.md` | The test table for v0.2.0: what to try, on which machine, and what counts as a pass. |
| `v0.3.0-beta-go-no-go.md` | The go/no-go sheet for v0.3.0-beta. |
| `v0.3.0-beta-test-plan.md` | The test plan for the beta: how each feature label gets earned. |
| `v0.3.0-beta-test-table.md` | The filled-in table of the beta rows one laptop can run without a person, with the command for each row that still needs one. |

See [../README.md](../README.md) for the documentation index, and [`../testing.md`](../testing.md) for the test tiers these sheets use.
