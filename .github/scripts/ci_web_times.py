"""Measure how long each browser spec file took in a whole CI run, for ci_web.py's plan.

Usage: python3 -I -B .github/scripts/ci_web_times.py <extracted log archive> > .github/scripts/ci_web_seconds.json
The archive is the run's logs (`gh api repos/<owner>/<repo>/actions/runs/<id>/logs`, unzipped). A case's time runs
from its progress line to the next one, retries included; a group's last case runs to the end summary.
"""
import datetime
import json
import re
import sys
from collections import Counter
from pathlib import Path

STAMP = re.compile(r'^(\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d+)Z ?(.*)$')
PROGRESS = re.compile(r'^\[\d+/\d+\] (?:\(retries\) )?\[(?:chromium|development)\] › ([^:]+):\d+:\d+ › ')
END = re.compile(r'^  \d+ (?:failed|flaky|passed|skipped|did not run|interrupted)\b|^##\[error\]|^Error: ')


def main():
    seconds = Counter()
    for path in sorted(Path(sys.argv[1]).glob('*_Web browser (*).txt')):
        marks, end = [], None
        for raw in path.read_text(errors='replace').splitlines():
            match = STAMP.match(raw)
            if not match:
                continue
            at, text = datetime.datetime.fromisoformat(match.group(1)[:26]), match.group(2)
            progress = PROGRESS.match(text)
            if progress:
                marks.append((at, progress.group(1)))
            elif marks and end is None and END.match(text):
                end = at
        last = end or (marks[-1][0] if marks else None)
        for (at, file), (after, _) in zip(marks, marks[1:] + [(last, None)]):
            seconds[file] += max(0.0, (after - at).total_seconds())
    json.dump({file: round(value) for file, value in sorted(seconds.items()) if file != 'e2e/layout-rules.spec.ts'},
              sys.stdout, indent=1)
    sys.stdout.write('\n')


if __name__ == '__main__':
    main()
