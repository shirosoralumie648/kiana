"""Bind each planned trial to its own Harbor job and official result evidence."""

from __future__ import annotations

import json
import math
from pathlib import Path


def write_json(path: Path, data) -> None:
    temporary = path.with_suffix(path.suffix + '.tmp')
    temporary.write_text(json.dumps(data, indent=2, allow_nan=False) + '\n', encoding='utf-8')
    temporary.replace(path)


def terminal_status(exception_type, termination):
    if exception_type == 'AgentTimeoutError':
        return 'agent_timeout'
    if exception_type in ('VerifierTimeoutError', 'EnvironmentStartTimeoutError'):
        return 'infra_error'
    if exception_type == 'McpInfrastructureError':
        return 'infra_error'
    if exception_type in ('NonZeroAgentExitCodeError', 'AgentSafetyRefusalError'):
        return 'product_error'
    if exception_type:
        return 'unclassified_error'
    # Kiana 评测档记录的中文终止原因（做完/时间/花费/循环/报错）。
    if termination == '做完':
        return 'completed'
    if termination in ('时间', '花费'):
        return 'budget_exhausted'
    if termination in ('循环', '报错'):
        return 'product_error'
    if termination in ('turnCapped', 'tokenCapped', 'costCapped', 'timeCapped', 'budget_exhausted', 'error_budget'):
        return 'budget_exhausted'
    if isinstance(termination, str) and (
        termination == 'startup_error' or termination.startswith(('nonzero_exit_', 'error_'))
    ):
        return 'product_error'
    if termination not in (None, 'completed', 'success'):
        return 'unclassified_error'
    return 'completed'


def receipt_for(trial: dict, job_dir: Path, dataset: Path) -> dict | None:
    """Recover a finished job, including one interrupted after Harbor wrote its result."""
    exit_file = job_dir / 'harbor_exit.json'
    exit_code = json.loads(exit_file.read_text())['returncode'] if exit_file.exists() else None
    paths = sorted(job_dir.glob('*/*/result.json'))
    if not paths and exit_code is None:
        return None
    row = dict(trial_id=trial['trial_id'], attempt=1, status='unclassified_error',
               harbor_exit=exit_code, reward=None, cost_usd=None, evidence=str(job_dir))
    if len(paths) != 1:
        row['error'] = f'expected one trial result, observed {len(paths)}'
        return row
    row['evidence'] = str(paths[0])
    try:
        result = json.loads(paths[0].read_text(encoding='utf-8'))
        task_path = (result.get('task_id') or {}).get('path')
        if Path(task_path or '').resolve() != (dataset / trial['task']).resolve():
            raise ValueError('trial task path differs from planned task')
        agent = (result.get('agent_info') or {}).get('name')
        configured = ((result.get('config') or {}).get('agent') or {}).get('name')
        expected = 'kiana_agent:KianaAgent' if trial['product'] == 'kiana' else trial['product']
        if (agent is not None and agent != trial['product']) or (
            agent is None and configured != expected
        ):
            raise ValueError('trial agent identity differs from planned agent')
        agent_result = result.get('agent_result') or {}
        cost = agent_result.get('cost_usd')
        if cost is not None and (type(cost) not in (float, int) or not math.isfinite(cost) or cost < 0):
            raise ValueError('invalid Harbor cost_usd')
        row['cost_usd'] = cost
        row['trial_name'] = result.get('trial_name')
        row['harbor_id'] = result.get('id')
        row['task_checksum'] = result.get('task_checksum')
        row['usage'] = {key: agent_result.get(key) for key in ('n_input_tokens', 'n_cache_tokens', 'n_output_tokens')}
        row['wiretap_tag'] = f"{trial['product']}__{trial['trial_id']}"
        row['started_at'] = result.get('started_at')
        row['finished_at'] = result.get('finished_at')
        exc_type = (result.get('exception_info') or {}).get('exception_type')
        row['exception_type'] = exc_type
        metadata = agent_result.get('metadata') or {}
        termination = metadata.get('termination_reason')
        row['termination_reason'] = termination
        row['eval_tier'] = metadata.get('eval_tier') or trial.get('eval_tier')
        if metadata.get('raw_termination_reason') is not None:
            row['raw_termination_reason'] = metadata.get('raw_termination_reason')
        if metadata.get('stop_reason') is not None:
            row['stop_reason'] = metadata.get('stop_reason')
        for key in (
            'mcp_exposure',
            'mcp_server_count',
            'mcp_tool_count',
            'mcp_only_tools',
            'mcp_servers',
            'mcp_error',
            'web_tools_disabled_by_policy',
        ):
            if key in metadata:
                row[key] = metadata.get(key)
        rewards = (result.get('verifier_result') or {}).get('rewards') or {}
        score = rewards.get('reward')
        if score is not None:
            if type(score) not in (float, int) or not math.isfinite(score) or not 0 <= score <= 1:
                raise ValueError('invalid Harbor reward')
            row['raw_reward'] = score
            row['reward'] = int(score == 1)
        row['status'] = terminal_status(exc_type, termination)
        if row['status'] == 'completed' and not row['finished_at']:
            row['error'] = 'Harbor trial has no finished_at timestamp'
            row['status'] = 'unclassified_error'
    except (ValueError, TypeError, OSError, AttributeError) as exc:
        row['status'] = 'unclassified_error'
        row['error'] = str(exc)
    return row
