# Gate records

Append-only evidence records, one JSON file per gate run:

`<GATE>/<UTC timestamp>-<commit>.json`

Schema and rules: `../GATE-CONTRACT.md`. Validate with:

```bash
python3 scripts/check_gate_records.py
```

No record exists for the V1 baseline: every gate is FAIL or UNVERIFIED, and all V1
work packages are `provisional` in `../gate-claims.json`. Do not create a PASS record
without a clean tree bound to the recorded commit, an executed command, evidence
hashes and an independent reviewer.
