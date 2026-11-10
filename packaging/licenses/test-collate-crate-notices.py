#!/usr/bin/env python3
"""Negative tests for the notice gate (collate-crate-notices.py). Builds a synthetic crate
closure in a temporary directory; touches no repository file. Run: python3 test-collate-crate-notices.py"""
import importlib.util
import json
import os
import shutil
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
SCRIPT = os.path.join(HERE, "collate-crate-notices.py")
POINTER = "Licensed under the MIT license. See https://opensource.org/licenses/MIT for the text.\n"


def load():
    spec = importlib.util.spec_from_file_location("collate", SCRIPT)
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


def fixture(root, expr="MIT"):
    crate = os.path.join(root, "registry", "fixcrate-1.0.0")
    os.makedirs(crate)
    open(os.path.join(crate, "Cargo.toml"), "w").write("[package]\n")
    open(os.path.join(crate, "LICENSE"), "w").write(POINTER)
    pkg = {"name": "fixcrate", "version": "1.0.0", "source": "registry+x", "license": expr,
           "manifest_path": os.path.join(crate, "Cargo.toml"), "repository": "", "homepage": ""}
    jd = os.path.join(root, "json")
    os.makedirs(jd)
    json.dump({"crates": [{"package": pkg}]}, open(os.path.join(jd, "fotella-app.json"), "w"))
    json.dump({"crates": []}, open(os.path.join(jd, "fotella-image.json"), "w"))
    return jd


def good_row(m, expr="MIT", elect="MIT"):
    row = {"crate": "fixcrate", "version": "1.0.0", "declared_expression": expr, "elect": elect,
           "holder_line": "Copyright (c) Fixture Author", "reason": "pointer document only; holder from metadata",
           "text_source": {"kind": "spdx-canonical", "file": elect + ".txt", "spdx_commit": "31846481de7ea17d92f2f46fad76abe58b2e9bb0"}}
    row["text_sha256"] = m.sha(m.canonical_for(row)) if m.canon_text(elect) else "0" * 64
    return row


def run(ovr, jd, out, selfcheck=None):
    """Run the script in-process. Returns (exit message or None, stderr text)."""
    import io
    import contextlib
    m = load()
    if selfcheck:
        m.selfcheck_row = selfcheck
    ovp = os.path.join(os.path.dirname(out), "ov.json")
    json.dump(ovr, open(ovp, "w"))
    m.OVERRIDES = ovp
    sys.argv = ["collate", jd, out]
    err, msg = io.StringIO(), None
    with contextlib.redirect_stderr(err), contextlib.redirect_stdout(io.StringIO()):
        try:
            m.main()
        except SystemExit as e:
            msg = str(e.code)
    return msg, err.getvalue()


def main():
    m = load()
    ok = True

    def check(name, cond, detail):
        nonlocal ok
        print(("PASS " if cond else "FAIL ") + name + "\n     " + detail.strip().replace("\n", "\n     "))
        ok &= cond

    tmp = tempfile.mkdtemp()
    try:
        jd = fixture(tmp)
        out = os.path.join(tmp, "out.txt")
        # Baseline: a fully bound row passes and writes.
        msg, err = run({"fixcrate 1.0.0": good_row(m)}, jd, out)
        check("T0 bound row is admitted and the file is written", msg is None and os.path.exists(out), "exit=%s" % msg)
        before = open(out, "rb").read()

        # T1a: row missing its hash.
        row = good_row(m); del row["text_sha256"]
        msg, err = run({"fixcrate 1.0.0": row}, jd, out)
        check("T1a override row missing text_sha256 is refused, output untouched",
              msg and "FAILED" in msg and "text_sha256" in err and open(out, "rb").read() == before, err + msg)
        # T1b: row names another crate version.
        row = good_row(m); row["version"] = "9.9.9"
        msg, err = run({"fixcrate 1.0.0": row}, jd, out)
        check("T1b row naming a different version is refused",
              msg and "FAILED" in msg and "9.9.9" in err and open(out, "rb").read() == before, err + msg)
        # T1c: row names another crate.
        row = good_row(m); row["crate"] = "othercrate"
        msg, err = run({"fixcrate 1.0.0": row}, jd, out)
        check("T1c row naming a different crate is refused", msg and "othercrate" in err, err + msg)
        # T1d: recorded hash does not match the admitted text.
        row = good_row(m); row["text_sha256"] = "1" * 64
        msg, err = run({"fixcrate 1.0.0": row}, jd, out)
        check("T1d row whose hash does not match the admitted text is refused",
              msg and "does not match the admitted text" in err and open(out, "rb").read() == before, err + msg)
        # T1e: empty reason.
        row = good_row(m); row["reason"] = "  "
        msg, err = run({"fixcrate 1.0.0": row}, jd, out)
        check("T1e row with an empty reason is refused", msg and "reason" in err, err + msg)
        # T1f: accept row with no hash.
        row = {"crate": "fixcrate", "version": "1.0.0", "declared_expression": "MIT", "mode": "accept",
               "variant_of": "MIT", "reason": "x", "text_source": {"kind": "packaged", "file": "LICENSE"}}
        msg, err = run({"fixcrate 1.0.0": row}, jd, out)
        check("T1f reviewed-accept row without a hash is refused", msg and "text_sha256" in err, err + msg)
        # T1g: accept row with hash of a different text.
        row["text_sha256"] = "2" * 64
        msg, err = run({"fixcrate 1.0.0": row}, jd, out)
        check("T1g reviewed-accept row with a wrong hash is refused", msg and "does not match the admitted text" in err, err + msg)
        # T1h: accept row with the right hash is admitted (pointer text, bound by hash).
        row["text_sha256"] = m.sha(POINTER)
        msg, err = run({"fixcrate 1.0.0": row}, jd, out)
        check("T1h reviewed-accept row with the matching hash is admitted", msg is None, "exit=%s" % msg)
        before = open(out, "rb").read()

        # T2a: unresolved crate stops the run, previous output untouched.
        msg, err = run({}, jd, out)
        check("T2a unresolved crate stops the run and leaves the previous output untouched",
              msg and "FAILED" in msg and "UNRESOLVED" in err and open(out, "rb").read() == before, err + msg)
        # T2b: forced self-check failure on a bound row.
        msg, err = run({"fixcrate 1.0.0": good_row(m)}, jd, out, selfcheck=lambda e, f: False)
        check("T2b self-check failure stops the run and leaves the previous output untouched",
              msg and "FAILED" in msg and "SELFFAIL" in err and open(out, "rb").read() == before, err + msg)

        # T3: elected identifier absent from the declared expression.
        row = good_row(m, expr="MIT", elect="Apache-2.0")
        msg, err = run({"fixcrate 1.0.0": row}, jd, out)
        check("T3 elected identifier absent from the declared expression is refused",
              msg and "'Apache-2.0' is not in the declared expression 'MIT'" in err and open(out, "rb").read() == before, err + msg)

        # T4: ordered matching.
        canon = m.canon_text("MIT")
        paras = [p for p in canon.split("\n\n")]
        reordered = "\n\n".join(reversed(paras))
        check("T4 MIT text in canonical order passes", m.has_canonical("MIT", canon), "ordered=True")
        check("T4 same paragraphs in the wrong order fail ordered, pass unordered",
              (not m.has_canonical("MIT", reordered)) and m.has_canonical_unordered("MIT", reordered),
              "ordered=%s unordered=%s" % (m.has_canonical("MIT", reordered), m.has_canonical_unordered("MIT", reordered)))
    finally:
        shutil.rmtree(tmp)
    print("ALL PASS" if ok else "SOME FAILED")
    sys.exit(0 if ok else 1)


main()
