#!/usr/bin/env python3
"""Opt-in, billable one-turn gateway check for #1166. Never invoked by CI."""

import argparse
import json
import os
from pathlib import Path
import secrets
import subprocess
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument(
        "--run-live", action="store_true", required=True, help="send one prompt to the configured real gateway"
    )
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    for key in ("GATEWAY_BASE_URL", "GATEWAY_MODEL", "GATEWAY_API_KEY"):
        if not os.environ.get(key):
            parser.error(f"set {key} for this invocation")
    with tempfile.TemporaryDirectory() as root:
        agent = Path(root, "agent")
        project = Path(root, "project")
        agent.mkdir()
        project.mkdir()
        provider = {
            "api": "openai-completions",
            "discoverModels": False,
            "baseUrl": os.environ["GATEWAY_BASE_URL"],
            "auth": {"kind": "env", "var": "GATEWAY_API_KEY"},
            "models": [{"id": os.environ["GATEWAY_MODEL"]}],
        }
        (agent / "models.json").write_text(json.dumps({"providers": {"my-gateway": provider}}), encoding="utf-8")
        env = {
            "PATH": os.environ["PATH"],
            "HOME": root,
            "XDG_CONFIG_HOME": root,
            "KIANA_CODING_AGENT_DIR": str(agent),
            "KIANA_SKIP_VERSION_CHECK": "1",
            "GATEWAY_API_KEY": os.environ["GATEWAY_API_KEY"],
        }
        token = secrets.token_hex(8)
        result = subprocess.run(
            [
                binary,
                "--no-tools",
                "--no-extensions",
                "--no-session",
                "-p",
                f"Reply with exactly this text and nothing else: {token}",
            ],
            env=env,
            cwd=project,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            timeout=120,
        )
        if result.returncode or result.stdout.strip() != token.encode():
            raise SystemExit("Gateway reply check failed. Output withheld for privacy.")
        if "上下文窗口未知".encode() not in result.stderr:
            raise SystemExit("Expected a notice for the missing context window.")
        print("Gateway replied without --model or a saved default.")


if __name__ == "__main__":
    main()
