"""Resume a recovered conversation, then send a new turn."""
import sys
from cli_pty import check


def resume(command, expect):
    command("/resume", "CLOUD_TEXT_FROM_A")
    view = expect("已恢复会话", "\r")
    assert "CLOUD_TEXT_FROM_A" in view
    assert "Kiana 对话成功" in view
    assert "DEVICE_ONLY" not in view
    if "--full" in sys.argv:
        tools = command("/context", "工具历史")
        assert "read" in tools and "bash" in tools and "结果 2 条" in tools
        assert "DO_NOT_MIGRATE" not in tools
    return command("NEW_TURN_FROM_B", "已跨设备续接")


if __name__ == "__main__":
    check(resume, "--model", "kiana/sky-chat")
