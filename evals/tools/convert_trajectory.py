#!/usr/bin/env python3
"""把已有的 Kiana 会话结果补转成 Harbor ATIF 轨迹。

用法示例：

    python3 evals/tools/convert_trajectory.py \
        --session logs/agent/kiana.jsonl \
        --diagnostics logs/agent/diagnostics.json \
        --output logs/agent/trajectory.json

也可以给 ``--session-state logs/agent/session.json``，脚本会按 session.json
里的步骤找每步的 JSONL，并从 ``session_dir`` 发现 Work 子会话一起转换。
没有 diagnostics.json 时 token 和花费从会话 JSONL 推导，缺省为 0 并在
notes/extra 里标注。
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path
from typing import Any

ADAPTER_DIR = Path(__file__).resolve().parents[1] / "adapters" / "harbor"
if str(ADAPTER_DIR) not in sys.path:
    sys.path.insert(0, str(ADAPTER_DIR))

import kiana_atif  # noqa: E402


def _read_json(path: Path) -> Any:
    return json.loads(path.read_text(encoding="utf-8"))


def _resolve_jsonl(base_dir: Path, name: str) -> Path | None:
    candidate = Path(name)
    if not candidate.is_absolute():
        candidate = base_dir / candidate
    return candidate if candidate.is_file() else None


def _discover_subagents(
    session_dir: Path, parent_session_id: str, exclude: set[Path]
) -> list[Path]:
    found: list[Path] = []
    if not session_dir.is_dir():
        return found
    for path in sorted(session_dir.rglob("*.jsonl")):
        resolved = path.resolve()
        if resolved in exclude:
            continue
        header = kiana_atif.read_session_header(path)
        link = kiana_atif._read_subagent_link(path)
        parent_id = (
            header.get("parentSession")
            or header.get("parent_session")
            or link.get("parentSessionId")
        )
        if parent_id and str(parent_id) == parent_session_id:
            found.append(path)
    return found


def _build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description="把 Kiana 会话 JSONL 补转成 Harbor ATIF trajectory.json"
    )
    parser.add_argument(
        "--session",
        action="append",
        default=[],
        metavar="JSONL",
        help="Kiana CLI --mode json 输出或持久化会话 JSONL，可重复",
    )
    parser.add_argument(
        "--run",
        action="append",
        default=[],
        metavar="JSONL",
        help="额外的一次运行 CLI JSONL（多步题续会话时用），可重复",
    )
    parser.add_argument(
        "--session-entries",
        metavar="JSONL",
        help="持久化会话条目 JSONL（type=message/compaction）",
    )
    parser.add_argument(
        "--session-state",
        metavar="JSON",
        help="适配器写的 session.json，用其中的步骤列表和 session_dir 找输入",
    )
    parser.add_argument(
        "--subagent",
        action="append",
        default=[],
        metavar="JSONL",
        help="子代理（Work 执行者）会话 JSONL，可重复",
    )
    parser.add_argument(
        "--discover-sessions-dir",
        metavar="DIR",
        help="递归扫描该目录，按 header parentSession / kiana.subagent.link 找子会话",
    )
    parser.add_argument(
        "--diagnostics",
        metavar="JSON",
        help="适配器写的 diagnostics.json；省略时尝试在输出/会话旁查找",
    )
    parser.add_argument(
        "--output",
        default="trajectory.json",
        metavar="JSON",
        help="输出 ATIF 轨迹路径（默认 trajectory.json）",
    )
    parser.add_argument("--model", default=None, help="模型名（缺省从会话消息取）")
    parser.add_argument(
        "--agent-version", default="unknown", help="Kiana 版本号（写入 agent.version）"
    )
    parser.add_argument("--session-id", default=None, help="覆盖 session_id")
    parser.add_argument("--session-dir", default=None, help="写入会话目录元数据")
    parser.add_argument(
        "--subagent-output-prefix",
        default="subagents",
        help="子轨迹相对输出目录的子目录名（默认 subagents）",
    )
    parser.add_argument(
        "--parent-trajectory-filename",
        default="trajectory.json",
        help="子轨迹指回父轨迹时使用的文件名（默认 trajectory.json）",
    )
    return parser


def main(argv: list[str] | None = None) -> int:
    args = _build_parser().parse_args(argv)
    output = Path(args.output).resolve()
    state: dict[str, Any] = {}
    state_path: Path | None = None
    if args.session_state:
        state_path = Path(args.session_state).resolve()
        if not state_path.is_file():
            print(f"session state not found: {state_path}", file=sys.stderr)
            return 2
        loaded = _read_json(state_path)
        if not isinstance(loaded, dict):
            print("session state must be a JSON object", file=sys.stderr)
            return 2
        state = loaded
    session_id = args.session_id or state.get("session_id")
    session_dir = args.session_dir or state.get("session_dir")
    run_paths: list[Path] = []
    run_metadata: list[dict[str, Any]] = []
    if state_path is not None:
        steps = state.get("steps")
        if isinstance(steps, list):
            for index, step in enumerate(steps):
                if not isinstance(step, dict):
                    continue
                name = step.get("jsonl")
                if not isinstance(name, str) or not name:
                    continue
                resolved = _resolve_jsonl(state_path.parent, name)
                if resolved is None:
                    continue
                if resolved.resolve() in {item.resolve() for item in run_paths}:
                    continue
                run_paths.append(resolved)
                run_metadata.append(
                    {
                        "run_index": int(step.get("step") or index + 1),
                        "jsonl": name,
                        "resume": bool(step.get("resume")),
                    }
                )
    for raw in list(args.run) + list(args.session):
        path = Path(raw).resolve()
        if not path.is_file():
            print(f"session jsonl not found: {path}", file=sys.stderr)
            return 2
        if path in {item.resolve() for item in run_paths}:
            continue
        run_paths.append(path)
        run_metadata.append(
            {
                "run_index": len(run_paths),
                "jsonl": path.name,
                "resume": len(run_paths) > 1,
            }
        )
    # session.json 里的 session_dir 是容器路径（如 /logs/agent/sessions）；
    # 在宿主机上转换时，会话文件通常被适配器下载到 session.json 同级的 sessions/。
    session_roots: list[Path] = []
    if session_dir:
        configured = Path(session_dir)
        if configured.is_dir():
            session_roots.append(configured)
    if state_path is not None:
        local_sessions = state_path.parent / "sessions"
        if local_sessions.is_dir() and local_sessions not in session_roots:
            session_roots.append(local_sessions)
    session_entries_path: Path | None = None
    if args.session_entries:
        candidate = Path(args.session_entries).resolve()
        if not candidate.is_file():
            print(f"session entries not found: {candidate}", file=sys.stderr)
            return 2
        session_entries_path = candidate
    else:
        for candidate in run_paths:
            if kiana_atif.has_persisted_entries(candidate):
                session_entries_path = candidate
                break
        if session_entries_path is None and session_id:
            for root in session_roots:
                for candidate in sorted(root.rglob("*.jsonl")):
                    header = kiana_atif.read_session_header(candidate)
                    header_id = header.get("id") or header.get("session_id")
                    if header_id and str(header_id) == str(session_id):
                        session_entries_path = candidate
                        break
                if session_entries_path is not None:
                    break
    if session_entries_path is not None:
        header = kiana_atif.read_session_header(session_entries_path)
        if not session_id:
            session_id = header.get("id") or header.get("session_id")
    diagnostics: dict[str, Any] | None = None
    diagnostics_path: Path | None = None
    if args.diagnostics:
        diagnostics_path = Path(args.diagnostics).resolve()
        if not diagnostics_path.is_file():
            print(f"diagnostics not found: {diagnostics_path}", file=sys.stderr)
            return 2
    else:
        candidates = [output.parent / "diagnostics.json"]
        if state_path is not None:
            candidates.append(state_path.parent / "diagnostics.json")
        for path in run_paths:
            candidates.append(path.parent / "diagnostics.json")
        for candidate in candidates:
            if candidate.is_file():
                diagnostics_path = candidate
                break
    if diagnostics_path is not None:
        loaded = _read_json(diagnostics_path)
        if not isinstance(loaded, dict):
            print("diagnostics must be a JSON object", file=sys.stderr)
            return 2
        diagnostics = loaded
    subagent_paths: list[Path] = []
    for raw in args.subagent:
        path = Path(raw).resolve()
        if not path.is_file():
            print(f"subagent jsonl not found: {path}", file=sys.stderr)
            return 2
        subagent_paths.append(path)
    discover_dirs: list[Path] = []
    if args.discover_sessions_dir:
        discover_dirs.append(Path(args.discover_sessions_dir).resolve())
    for root in session_roots:
        if root not in discover_dirs:
            discover_dirs.append(root)
    if state_path is not None:
        host_agent_dir = state_path.parent
        if host_agent_dir.is_dir() and host_agent_dir not in discover_dirs:
            # Work 子会话在 continuity/work/worker-transcripts 下，和 sessions/ 同级。
            discover_dirs.append(host_agent_dir)
    if discover_dirs and session_id:
        excluded = {item.resolve() for item in run_paths}
        if session_entries_path is not None:
            excluded.add(session_entries_path.resolve())
        seen = {item.resolve() for item in subagent_paths}
        for directory in discover_dirs:
            for path in _discover_subagents(directory, str(session_id), excluded):
                if path.resolve() in seen:
                    continue
                subagent_paths.append(path)
                seen.add(path.resolve())
    try:
        trajectory = kiana_atif.build_trajectory(
            run_paths,
            session_entries_path=session_entries_path,
            subagent_paths=subagent_paths,
            diagnostics=diagnostics,
            agent_version=args.agent_version,
            model_name=args.model,
            session_id=str(session_id) if session_id else None,
            session_dir=str(session_dir) if session_dir else None,
            run_metadata=run_metadata,
            subagent_output_prefix=args.subagent_output_prefix,
            parent_trajectory_filename=args.parent_trajectory_filename,
            source_label=(session_entries_path or (run_paths[0] if run_paths else None) or "unknown").name,
        )
        written = kiana_atif.write_bundle(
            trajectory,
            output,
            subagent_output_prefix=args.subagent_output_prefix,
        )
    except Exception as exc:  # noqa: BLE001 - CLI 要给出明确错误
        print(f"conversion failed: {exc}", file=sys.stderr)
        return 1
    for path in written:
        print(path)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
