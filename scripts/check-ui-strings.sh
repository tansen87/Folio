#!/usr/bin/env bash
# Gate for `docs/design/0006_i18n.html`: a user-visible string must come from
# `app_service::i18n::Text`, not from a literal inside a view.
#
# Deliberately skipped:
#   - `log::*!(...)` bodies and assert / panic / expect messages - those are developer-facing;
#   - everything after `#[cfg(test)]`;
#   - `crates/app-service/src/i18n/` - the catalogue itself is the one place Chinese is data;
#   - `crates/folio/src/probes/` - the feasibility probes are not part of the product UI.
#
# Usage: scripts/check-ui-strings.sh
set -euo pipefail
cd "$(dirname "$0")/.."

python - <<'PY'
import pathlib
import re
import sys

CJK = re.compile(r"[\u3000-\u303f\u4e00-\u9fff\uff00-\uffef]")
STRING = re.compile(r'"((?:[^"\\]|\\.)*)"')
LOG_CALL = re.compile(r"\blog::(info|warn|error|debug|trace)!\s*\(")
DEV_FACING = re.compile(r"\b(assert\w*!|panic!|expect\(|unreachable!|todo!)")


def log_spans(text):
    """Character ranges covered by a `log::*!(...)` call, which may span several lines."""
    spans = []
    for match in LOG_CALL.finditer(text):
        depth = 0
        index = match.end() - 1
        while index < len(text):
            if text[index] == "(":
                depth += 1
            elif text[index] == ")":
                depth -= 1
                if depth == 0:
                    break
            index += 1
        spans.append((match.start(), index))
    return spans


hits = []
for root in ("crates/app-ui/src", "crates/app-service/src"):
    for path in sorted(pathlib.Path(root).rglob("*.rs")):
        if "i18n" in path.parts:
            continue
        text = path.read_text(encoding="utf-8")
        cut = text.find("#[cfg(test)]")
        if cut > 0:
            text = text[:cut]
        spans = log_spans(text)

        for match in STRING.finditer(text):
            literal = match.group(1)
            if not CJK.search(literal):
                continue
            if any(start <= match.start() < end for start, end in spans):
                continue
            line_start = text.rfind("\n", 0, match.start()) + 1
            line_end = text.find("\n", match.start())
            line = text[line_start : line_end if line_end > 0 else len(text)]
            if line.strip().startswith("//") or DEV_FACING.search(line):
                continue
            hits.append((path, text.count("\n", 0, match.start()) + 1, literal))

if hits:
    print("Hard-coded user-visible strings (they must come from `Text`):")
    for path, line, literal in hits:
        print(f"  {path}:{line}: {literal}")
    sys.exit(1)

print("ok: every user-visible string goes through the catalogue")
PY
