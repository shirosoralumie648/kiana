#!/usr/bin/env python3
"""Rust 词法扫描：掩码注释和字面量，供检查脚本共用。"""

from dataclasses import dataclass
import re


RUST_LITERAL_OR_COMMENT = re.compile(
    r"(?P<line>//[^\n]*)|(?P<block>/\*)"
    r'|(?<!\w)(?:br|cr|r)(?P<hashes>\#*)"'
    r'|(?P<string>(?:(?<!\w)[bc])?")'
    r"|(?P<char>(?:(?<!\w)b)?'(?:\\(?:u\{[\da-fA-F_]+\}|x[\da-fA-F]{2}|[^\n])|[^\\'\n])')"
)
# All possible starts of RUST_LITERAL_OR_COMMENT, without word boundaries or character validation.
TOKEN_START = re.compile(r"""//|/\*|br#*"|cr#*"|r#*"|b"|c"|"|b'|'""")
BLOCK_DELIMITER = re.compile(r"/\*|\*/")
STRING_DELIMITER = re.compile(r'"|\\[\s\S]')
RUST_ESCAPE = re.compile(r"\\(u\{[\da-fA-F_]+\}|x[\da-fA-F]{2}|\n[ \t\n\r]*|[\s\S])")
ESCAPED_CHAR = {"n": "\n", "r": "\r", "t": "\t", "0": "\0", '"': '"', "'": "'", "\\": "\\"}
NON_NEWLINES = re.compile(r"[^\n]")


@dataclass(frozen=True)
class Token:
    """一段注释或字面量；string/raw 的 value 为解码后的内容。"""
    kind: str
    start: int
    end: int
    text: str
    value: str
    prefix: str = ""
    hashes: str = ""


def block_comment_end(source: str, start: int) -> int:
    depth = 1
    for token in BLOCK_DELIMITER.finditer(source, start):
        depth += 1 if token[0] == "/*" else -1
        if not depth:
            return token.end()
    return len(source)


def decode_escape(match: re.Match[str]) -> str:
    escape = match[1]
    if escape.startswith(("u{", "x")):
        digits = escape[2:-1] if escape.startswith("u{") else escape[1:]
        return chr(int(digits.replace("_", ""), 16))
    if escape.startswith("\n"):
        return ""
    return ESCAPED_CHAR.get(escape, escape)


def _next_token(source: str, position: int) -> re.Match[str] | None:
    while candidate := TOKEN_START.search(source, position):
        start = candidate.start()
        if match := RUST_LITERAL_OR_COMMENT.match(source, start):
            return match
        # A rejected prefix can still contain the next token, e.g. the quote in nameb"abc".
        position = start + 1
    return None


def lex_rust(source: str) -> tuple[str, list[Token]]:
    """用空格掩码注释和字面量，保留偏移与换行，并按顺序返回 token。"""
    parts, tokens, position = [], [], 0
    while match := _next_token(source, position):
        start, end = match.span()
        if match["line"]:
            tokens.append(Token("line", start, end, match[0], match[0]))
        elif match["block"]:
            end = block_comment_end(source, end)
            tokens.append(Token("block", start, end, source[start:end], source[start:end]))
        elif match["char"]:
            tokens.append(Token("char", start, end, match[0], match[0]))
        elif match["hashes"] is not None:
            hashes, content_start = match["hashes"], end
            prefix = match[0][: match[0].index('"')].removesuffix(hashes)
            closing = source.find('"' + hashes, content_start)
            content_end = len(source) if closing < 0 else closing
            end = min(content_end + len(hashes) + 1, len(source))
            tokens.append(Token("raw", start, end, source[start:end],
                                source[content_start:content_end], prefix, hashes))
        else:
            content_start = end
            content_end = next(
                (token.start() for token in STRING_DELIMITER.finditer(source, content_start)
                 if token[0] == '"'), len(source),
            )
            end = min(content_end + 1, len(source))
            tokens.append(Token("string", start, end, source[start:end],
                                RUST_ESCAPE.sub(decode_escape, source[content_start:content_end]),
                                match[0][:-1]))
        text = tokens[-1].text
        mask = NON_NEWLINES.sub(" ", text) if "\n" in text else " " * len(text)
        parts.extend((source[position:start], mask))
        position = end
    parts.append(source[position:])
    return "".join(parts), tokens
