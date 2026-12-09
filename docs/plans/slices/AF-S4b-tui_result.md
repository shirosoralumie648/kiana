# AF-S4b TUI Context X-Ray

- The inspector and `/context inspect` render seven prompt layers in English and Simplified Chinese, including the cache-region badges and the estimated token count for output language at slot 4e.
- Context X-Ray uses the AF-S4a session Cache Ledger. It shows request counts, uncached input tokens, and the latest cause across `normal_suffix_growth`, `compaction_repay`, `upstream_ttl_expired`, and `model_or_prefix_changed`.
- Enter expands the raw prompt in the wide inspector. The narrow text view includes it directly. Both show the effective prompt text from the final converted request transcript without translation or Markdown rendering. The terminal wraps text and filters control sequences for display.
- Tests cover both locales on both surfaces, all four causes as latest, counts and token totals, and exact raw document text. The narrow command test checks the English contract against the faux provider input after a model switch. The wide command test exercises Enter through the terminal input path.

## Verification

| Command | Result |
| --- | --- |
| `cargo fmt -p kiana-interactive -- --check` | Pass |
| `cargo clippy --locked -p kiana-interactive --all-targets -- -D warnings` | Pass |
| `cargo nextest run --locked -p kiana-interactive --test-threads 4` | 1,208 passed, 0 failed, 0 skipped |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | Pass, 2/2 |
| `python3 scripts/check_i18n_catalog.py` | Pass |
| `python3 scripts/check_cpo_redlines.py --check --strict` | Exit 0, zero violations |
