"""DockerTrial that hands the container a placeholder API key for a host proxy to replace.

`evals/tools/native_work.py` is frozen by the ablation preregistration
(`ablation/registration.json` pins its bytes as `common_native_work_sha256`), so the
placeholder-key mode lives in this subclass instead of changing `DockerTrial`.
"""
from __future__ import annotations

import os
from pathlib import Path
import subprocess
import time
import uuid

from native_work import DockerTrial


PROXY_KEY_PLACEHOLDER = "eval-proxy-injected"


class ProxyKeyTrial(DockerTrial):
    """DockerTrial variant whose agent container receives a literal placeholder key.

    The host proxy (for example `wiretap_proxy.py serve --inject-auth-env ...`) swaps the
    placeholder for the real credential on the way upstream, so the container never sees it.
    """

    def __init__(self, seed: Path, output: Path, product: str, model: str, image: str, base_url: str,
                 timeout: int = 600, network: str = "bridge", reasoning_effort: str = "low",
                 proxy_key_placeholder: str = PROXY_KEY_PLACEHOLDER):
        super().__init__(seed, output, product, model, image, base_url, timeout, network, reasoning_effort)
        self.key_placeholder = proxy_key_placeholder

    def _run(self, command, data, *, agent, timeout=None):
        if not agent:
            return super()._run(command, data, agent=False, timeout=timeout)
        uid, gid = os.getuid(), os.getgid()
        if not uid:
            raise ValueError("start the runner under a non-root user for writable per-trial mounts")
        name = "kiana-native-" + uuid.uuid4().hex
        argv = ["docker", "run", "--pull=never", "--rm", "--name", name, "--read-only", "--cap-drop", "ALL",
                "--security-opt", "no-new-privileges", "--user", f"{uid}:{gid}", "--pids-limit", "256",
                "--memory", "2g", "--cpus", "2", "--tmpfs", "/tmp:rw,exec,nosuid,nodev,size=768m,mode=1777",
                "--network", self.network, "--workdir", "/workspace", "--entrypoint", command[0]]
        if data is not None:
            argv.append("-i")
        argv.extend(["--mount", f"type=bind,src={self.work},dst=/workspace",
                     "--mount", f"type=bind,src={self.home},dst=/eval-home", "--env", "HOME=/eval-home",
                     "--add-host", "host.docker.internal:host-gateway",
                     "--env", f"{self.key}={self.key_placeholder}"])
        for key, value in self.extra_env.items():
            argv.extend(["--env", f"{key}={value}"])
        argv.extend([self.image, *command[1:]])
        limit = timeout or self.timeout
        if self.deadline is not None:
            limit = min(limit, self.deadline - time.monotonic())
            if limit <= 0:
                raise subprocess.TimeoutExpired(command[0], self.timeout)
        try:
            return subprocess.run(argv, input=data, capture_output=True, text=True, errors="replace",
                                  timeout=limit)
        except (subprocess.TimeoutExpired, KeyboardInterrupt):
            subprocess.run(["docker", "rm", "-f", name], capture_output=True, check=False)
            raise
