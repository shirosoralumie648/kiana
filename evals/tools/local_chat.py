"""Small local-only chat transport for controlled, non-executing experiments."""
import hashlib
import http.client
import json
import os
import time
from pathlib import Path


def digest(text):
    return hashlib.sha256(text.encode()).hexdigest()


class LocalChat:
    """Use an explicit loopback port. No redirects, proxy, user config or billing."""

    def __init__(self):
        self.model = os.environ["KIANA_EVAL_MODEL"].strip()
        self.port = int(os.environ["KIANA_EVAL_PORT"])
        if not self.model or not 0 < self.port < 65536:
            raise ValueError("Set a model alias and a loopback port")
        self.headers = {"Content-Type": "application/json"}
        if key := os.environ.get("KIANA_EVAL_KEY_FILE"):
            self.headers["Authorization"] = "Bearer " + Path(key).read_text().strip()

    def call(self, system, prompt, schema, limit=24, seed=1):
        wire = json.dumps({
            "model": self.model, "temperature": 0, "max_tokens": limit, "seed": seed,
            "messages": [{"role": "system", "content": system},
                         {"role": "user", "content": prompt}],
            "json_schema": schema, "stream": False,
        }, ensure_ascii=False).encode()
        trace = {"system_sha256": digest(system), "input_sha256": digest(prompt),
                 "prompt_tokens": None, "output_tokens": None, "status": "error"}
        start = time.monotonic_ns()
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=90)
        try:
            conn.request("POST", "/v1/chat/completions", wire, self.headers)
            response = conn.getresponse()
            if response.status != 200:
                trace["http_status"] = response.status
                return None, trace
            data = json.loads(response.read(1 << 20))
            choice = data["choices"][0]
            trace.update(prompt_tokens=data.get("usage", {}).get("prompt_tokens"),
                         output_tokens=data.get("usage", {}).get("completion_tokens"))
            if choice["finish_reason"] != "stop":
                trace["status"] = "truncated"
                return None, trace
            value = json.loads(choice["message"]["content"])
            trace["status"] = "ok"
            return value, trace
        except TimeoutError:
            trace["status"] = "timeout"
        except (OSError, http.client.HTTPException, ValueError, TypeError, KeyError, IndexError, AttributeError):
            pass
        finally:
            conn.close()
            trace["elapsed_ms"] = (time.monotonic_ns() - start) // 1_000_000
        return None, trace

    def choose(self, system, prompt, labels, limit=16, seed=1):
        value, trace = self.call(system, prompt, {"type": "string", "enum": list(labels)}, limit, seed)
        if not isinstance(value, str) or value not in labels:
            if trace["status"] == "ok":
                trace["status"] = "invalid"
            return None, trace
        return value, trace
