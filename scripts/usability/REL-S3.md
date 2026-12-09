# REL-S3 live evidence and five-task Dogfooding

Run from the repository root. Use a fresh debug build of both binaries and a built Desktop UI. The commands below keep generated evidence under `/tmp`.

```sh
mkdir -p /tmp/kiana-rel-s3-evidence
env COLORTERM=truecolor TERM=xterm-256color CARGO_INCREMENTAL=0 \
  RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 \
  cargo build --locked -p kiana-host -p kiana-coding-agent --bin kiana-host --bin kiana
(cd desktop/ui && npm run build)
python3 scripts/usability/rel_s3_live_checks.py all \
  --out /tmp/kiana-rel-s3-evidence/live-checks.json
```

The Linux benchmark starts real hosts with fresh disposable profiles. It creates 100 directories with 100 regular files each in a Git worktree with an unborn branch and untracked files. It checks lazy file tree reads with Git status, checks the capped recursive tree, and verifies all 10 expected hits for a content search. It then writes 500 different files through the real ETag-guarded endpoint and verifies that the host recorded 500 distinct durable events. WebSocket reconnects request either all 500 events or the last 250 after a captured watermark and verify the matching sequence, file paths, operations and ETags.

The default is 20 samples with nearest-rank P50/P95 and raw values. Latencies include local network and client decoding. Replay time includes ticket and upgrade. Daemon RSS is sampled after each operation using Linux `/proc`. The host peak is cumulative for that process up to the indicated operation. Git and ripgrep child processes have separate address spaces. Cold startup measures process spawn to the host readiness frame with a new profile and existing OS page caches. The numbers cover the 10,000-file slice workload and host transport. The release-scale 100,000-file budget, browser rendering FPS, native first paint and sustained idle resource use need separate runs.

The security mode verifies permitted loopback and rejected untrusted origins, a relative path boundary using a synthetic sentinel in the temporary fixture, Secret Shield on a synthetic credential, and six invalid Charter cases followed by a valid positive control. No Git CLI write commands are used. Ghostty/Wasm and inline script denial are evaluated in the browser suite under the CSP loaded from the Tauri configuration.

## Automated browser evidence

```sh
python3 scripts/usability/rel_s3_dogfood.py \
  --out /tmp/kiana-rel-s3-evidence/dogfood-automated.json automated
```

Use `automated --playwright-json /path/to/results.json` to reuse a report from the same build, generated with Playwright's JSON reporter. The output maps passing, failing and absent tests to the five tasks. A fixture-only approval demo does not certify a production approval. Exit 1 means at least one required browser check failed or was unverified. Automated evidence does not record participant completion, interpretation, or assisted recovery.

## Facilitated five-task run

Prepare a disposable project and isolated Kiana profile. Use only synthetic files, accounts, approvals, and model interactions. Reset the fixtures for each new participant. Record platform, build hash, locale, model fixture, input method, and relevant screenshots or traces. Get consent before recording.

| Task | Initial fixture |
| --- | --- |
| Cold start | No saved Space or provider in the selected profile. Provide the project path and a disposable model endpoint or test key. Put the greeting inside a source file so it cannot be answered from the prompt alone. |
| Locate and fix | Two source files with a linked definition, a searchable defect marker and a language-server diagnostic. Have the facilitator change the opened file externally after the participant has an unsaved edit. |
| Review and steer Work | A Work with multiple stages, at least three touched files, collapsed exploration, and an active DecisionCard. Pause at the human gate before the participant resumes and steers. |
| Approval and failed test | A pending simulated unsafe approval, an observable side-effect sentinel that must stay absent, and a Work with failing required verification. |
| Large Diff review | A disposable repository with grouped changes across several files and at least two independent hunks in one file. Provide the expected retained and rejected changes to the facilitator. |

```sh
python3 scripts/usability/rel_s3_dogfood.py \
  --out /tmp/kiana-rel-s3-evidence/dogfood-p01.json facilitate \
  --participant p01 --surface desktop --build BUILD_ID --locale en --platform linux-x86_64
python3 scripts/usability/analyze.py /tmp/kiana-rel-s3-evidence/dogfood-p01.json --format markdown
```

The facilitator reads each prompt without the scoring rubric, starts the timer when the prompt ends, and records the unassisted outcome, time, error count and trace. The cold-start task has a 30-second deadline, and the other tasks have five-minute deadlines. Stop the attempt at its deadline and mark timeout. If the fixture prevented an attempt from starting, record it as blocked and retain the reason in the raw report. Report blocked rows separately before using the shared analyzer for aggregate usability rates.
