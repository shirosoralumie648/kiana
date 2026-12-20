"""Select a cloud model and use the account gateway on a real terminal."""
from cli_pty import check


def select_model(command, expect):
    rows = command("/model", "sky-chat")
    assert "sky-msg" in rows and "云端目录" in rows
    expect("sky-chat", "sky-chat")
    expect("已切换至 kiana/sky-chat", "\r")
    info = command("/model info", "98304")
    assert "云端目录" in info and "4096" in info and "high" in info
    assert "$1.2" in info and "$3.5" in info
    command("/model add", "kiana · 云端目录")
    expect("已登录，查看托管模型", "\x1b[A")
    expect("sky-chat", "\r")
    expect("描述任务", "\x1b")
    reply = command("使用账号模型", "Kiana 对话成功")
    return reply


if __name__ == "__main__":
    check(select_model)
