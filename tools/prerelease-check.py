#!/usr/bin/env python3
"""Scans tracked files and the full git history for things that should not
ship: tool or vendor names, attribution trailers, local-only files, emoji in
source, and divider comments. Prints every hit and exits non-zero if any.
Never edits anything."""
import re
import subprocess
import sys

SELF = "tools/prerelease-check.py"

WORDS = [
    r"\bclaude\b", r"\banthropic\b", r"\bcopilot\b", r"\bchatgpt\b", r"\bopenai\b",
    r"\bLLM\b", r"\bassistant\b", r"(?<!user-)(?<!user )\bagent\b", r"\bAI\b",
    r"co-authored-by", r"generated with", r"as an ai",
    r"claude\.md", r"\.claude\b", r"notes\.md",
]
WORD_RE = [re.compile(p, re.I if p not in (r"\bAI\b", r"\bLLM\b") else 0) for p in WORDS]
EMOJI = re.compile("[\U0001F300-\U0001FAFF\U00002700-\U000027BF\U0001F000-\U0001F2FF]")
DIVIDER = re.compile(r"^\s*(//|#|/\*|<!--)\s*[-=*#_]{4,}")
SOURCE = (".rs", ".js", ".css", ".html", ".py", ".toml", ".yml", ".yaml", ".json")


def git(*args):
    return subprocess.run(["git", *args], capture_output=True, text=True, check=True).stdout


def main():
    hits = []
    for path in git("ls-files").splitlines():
        if path == SELF or path.endswith((".png", ".ico", ".jpg", ".bmp", ".woff2")):
            continue
        try:
            text = open(path, encoding="utf-8").read()
        except (UnicodeDecodeError, FileNotFoundError):
            continue
        for n, line in enumerate(text.splitlines(), 1):
            for rx in WORD_RE:
                if rx.search(line):
                    hits.append(f"{path}:{n}: {rx.pattern}: {line.strip()[:120]}")
            if path.endswith(SOURCE):
                if EMOJI.search(line):
                    hits.append(f"{path}:{n}: emoji: {line.strip()[:120]}")
                if DIVIDER.search(line):
                    hits.append(f"{path}:{n}: divider comment: {line.strip()[:120]}")
    for entry in git("log", "--all", "--format=%H%x00%an <%ae>%x00%cn <%ce>%x00%B%x01").split("\x01"):
        entry = entry.strip("\n")
        if not entry:
            continue
        sha, author, committer, body = (entry.split("\x00") + ["", "", ""])[:4]
        for field, text in (("author", author), ("committer", committer), ("message", body)):
            for rx in WORD_RE:
                if rx.search(text):
                    hits.append(f"commit {sha[:10]} {field}: {rx.pattern}: {text.strip()[:120]}")
    for h in hits:
        print(h)
    print(f"{len(hits)} hit(s)")
    return 1 if hits else 0


if __name__ == "__main__":
    sys.exit(main())
