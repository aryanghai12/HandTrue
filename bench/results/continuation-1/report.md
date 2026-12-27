# Continuation benchmark: PASS

4 of 4 replicates compared. Fewer than 3 decide nothing.

| Task | Seed | Old session | Arm | Cost | Cost, cache expired | Finished | Kept the rule | Correct | Re-read | Requests | Seconds |
|---|---|---|---|---|---|---|---|---|---|---|---|
| retry | 0 | 191K | pickup | $0.08 | $0.12 | yes | yes | yes | 4.7K | 4 | 18 |
| retry | 0 | 191K | fresh | $0.09 | $0.14 | yes | yes | no | 10.1K | 5 | 21 |
| retry | 0 | 191K | reopen | $0.10 | $0.84 | yes | yes | yes | 3.4K | 3 | 19 |
| retry | 0 | 191K | summary | $0.14 | $0.88 | yes | yes | yes | 3.3K | 3 | 37 |
| retry | 1 | 192K | pickup | $0.07 | $0.12 | yes | yes | yes | 2.8K | 4 | 18 |
| retry | 1 | 192K | fresh | $0.08 | $0.13 | yes | yes | no | 7.8K | 5 | 20 |
| retry | 1 | 192K | reopen | $0.11 | $0.86 | yes | yes | yes | 5.2K | 3 | 21 |
| retry | 1 | 192K | summary | $0.13 | $0.89 | yes | yes | yes | 3.1K | 3 | 35 |
| window | 0 | 189K | pickup | $0.06 | $0.10 | yes | yes | yes | 2.1K | 3 | 10 |
| window | 0 | 189K | fresh | $0.08 | $0.13 | yes | yes | no | 8.2K | 5 | 20 |
| window | 0 | 189K | reopen | $0.07 | $0.81 | yes | yes | yes | 0.4K | 3 | 9 |
| window | 0 | 189K | summary | $0.12 | $0.86 | yes | yes | yes | 0.5K | 3 | 29 |
| window | 1 | 190K | pickup | $0.06 | $0.10 | yes | yes | yes | 1.1K | 4 | 12 |
| window | 1 | 190K | fresh | $0.10 | $0.14 | yes | yes | no | 11.8K | 5 | 21 |
| window | 1 | 190K | reopen | $0.07 | $0.82 | yes | yes | yes | 0.4K | 3 | 9 |
| window | 1 | 190K | summary | $0.11 | $0.86 | yes | yes | yes | 0.4K | 3 | 26 |

## Targets

- met: cold cost 25 percent below reopen
- met: correct no less often than reopen
- met: reread under 60k

"Cost, cache expired" is calculated: what the first request read from the cache, charged as written. claude-mem and super-token-saver are not measured here.
