"""Resume a recovered conversation, then send a new turn."""
from cli_pty import check


def resume(command, expect):
    command("/resume", "CLOUD_TEXT_FROM_A")
    view = expect("已恢复会话", "\r")
    assert "CLOUD_TEXT_FROM_A" in view
    assert "Kiana 对话成功" in view
    assert "DEVICE_ONLY" not in view
    return command("NEW_TURN_FROM_B", "已跨设备续接")


if __name__ == "__main__":
    check(resume, "--model", "kiana/sky-chat")
