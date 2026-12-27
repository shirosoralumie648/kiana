#!/usr/bin/env python3
"""Kiana 官方 GitHub Action 的入口：action.yml 通过 $GITHUB_ACTION_PATH 调用。"""

from github_action.cli import main

if __name__ == "__main__":
    raise SystemExit(main())
