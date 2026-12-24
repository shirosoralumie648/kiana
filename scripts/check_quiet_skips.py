#!/usr/bin/env python3
"""找出“缺条件就打印一句 skipping，然后算通过”的测试。

很多测试遇到缺工具的机器会直接返回，结果和真的通过一样。CI 装好了这些工具，所以在 CI 里
这样的测试只允许下面写明原因的几种。用法：
  python3 scripts/check_quiet_skips.py target/nextest/ci/junit.xml
"""

from pathlib import Path
import re
import sys
import xml.etree.ElementTree as ET

import devloop

SAID = re.compile(r"^(?!\s*[{\[]).*\bskip(?:s|ped|ping)?\b.*$", re.I | re.M)  # JSON 行是测试打印的数据
REASONS = Path(devloop.ROOT) / "scripts/quiet_skips.txt"


def allowed(text):
    """Each line is a test name and why the gate cannot run it."""
    return dict(line.split(maxsplit=1) for line in text.splitlines() if line.strip() and not line.startswith("#"))


def quiet_skips(report):
    """Passing tests whose own output says that they skipped something."""
    for case in ET.parse(report).getroot().iter("testcase"):
        if any(case.find(tag) is not None for tag in ("failure", "error", "skipped")):
            continue
        said = SAID.search("\n".join(case.findtext(tag) or "" for tag in ("system-out", "system-err")))
        if said:
            yield f"{case.get('classname')}::{case.get('name')}", said[0].strip()


def main():
    reasons = allowed(REASONS.read_text(encoding="utf-8"))
    found = [pair for report in sys.argv[1:] for pair in quiet_skips(report)]
    wrong = [(name, said) for name, said in found if name not in reasons]
    print(f"有 {len(found)} 条测试说自己跳过了，其中 {len(wrong)} 条没写原因。")
    for name, said in wrong:
        print(f"- {name}：{said[:200]}")
    if wrong:
        print("在工作流里装好缺的东西。确实跑不了的，在 scripts/quiet_skips.txt 里写明原因。")
    return bool(wrong)


if __name__ == "__main__":
    sys.exit(main())
