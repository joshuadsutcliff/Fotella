"""Sum `test result:` lines in a cargo test log: targets, passed, failed, ignored, non-ok lines."""
import re
import sys

lines = [l for l in open(sys.argv[1], encoding="utf-8", errors="replace") if l.lstrip().startswith("test result:")]
tot = {"passed": 0, "failed": 0, "ignored": 0}
for l in lines:
    for num, kind in re.findall(r"(\d+) (passed|failed|ignored)", l):
        tot[kind] += int(num)
bad = [l.strip() for l in lines if not l.lstrip().startswith("test result: ok")]
print("targets", len(lines), tot, "non-ok", len(bad))
for b in bad:
    print("  ", b)
