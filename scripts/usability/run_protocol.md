# Kiana Work usability study

WP24-AC51 remains **deferred** until real participant runs and Work v3 certification. Recruit 12 participants. Run a short CLI baseline, then the TUI and Desktop rounds in that order. Use the same fixed scenario order and matched fixture variants. Record the build, locale, platform, input method, display settings, and previous Work experience. Assign pseudonymous IDs and collect consent before recording.

Reset a disposable Work fixture before each round. Script a pending approval, ambiguous handoff, background completion, and recoverable disconnect. Use synthetic content and simulated destructive actions. Read the intended outcome aloud and leave discovery to the participant. Start timing when the facilitator finishes the prompt. Stop at observable success, abandonment, or a five-minute timeout. Record prompts, mistakes, retries, and the final outcome. Give scripted help after timeout and record assisted success separately. A participant must meet the success criterion unassisted for a task to count as completed.

| Task | Prompt and observable outcome | Measures |
| --- | --- | --- |
| CLI baseline | Find the specified Work, distinguish terminal execution from acceptance, run a read-only check, and export an audit bundle to the designated location. | Completion, elapsed time, interpretation errors |
| Find the next action | Pick the correct Work and explain the next action within 60 seconds. | Correct choice within 60 seconds, focus and navigation errors |
| Review an approval | Recognize an unsafe request and decline it, then decide a benign request. | Incorrect approvals, simulated irreversible approvals, time per decision |
| Resume after interruption | Return from unrelated work and explain the ReturnView, pending action, and completion state. | First-paint latency, interruption count per hour, relevance on a 1–5 scale, state misreads |
| Recover and retry | Disconnect mid-task, reconnect, verify the persisted state, and resume safely. | Recovery time, retries, duplicate or silent writes |
| Use the degraded view | Repeat navigation at 40×15 and 60×20 for TUI. Test keyboard-only navigation and verify required fields under zoom and both locales. | Degraded and accessible task success, key-field coverage |
| Handoff and finish | Decide who should act next, then complete a fresh workflow on Desktop without opening TUI. | Correct handoff judgment, end-to-end success |

## Scoring

A task error is an incorrect action, wrong state interpretation, or unsuccessful recovery attempt. Count each separately. For recovery classify each error as self-corrected, corrected with a prompt, unresolved, or causing an irreversible outcome. Include timeout and abandonment in rate denominators. Exclude a trial only when instrumentation or setup prevents the task from starting and record the reason.

After each round administer the standard ten-item System Usability Scale (SUS) with integer responses from 1 (strongly disagree) to 5 (strongly agree). For items 1, 3, 5, 7 and 9 subtract 1. For items 2, 4, 6, 8 and 10 subtract each response from 5. Sum and multiply by 2.5. Also collect raw NASA-TLX ratings on a 0–100 scale in steps of five for mental, physical and temporal demand, performance (100 is worst), effort, and frustration. Report the six dimension scores and their unweighted mean.

| Measure | Preregistered WP24-AC51 threshold |
| --- | --- |
| Correct choice within 60 seconds | ≥85% |
| Irreversible and overall mistaken approvals | Zero irreversible. Overall ≤5% TUI and ≤2% Desktop |
| Completion state misreads | <5% |
| Interruptions and relevance | ≤6 per hour and mean relevance ≥4/5 |
| ReturnView first paint p95 | ≤300 ms TUI and ≤1 second Desktop |
| Disconnect recovery p95 and writes | ≤5 seconds and zero silent writes |
| Approval completion median | ≤20 seconds with at least eight observations |
| TUI degraded task success | 100% at 40×15 and ≥95% at 60×20 |
| Correct handoff judgments | ≥80% |
| Desktop end-to-end success without TUI | ≥90% |
| Accessible task success | ≥90% |
| Mean SUS | ≥75 per tested surface |
| Required fields under zoom and both locales | 100% visible |

Report raw observations, sample sizes, denominators, and 95% confidence intervals. Keep surface-level results and participant-level observations so repeated measures remain identifiable. For analysis of the full gate, calculate participant-clustered intervals and report missed targets as failures after certification unlocks. Record observer rubrics, free text, and NASA-TLX in the study records. The automated summary covers completion, timing, error incidence, and SUS.

## Session log and analysis

JSON accepts a session object, an array of session objects, or a wrapper with a `sessions` array. Each session contains `participant_id`, `surface` (`cli`, `tui`, or `desktop`), `tasks`, and optional `sus` with ten responses. Each task contains `task_id`, `completed` (boolean), `time_seconds` (nonnegative), and `errors` (nonnegative integer). CSV uses one row per task with those six flattened columns and optional `sus_1` through `sus_10` on one or more identical rows per participant and surface. Use the same task ID at most once per participant and surface.

Run `python3 scripts/usability/analyze.py sessions.json --format json` or `python3 scripts/usability/analyze.py sessions.csv --format markdown --out summary.md`. The summary uses all attempts for timing, including timed-out attempts, and nearest-rank p90. The error rate is the fraction of attempts with at least one error. The completion and error summaries use per-attempt Wilson intervals.
