#!/usr/bin/env python3
"""Check main CLI flags and top-level commands against the Wiki reference."""

from pathlib import Path
import re
import sys


ROOT = Path(__file__).resolve().parent.parent
CRATE = Path("crates/kiana-coding-agent/src")
REFERENCE = Path("docs/wiki/user/cli.md")
HELP = CRATE / "cli/args/help_reference.txt"
FLAG = r"(?<![\w-])--?[A-Za-z][\w-]*(?:=full)?"
COMMAND = r"[a-z][a-z-]*"


def section(text, start, end):
    if start not in text:
        raise ValueError(f"找不到段落起点：{start}")
    tail = text.split(start, 1)[1]
    if end not in tail:
        raise ValueError(f"找不到段落终点：{end}")
    return tail.split(end, 1)[0]


def main_switches(args, auth_flags, remote):
    parser = section(args, "fn parse_with_position(", "if arg.starts_with('-') {")
    direct = parser.split("match name {", 1)[0]
    # The final match strips the leading `--`; its arm literals are option names.
    long_arms = re.findall(r'^\s*((?:"[a-z][a-z-]*"\s*\|\s*)*"[a-z][a-z-]*")\s*=>',
                           parser.split("match name {", 1)[1], re.M)
    names = {"--" + name for arm in long_arms for name in re.findall(COMMAND, arm)}
    api_switches = section(auth_flags, "match option {", "fn validate_api_key_flags")
    remote_switches = section(remote, "fn parse_flag(", "let value =")
    exact = set(re.findall(r'"(' + FLAG + r')(?:=)?"',
                           direct + api_switches + remote_switches))
    # Work-only/internal flags are validated by the Work adapter after routing.
    handoff = '"--pm-take"' + section(direct, '"--pm-take"', 'arg == "--app"')
    work_flags = set(re.findall(FLAG, handoff))
    return (names | exact) - work_flags


def main_commands(read):
    dispatch = read(CRATE / "app/subcommands.rs")
    main = read(CRATE / "main.rs")
    entry = read(CRATE / "entrypoint.rs")
    packages = read(CRATE / "package_manager_cli.rs")
    product = read(CRATE / "product/mod.rs")
    doctor = read(CRATE / "doctor/command.rs")
    nested_routes = (
        section(packages, "let command = match raw_command {", "_ =>") +
        section(packages, "let deprecated = match command.as_str() {", "_ =>") +
        section(product, "pub(crate) fn cli(", "let result =")
    )
    command_checks = (
        r'(?:command == |\.first\(\)\.map\(String::as_str\) == )Some\("(' + COMMAND + r')"\)'
    )
    command_arms = r'^\s+Some\("(' + COMMAND + r')"\)\s+(?:=>|if\b)'
    return (
        set(re.findall(command_checks, dispatch + doctor))
        | set(re.findall(command_arms, dispatch + main, re.M))
        | set(re.findall(r'if let Some\("(' + COMMAND + r')"\) = command', dispatch))
        | set(re.findall(r'== "(' + COMMAND + r')"', section(
            entry, 'if !rpc {', 'match args.as_slice()'
        )))
        | set(re.findall(r'^\s*"(' + COMMAND + r')"\s*(?:if\b[^\n]*)?=>',
                        nested_routes, re.M))
    )


def verify(read):
    help_text = read(HELP)
    wiki = read(REFERENCE)
    source_switches = main_switches(
        read(CRATE / "cli/args.rs"),
        read(CRATE / "cli/args/auth_flags.rs"),
        read(CRATE / "cli/args/remote.rs"),
    )
    source_commands = main_commands(read)
    help_options = section(help_text, "Options:{bold_close}", "Built-in Tools:")
    help_switches = {
        flag for line in help_options.splitlines() if re.match(r"^  -\S", line)
        for flag in re.findall(FLAG, re.split(r"\s{2,}", line.strip(), maxsplit=1)[0])
    }
    help_commands = set(re.findall(r"\{app\} (" + COMMAND + r")\b",
                                   section(help_text, "Commands:{bold_close}", "Options:")))
    wiki_options = section(wiki, "## 启动方式", "## 子命令")
    wiki_switches = {
        flag for line in wiki_options.splitlines() if line.startswith("| `")
        for flag in re.findall(FLAG, re.split(r"(?<!\\)\|", line, maxsplit=2)[1])
    }
    headings = (line for line in wiki.splitlines() if line.startswith(("## ", "### ")))
    wiki_commands = {
        command for line in headings for command in re.findall(r"`kiana (" + COMMAND + r")\b", line)
    }
    failures = []
    for label, missing in (
        ("完整帮助缺少主选项", source_switches - help_switches),
        ("完整帮助含无解析入口的主选项", help_switches - source_switches),
        ("CLI Wiki 表格缺少主选项", source_switches - wiki_switches),
        ("完整帮助缺少子命令", source_commands - help_commands),
        ("CLI Wiki 缺少子命令小节", source_commands - wiki_commands),
    ):
        if missing:
            failures.append(f"{label}：{', '.join(sorted(missing))}")
    if failures:
        raise ValueError("\n".join(failures))
    return len(source_switches), len(source_commands)


def main():
    try:
        flags, commands = verify(lambda path: (ROOT / path).read_text(encoding="utf-8"))
    except (OSError, ValueError) as error:
        print(error, file=sys.stderr)
        return 1
    print(f"CLI 文档与解析入口一致（{flags} 个主选项，{commands} 个顶层命令）")
    return 0


if __name__ == "__main__":
    sys.exit(main())
