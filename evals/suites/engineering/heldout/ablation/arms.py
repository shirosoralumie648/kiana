"""Apply the registered treatment to an existing, fresh Kiana DockerTrial."""
import json

PLAIN = "plain-no-delegation"
WORK = "work-no-delegation"
DELEGATE = "work-delegation-available"
ARMS = {"switch": (PLAIN, WORK), "engineering": (PLAIN, WORK, DELEGATE)}
BASE_TOOLS = ("read", "bash", "edit", "write", "grep", "find", "ls")
DELEGATION_TOOLS = ("task", "task_send", "task_wait", "task_interrupt", "task_resume")
CONFIG = {"compaction": {"enabled": True, "reserveTokens": 16384, "keepRecentTokens": 20000},
          "background": {"maxConcurrency": 8}}


def settings(arm):
    if arm not in ARMS["engineering"]:
        raise ValueError("unknown Kiana ablation arm")
    work = arm != PLAIN
    delegation = arm == DELEGATE
    tools = BASE_TOOLS + (DELEGATION_TOOLS if delegation else ())
    flags = ["--no-memory", "--tools", ",".join(tools), "--config-json",
             json.dumps(CONFIG, separators=(",", ":"))]
    if not delegation:
        flags.extend(["--exclude-tools", "task"])
    return {"work": work, "delegation_available": delegation, "cli_flags": flags,
            "env": {"KIANA_CONTINUITY_WORK": str(int(work)), "KIANA_CONTINUITY_BACKGROUND": "1",
                    "KIANA_BACKGROUND_CONCURRENCY": "8"}}


class ArmClient:
    """Use the frozen NativeClient for Work attestation, session creation and resume."""

    def __init__(self, native, arm):
        if native.product != "kiana" or native.effort != "high" or native.sessions or native.work_ids:
            raise ValueError("expected a fresh high-effort Kiana client")
        self.product = native.product
        self.model = native.model
        self.native = native
        self.arm = settings(arm)
        invoke = native.invoke

        def configured(argv, stdin):
            return invoke([argv[0], *self.arm["cli_flags"], *argv[1:]], stdin)
        native.invoke = configured

    def turn(self, prompt, channel="main", *, work=None):
        if channel != "main" or work not in ("A", "B"):
            raise ValueError("expected a logical Work label on the single registered main channel")
        return self.native.turn(prompt, channel="main", work=work if self.arm["work"] else None)


def configure(trial, track, arm):
    if arm not in ARMS[track]:
        raise ValueError("unregistered arm for track")
    trial.client = ArmClient(trial.client, arm)
    trial.extra_env.update(trial.client.arm["env"])
    return trial
