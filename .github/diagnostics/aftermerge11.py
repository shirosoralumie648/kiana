#!/usr/bin/env python3
"""Temporary exact-selection diagnostics; fail closed on any selection drift."""
import json
import os
import subprocess
import sys

CASES = {('kiana-ai', None): ['http::model_dispatch::tests::closeout_before_transport_poll_denies_new_attempt_and_preserves_started_response', 'http::model_dispatch::tests::cancelled_before_first_poll_creates_no_attempt'], ('kiana-session', None): ['background::closeout::tests::receipt_tracks_one_started_attempt_across_closeout_and_finish', 'background::closeout::tests::old_task_grant_stays_closed_when_next_turn_starts', 'background::closeout::tests::finish_started_blocks_second_batch_and_keeps_first_batch_result', 'panel_commands::closeout::tests::continue_requires_a_bounded_positive_duration', 'fleet::admission::tests::native_workflow_retries_only_before_launch_under_admission_contention', 'fleet::admission::tests::native_output_retry_does_not_spend_the_same_allowance_twice', 'work_engine::workflows::user_flow::format::retry_preview::tests::templated_authority_is_never_guessed', 'agent_session::helpers::ui_language::ui_language_tests::ui_language_uses_first_supported_preference', 'work_engine::rework_handoff::tests::feedback_ui_preview_changes_with_run_owner_and_revision', 'work_engine::rework_handoff::tests::usage_feedback_preserves_multiline_unicode_and_quotes', 'work_engine::rework_handoff::tests::usage_feedback_legacy_key_and_length_boundary', 'agent_session::request::fixed_context::tests::first_turn_fixed_instructions_reject_before_compaction', 'subagent::runner::limits::tests::warns_from_observed_usage_without_changing_the_cap', 'agent_session::tool_registry::bundled_tools::tests::git_permission_uses_the_winning_executor_and_delegated_checkout', 'subagent::permissions::tests::bundled_git_inspection_rejects_unknown_scope_even_with_explicit_allow'], ('kiana-coding-agent', None): ['app::work_tui::reply::tests::closeout_notice_is_retained_for_the_work_user', 'app::work_tui::usage_feedback::tests::review_cannot_skip_unpainted_rows_or_confirm_after_resize', 'app::work_tui::forms::usage_feedback::tests::feedback_review_keeps_text_and_version_choice', 'cli::list_models::tests::estimated_context_is_distinct_from_configured_limit', 'work_cli::batch::dispatch_model_tests::reviewed_model_is_sent_to_take_even_without_project_defaults', 'work_cli::batch::card::tests::review_pin_binds_model_and_preserves_limits', 'app::work_tui::handoff::tests::failed_or_no_tool_calls_never_recommend_completion', 'app::work_tui::handoff::tests::missing_tool_or_operation_counts_do_not_imply_no_work'], ('kiana-config', 'suite_models'): ['model_resolver::account_default_uses_recommendation_independent_of_listing_order', 'model_resolver::account_default_rejects_unknown_and_non_chat_without_evidence', 'model_resolver::unavailable_catalog_never_switches_provider_or_selects_unknown_models', 'model_resolver::account_default_respects_explicit_tool_restrictions_and_window', 'model_resolver::account_default_does_not_trust_builtin_id_on_another_endpoint', 'model_resolver::account_default_does_not_infer_capability_for_another_api'], ('kiana-config', None): ['models::remote_catalog::gateway::metadata::tests::estimated_remote_clears_projected_fallback_without_changing_raw_data', 'models::remote_catalog::gateway::metadata::tests::dates_and_named_families_are_only_display_estimates'], ('kiana-server', None): ['daemon::desk::dispatch::tests::start_requires_a_current_model_and_host_capability'], ('kiana-coding-agent', 'suite_cli'): ['sessions_cli::legacy_resume_without_terminal_lists_without_migrating']}
ready = []
failures = []
for (package, binary), names in CASES.items():
    label = f"{package}::{binary or 'lib'}"
    args = ['-p', package, '--test', binary] if binary else ['-p', package, '--lib']
    expression = ' | '.join(f'test(={name})' for name in names)
    base = ['cargo', 'nextest']
    listed = subprocess.run(base + ['list', '--locked', *args, '-E', expression, '--profile', 'ci', '--message-format', 'json'], capture_output=True, text=True)
    if listed.returncode:
        print(f'LIST FAILED {label}: {listed.stderr}', flush=True)
        failures.append(label)
        continue
    try:
        suites = json.loads(listed.stdout)['rust-suites']
        found = {(suite_id, name) for suite_id, suite in suites.items() for name, info in suite.get('testcases', {}).items() if info['filter-match']['status'] == 'matches'}
    except (ValueError, KeyError, TypeError) as error:
        print(f'INVALID LIST {label}: {error}', flush=True)
        failures.append(label)
        continue
    expected = {(f'{package}::{binary}' if binary else package, name) for name in names}
    print('expected:', sorted(expected), '\nselected:', sorted(found), flush=True)
    if found != expected:
        print(f'SELECTION MISMATCH {label}: missing={sorted(expected-found)} unexpected={sorted(found-expected)}', flush=True)
        failures.append(label)
    matched_names = sorted(name for suite_id, name in found & expected)
    if matched_names:
        expression = ' | '.join(f'test(={name})' for name in matched_names)
        ready.append((label, args, expression))
    else:
        print(f'NO MATCHES, NOT RUN: {label}', flush=True)
for label, args, expression in ready:
    print(f'RUN {label}', flush=True)
    result = subprocess.run(['cargo', 'nextest', 'run', '--locked', *args, '-E', expression, '--profile', 'ci', '--test-threads', '4', '--retries', '0', '--no-fail-fast', '--no-tests', 'fail'])
    if result.returncode:
        failures.append(label)
print(f'FAILED OR NOT RUN: {failures}', flush=True)
if failures:
    raise SystemExit(1)
