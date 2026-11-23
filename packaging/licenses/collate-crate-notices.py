#!/usr/bin/env python3
"""Assemble THIRD-PARTY-CRATE-NOTICES.txt from cargo-about output.

Inputs: the two JSON files that `cargo about generate --format json` writes
for fotella-app and fotella-image (see about.toml). cargo-about supplies the
shipped crate closure and each crate's declared licence expression. Its own
licence text is the SPDX template (`<year> <copyright holders>`) whenever a
crate package carries no licence file, so this script does not use that text.
It reads the licence and NOTICE files that are packaged inside each crate's
registry source. For a crate that packages none, it asks the crate's upstream
repository (GitHub, via `gh api`) for the files at the commit recorded in
`.cargo_vcs_info.json`, and labels the source. A crate with no text found in
either place is listed under NO LICENCE TEXT FOUND and is never filled in.

The run is a gate. A reviewed-override row (notice-overrides.json) must name its crate,
version and declared expression, give a reason, a structured text source and the SHA-256 of
the reviewed text, and an elected identifier must be in the declared expression. A refused
row, an unresolved crate or a self-check failure stops the run before the output is written.

Usage: collate-crate-notices.py <dir-with-the-two-json-files> <output> [cache.json]
"""
import glob
import hashlib
import json
import os
import re
import subprocess
import sys
import urllib.request

PAT = re.compile(r"(?i)^(licen[sc]e|copying|unlicense|notice|copyright)")


def load_closure(d):
    crates = {}
    for name in ("fotella-app", "fotella-image"):
        data = json.load(open(os.path.join(d, name + ".json")))
        for c in data["crates"]:
            p = c["package"]
            if p["source"] is None:
                continue  # workspace crate: Fotella's own, LICENSE-MIT / LICENSE-APACHE
            crates[(p["name"], p["version"])] = {
                "dir": os.path.dirname(p["manifest_path"]),
                "expr": p["license"] or "",
                "repo": p["repository"] or p["homepage"] or "",
            }
    return crates


def packaged_files(cdir):
    out = []
    for root, dirs, files in os.walk(cdir):
        dirs[:] = [x for x in dirs if x not in ("target", ".git")]
        rel = root[len(cdir):].strip(os.sep)
        if rel and not (rel.count(os.sep) == 0 and re.match(r"(?i)^licen[sc]es?$", rel)):
            continue  # top level, or a directory named licence(s); never src/
        for f in files:
            if PAT.match(f):
                path = os.path.join(root, f)
                out.append((os.path.relpath(path, cdir), open(path, "rb").read().decode("utf-8", "replace")))
    return sorted(out)


def gh(path):
    r = subprocess.run(["gh", "api", path], capture_output=True, text=True)
    return json.loads(r.stdout) if r.returncode == 0 else None


def upstream_files(repo, cdir):
    vc = os.path.join(cdir, ".cargo_vcs_info.json")
    info = json.load(open(vc)) if os.path.exists(vc) else {}
    sha = info.get("git", {}).get("sha1")
    sub = info.get("path_in_vcs", "")
    m = re.match(r"https?://github\.com/([^/]+)/([^/#]+?)(?:\.git)?/?(?:tree/.*)?$", repo or "")
    if not m:
        return None, "no GitHub repository recorded"
    owner, name = m.group(1), m.group(2)
    ref, label = sha, "upstream %s/%s at published commit %s" % (owner, name, (sha or "")[:12])
    for attempt in (0, 1):
        found = []
        for d in ([sub] if sub else []) + [""]:  # the crate's directory and the repository root
            lst = gh("repos/%s/%s/contents/%s?ref=%s" % (owner, name, d, ref)) if ref else None
            if not isinstance(lst, list):
                continue
            subs = [it["path"] for it in lst if it["type"] == "dir" and re.match(r"(?i)^licen[sc]es?$", it["name"])]
            for it in lst:
                if it["type"] == "file" and PAT.match(it["name"]):
                    txt = urllib.request.urlopen(it["download_url"]).read().decode("utf-8", "replace")
                    found.append(((d + "/" if d else "") + it["name"], txt))
            for sd in subs:  # a directory named license(s): the real texts when COPYING only points at it
                sl = gh("repos/%s/%s/contents/%s?ref=%s" % (owner, name, sd, ref))
                for it in sl if isinstance(sl, list) else []:
                    if it["type"] == "file":
                        txt = urllib.request.urlopen(it["download_url"]).read().decode("utf-8", "replace")
                        found.append((sd + "/" + it["name"], txt))
        if found:
            return found, label
        if attempt == 0:  # published commit absent upstream: try the default branch, label it
            meta = gh("repos/%s/%s" % (owner, name))
            if not meta:
                break
            head = gh("repos/%s/%s/commits/%s" % (owner, name, meta["default_branch"]))
            ref = head["sha"] if head else None
            label = "upstream %s/%s default branch at %s (published commit not found upstream)" % (owner, name, (ref or "")[:12])
    return None, "no licence file found in the package or upstream"


SIG_V1 = {
    "MIT": r"permission is hereby granted", "Apache-2.0": r"apache license",
    "BSD": r"redistribution and use", "Zlib": r"altered source|zlib",
    "ISC": r"permission to use, copy", "Unicode": r"unicode", "MPL": r"mozilla",
    "CC0": r"cc0|creative commons", "Unlicense": r"unlicense|public domain",
    "BSL": r"boost", "0BSD": r"permission to use", "LGPL": r"lesser general",
    "OFL": r"sil open font", "Ubuntu": r"ubuntu", "OpenSSL": r"openssl",
    "NCSA": r"university of illinois", "bzip2": r"bzip",
}


def ambiguous_v1(expr, files):
    """Rule v1 (round 1, kept only to measure the difference). True when no collected text
    matches a loose name pattern for any licence named in the declared expression. A pointer
    document that merely names a licence satisfies it, so it is NOT an acceptance gate."""
    low = "\n".join(t for _, t in files).lower()
    return not any(k.lower() in expr.lower() and re.search(p, low) for k, p in SIG_V1.items())


# Rule v2. A text is accepted for a licence only when it contains the full canonical text of
# that licence (SPDX license-list-data, files in spdx-canonical/). A text that names a
# licence or links to it does not contain the canonical body, so it cannot satisfy the rule.
CANON_DIR = os.path.join(os.path.dirname(os.path.abspath(__file__)), "spdx-canonical")
OVERRIDES = os.environ.get("NOTICE_OVERRIDES_FILE") or os.path.join(os.path.dirname(os.path.abspath(__file__)), "notice-overrides.json")
RULE = "v3 (ordered full-text fingerprint, bound overrides)"


def norm(t):
    """Lower-case alphanumerics only. Leading list markers (1. 2. * -) are dropped first so a
    numbered BSD clause and a bulleted one compare equal."""
    t = re.sub(r"(?m)^\s*(?:\d+\.|[*\-])\s+", "", t)
    return re.sub(r"[^a-z0-9]+", "", t.lower())


def canon_text(lic):
    p = os.path.join(CANON_DIR, lic + ".txt")
    return open(p).read() if os.path.exists(p) else None


_FP = {}


def fingerprint(lic):
    """Normalised canonical paragraphs. Paragraphs holding a <placeholder> (year, holder,
    signature) are skipped, as are paragraphs under 30 characters (titles); every other
    paragraph must appear in the candidate."""
    if lic not in _FP:
        t = canon_text(lic)
        if t is None:
            _FP[lic] = None
        else:
            if "END OF TERMS AND CONDITIONS" in t:  # Apache-2.0, GPL-2.0, LGPL-2.1: drop the appendix
                t = t[: t.index("END OF TERMS AND CONDITIONS")]
            segs = [x for x in re.split(r"\n\s*\n", t) if not re.search(r"<[^>]+>", x)]
            _FP[lic] = [n for n in (norm(x) for x in segs) if len(n) >= 30]
    return _FP[lic]


def has_canonical_unordered(lic, text):
    """Rule v2 matching, kept only to measure the difference. Paragraph containment with no
    order, so a text built from the right paragraphs in the wrong order passes."""
    fp = fingerprint(lic)
    if not fp:
        return False
    n = norm(text)
    return all(seg in n for seg in fp)


def has_canonical(lic, text):
    """Rule v3. Every canonical segment must occur in the candidate, each one after the end of
    the previous one, so the canonical order is part of the match."""
    fp = fingerprint(lic)
    if not fp:
        return False
    n = norm(text)
    pos = 0
    for seg in fp:
        i = n.find(seg, pos)
        if i < 0:
            return False
        pos = i + len(seg)
    return True


def expr_ok(expr, texts, match=None):
    """True when the SPDX expression is satisfied: OR needs one branch, AND needs every
    branch, X WITH E needs the canonical text of X and of the exception E, in one file each."""
    match = match or has_canonical
    toks = re.findall(r"\(|\)|[A-Za-z0-9.+\-]+", expr)
    pos = [0]

    def leaf():
        t = toks[pos[0]]
        if t == "(":
            pos[0] += 1
            v = orx()
            pos[0] += 1
            return v
        pos[0] += 1
        ok = any(match(t, x) for x in texts)
        if pos[0] < len(toks) and toks[pos[0]] == "WITH":
            exc = toks[pos[0] + 1]
            pos[0] += 2
            ok = ok and any(match(exc, x) for x in texts)
        return ok

    def andx():
        v = leaf()
        while pos[0] < len(toks) and toks[pos[0]] == "AND":
            pos[0] += 1
            v = leaf() and v
        return v

    def orx():
        v = andx()
        while pos[0] < len(toks) and toks[pos[0]] == "OR":
            pos[0] += 1
            v = andx() or v
        return v

    return orx()


def passes_v2(expr, files):
    return expr_ok(expr, [t for _, t in files])


def canonical_for(ov, expr_ids=None):
    """The override text: label line, then the unedited canonical text with the
    <year> <copyright holders> line replaced by the reviewed holder line."""
    lic = ov["elect"]
    t = canon_text(lic)
    if t is None:
        raise SystemExit("no canonical text for " + lic)
    if ov.get("holder_line"):
        out, done = [], False
        for ln in t.splitlines():
            if not done and re.search(r"<year>|<copyright holders>", ln):
                out.append(ov["holder_line"]); done = True
            else:
                out.append(ln)
        if not done:
            out = [ov["holder_line"], ""] + out
        t = "\n".join(out) + "\n"
    return t


def expr_ids(expr):
    """Licence and exception identifiers named in an SPDX expression (a trailing + dropped)."""
    toks = re.findall(r"[A-Za-z0-9.+\-]+", expr)
    return {t.rstrip("+") for t in toks if t not in ("AND", "OR", "WITH")}


SOURCE_KINDS = {"spdx-canonical": "canonical", "packaged": "accept", "upstream": "accept"}
SHA_RE = re.compile(r"^[0-9a-f]{64}$")


def sha(text):
    return hashlib.sha256(text.encode()).hexdigest()


def validate_override(key, ov, crate):
    """Bind one reviewed-override row to its crate. Returns a list of refusals (empty when the
    row is bound). Checked before any text is admitted: the row must name this crate, version
    and declared expression, give a nonempty reason, a structured text source and the SHA-256
    of the reviewed text. Hash equality against the admitted text is checked by the caller."""
    bad = []
    name, ver, expr = crate
    if not isinstance(ov, dict):
        return ["%s: row is not an object" % key]
    for f in ("crate", "version", "declared_expression", "reason", "text_source", "text_sha256"):
        if f not in ov or ov[f] in ("", None, {}):
            bad.append("%s: missing or empty field '%s'" % (key, f))
    if bad:
        return bad
    if ov["crate"] != name:
        bad.append("%s: row names crate '%s', the closure has '%s'" % (key, ov["crate"], name))
    if ov["version"] != ver:
        bad.append("%s: row names version '%s', the closure has '%s'" % (key, ov["version"], ver))
    if ov["declared_expression"] != expr:
        bad.append("%s: row records declared expression '%s', the closure declares '%s'" % (key, ov["declared_expression"], expr))
    if not isinstance(ov["reason"], str) or not ov["reason"].strip():
        bad.append("%s: reason is empty" % key)
    if not isinstance(ov["text_sha256"], str) or not SHA_RE.match(ov["text_sha256"]):
        bad.append("%s: text_sha256 is not a 64-digit lower-case hex SHA-256" % key)
    src = ov["text_source"]
    if not isinstance(src, dict) or src.get("kind") not in SOURCE_KINDS or not str(src.get("file", "")).strip():
        bad.append("%s: text_source needs a kind (%s) and a file" % (key, ", ".join(sorted(SOURCE_KINDS))))
        return bad
    mode = ov.get("mode")
    if mode not in (None, "accept"):
        bad.append("%s: unknown mode '%s'" % (key, mode))
        return bad
    want = "accept" if mode == "accept" else "canonical"
    if SOURCE_KINDS[src["kind"]] != want:
        bad.append("%s: text_source kind '%s' does not fit a %s row" % (key, src["kind"], want))
    ids = expr_ids(expr)
    if mode == "accept":
        v = ov.get("variant_of")
        if not v:
            bad.append("%s: accept row needs 'variant_of', the declared licence the text is a variant of" % key)
        elif v not in ids:
            bad.append("%s: variant_of '%s' is not in the declared expression '%s'" % (key, v, expr))
    else:
        el = ov.get("elect")
        if not el:
            bad.append("%s: canonical row needs 'elect'" % key)
        elif el not in ids:
            bad.append("%s: elected identifier '%s' is not in the declared expression '%s'" % (key, el, expr))
        elif src["file"] != el + ".txt":
            bad.append("%s: text_source file '%s' is not the canonical file for '%s'" % (key, src["file"], el))
        if not ov.get("holder_line"):
            bad.append("%s: canonical row needs 'holder_line'" % key)
        if not str(src.get("spdx_commit", "")).strip():
            bad.append("%s: canonical text_source needs 'spdx_commit'" % key)
    return bad


def selfcheck_row(expr, files):
    """Self-check of one attributed row: the text holds the canonical body of the declared licence."""
    return bool(files) and passes_v2(expr, files)


def main():
    jdir, out = sys.argv[1], sys.argv[2]
    cache_path = sys.argv[3] if len(sys.argv) > 3 else None
    cache = json.load(open(cache_path)) if cache_path and os.path.exists(cache_path) else {}
    overrides = json.load(open(OVERRIDES)) if os.path.exists(OVERRIDES) else {}
    crates = load_closure(jdir)
    rows, groups = [], {}
    raw_none, raw_fail, via_override, unresolved = [], [], [], []
    v1_pass = v2_pass = 0
    used_ov = set()
    refused = []
    v2_unordered = 0
    accepted = []
    final = {}
    for (name, ver), c in sorted(crates.items()):
        key = "%s %s" % (name, ver)
        files = packaged_files(c["dir"])
        src = "packaged in the crate"
        if not files:
            if key not in cache:
                got, label = upstream_files(c["repo"], c["dir"])
                cache[key] = {"files": got, "label": label}
            files, src = cache[key]["files"], cache[key]["label"]
        route = "fingerprint"
        if not files:
            raw_none.append((name, ver, c["expr"], c["repo"], src))
            files = []
        else:
            if not ambiguous_v1(c["expr"], files):
                v1_pass += 1
            if expr_ok(c["expr"], [t for _, t in files], has_canonical_unordered):
                v2_unordered += 1
            if passes_v2(c["expr"], files):
                v2_pass += 1
            else:
                raw_fail.append((name, ver, c["expr"], [f for f, _ in files], src))
        if not (files and passes_v2(c["expr"], files)):
            ov = overrides.get(key)
            if ov:
                used_ov.add(key)
                bad = validate_override(key, ov, (name, ver, c["expr"]))
                if not bad and ov.get("mode") == "accept":
                    fname = ov["text_source"]["file"]
                    hit = [(f, t) for f, t in files if f == fname]
                    if not hit:
                        bad.append("%s: text_source file '%s' is not among the collected files %s" % (key, fname, [f for f, _ in files]))
                    elif sha(hit[0][1]) != ov["text_sha256"]:
                        bad.append("%s: recorded text_sha256 %s does not match the admitted text %s" % (key, ov["text_sha256"], sha(hit[0][1])))
                    elif (ov["text_source"]["kind"] == "packaged") != (src == "packaged in the crate"):
                        bad.append("%s: text_source kind '%s' does not match the collected source '%s'" % (key, ov["text_source"]["kind"], src))
                    else:
                        files = hit  # only the bound, hashed file is admitted
                        route = "accept"
                        src = "%s; reviewed, kept as the crate's own text" % src
                        accepted.append(key)
                elif not bad:
                    ctext = canonical_for(ov)
                    if sha(ctext) != ov["text_sha256"]:
                        bad.append("%s: recorded text_sha256 %s does not match the admitted text %s" % (key, ov["text_sha256"], sha(ctext)))
                    else:
                        files = [("canonical", ctext)]
                        src = "SPDX %s canonical text (reviewed override, elected from '%s'); label: %s" % (
                            ov["elect"], c["expr"], ov["holder_line"])
                        route = "override"
                        via_override.append(key)
                if bad:
                    refused.extend(bad)
                    route = "unresolved"
            else:
                route = "unresolved"
        if route == "override" and not (files and passes_v2(ov["elect"], files)):
            route = "unresolved"
        if route == "unresolved":
            unresolved.append((name, ver, c["expr"], c["repo"], src if files else "no licence file found in the package or upstream"))
        rows.append((name, ver, c["expr"], c["repo"], src if files else "NONE", route))
        final[key] = (c["expr"], files, route)
        for fname, text in files:
            h = hashlib.sha256(text.encode()).hexdigest()
            g = groups.setdefault(h, {"text": text, "used": []})
            g["used"].append("%s %s (%s; %s)" % (name, ver, os.path.basename(fname), src))
    stale = sorted(set(overrides) - used_ov)
    if stale:
        refused.append("override rows that no crate needs: %s" % stale)
    # Self-check: every attributed text must hold the canonical body of the declared licence,
    # or, for a reviewed-accept row, be exactly the one text whose SHA-256 the row records.
    sc_pass, sc_fail, sc_accept = 0, [], []
    for key, (expr, files, route) in sorted(final.items()):
        if route == "accept":
            if len(files) == 1 and sha(files[0][1]) == overrides[key]["text_sha256"]:
                sc_accept.append(key)
            else:
                sc_fail.append((key, expr, "reviewed-accept text does not match the recorded SHA-256"))
        elif route != "unresolved" and selfcheck_row(expr, files):
            sc_pass += 1
        else:
            sc_fail.append((key, expr, "no attributed text" if not files else "attributed text lacks the canonical body of the declared licence"))
    if cache_path:
        json.dump(cache, open(cache_path, "w"))
    # Fatal gate: nothing is written while any row is refused, unresolved or failing the self-check.
    if refused or unresolved or sc_fail:
        for r in refused:
            print("REFUSED", r, file=sys.stderr)
        for u in unresolved:
            print("UNRESOLVED", *u, file=sys.stderr)
        for f in sc_fail:
            print("SELFFAIL", *f, file=sys.stderr)
        raise SystemExit("notice gate FAILED: %d refused, %d unresolved, %d self-check failures; %s not written" % (
            len(refused), len(unresolved), len(sc_fail), out))
    n = len(rows)
    w = []
    w.append("FOTELLA 1.1.0 THIRD-PARTY CRATE NOTICES\n")
    w.append("Licence and NOTICE text for the crates in the shipped dependency closure.")
    w.append("Generated by cargo-about 0.9.3 (closure and declared licences; config in")
    w.append("packaging/licenses/about.toml) and packaging/licenses/collate-crate-notices.py")
    w.append("(text). Closure: normal and build dependency edges of fotella-app and")
    w.append("fotella-image (carries fotella-raw-worker), all features, for the targets")
    w.append("aarch64/x86_64-apple-darwin, x86_64-pc-windows-msvc and")
    w.append("x86_64/aarch64-unknown-linux-gnu. Dev-only edges and crates reachable only on")
    w.append("other targets (android, wasm, UEFI, redox) are excluded. Fotella's own crates")
    w.append("are MIT OR Apache-2.0 (LICENSE-MIT, LICENSE-APACHE).\n")
    w.append("Licence elections for OR expressions (licence-gates gate 8) are recorded in")
    w.append("THIRD-PARTY-NOTICES.md. Elected: self_cell Apache-2.0, bytemuck MIT (r-efi MIT is also elected there; r-efi is UEFI-only and outside this closure).")
    w.append("The objc2 family and block, dispatch declare MIT or 'Zlib OR Apache-2.0 OR MIT' and are")
    w.append("elected MIT below. rawler 0.8.0 is LGPL-2.1 and is linked only into")
    w.append("fotella-raw-worker; see LICENSE-LGPL-2.1.txt and RAWLER-SOURCE-OFFER.txt.\n")
    w.append("ACCEPTANCE RULE: %s. A text counts only when it contains the full canonical text" % RULE)
    w.append("of a declared licence (SPDX license-list-data, packaging/licenses/spdx-canonical/).")
    w.append("A text that names a licence or links to it does not count. Round 1 used a")
    w.append("licence-name pattern (rule v1) and counted pointer documents as licence text.")
    w.append("Rule v1 would pass %d of %d packages; rule v2 (unordered paragraphs) passes %d; rule v3 (ordered) passes %d." % (v1_pass, n - len(raw_none), v2_unordered, v2_pass))
    w.append("")
    w.append("Packages: %d." % n)
    w.append("Rule v3 on the text found in the package or upstream: %d pass, %d fail, %d have no text (%d unresolved before review)." % (
        v2_pass, len(raw_fail), len(raw_none), len(raw_fail) + len(raw_none)))
    w.append("Resolved by reviewed override (canonical text of the declared licence): %d." % len(via_override))
    w.append("Kept as the crate's own text after review (wording variant of BSD, holder in the text; each bound to a SHA-256): %d." % len(accepted))
    w.append("Unresolved after review: %d." % len(unresolved))
    w.append("Packages whose attributed text holds the canonical body of the declared licence: %d of %d." % (sc_pass, n))
    w.append("Of %d packages, %d attributed texts hold the canonical body of a declared licence under rule %s." % (n, sc_pass, RULE.split()[0]))
    w.append("The remaining %d carry their own reviewed full BSD-2-Clause or BSD-3-Clause text. Unresolved after review: %d." % (len(accepted), len(unresolved)))
    w.append("The run stops before writing this file when any row is refused, unresolved or fails the self-check.")
    w.append("Rule version: %s. Counts from any other rule version are not comparable.\n" % RULE)
    w.append("RESOLVED BY REVIEWED OVERRIDE (%d)" % len(via_override))
    w.append("-" * 72)
    w.append("Reasons per crate are in packaging/licenses/notice-overrides.json, each bound to the crate name, version, declared expression and a SHA-256 of the reviewed text. Each takes the")
    w.append("unedited SPDX text of the elected or declared licence. The holder line comes from")
    w.append("the crate's own package metadata or pinned workspace metadata, which states no year,")
    w.append("so none is written. The objc2 family LICENSE.md is a pointer document: it names")
    w.append("MIT, Zlib and Apache-2.0 and links elsewhere without carrying any licence text.")
    for key in via_override:
        w.append("%s | declared %s | %s" % (key, final[key][0], [r for r in rows if "%s %s" % (r[0], r[1]) == key][0][4]))
    w.append("\nKEPT AS THE CRATE'S OWN TEXT AFTER REVIEW (%d)" % len(accepted))
    w.append("-" * 72)
    w.append("The text is a full licence with the holder in place of the SPDX <year> <owner> field and")
    w.append("one or two party-name words that differ from the SPDX wording. Reason per crate:")
    for key in accepted:
        w.append("%s | declared %s | %s" % (key, final[key][0], overrides[key]["reason"].split("; every other")[0]))
    w.append("\nUNRESOLVED AFTER REVIEW (%d)" % len(unresolved))
    w.append("-" * 72)
    if unresolved:
        for name, ver, expr, repo, why in unresolved:
            w.append("%s %s | %s | %s | %s" % (name, ver, expr, repo or "no repository", why))
    else:
        w.append("none")
    w.append("\nCRATE INDEX (name version | declared licence | repository | text source)")
    w.append("-" * 72)
    for name, ver, expr, repo, src, route in rows:
        w.append("%s %s | %s | %s | %s" % (name, ver, expr, repo, src))
    w.append("\nLICENCE AND NOTICE TEXTS (%d distinct texts)" % len(groups))
    for i, (h, g) in enumerate(sorted(groups.items(), key=lambda kv: sorted(kv[1]["used"])[0]), 1):
        w.append("\n" + "=" * 72)
        w.append("TEXT %d  sha256 %s" % (i, h))
        w.append("Used by:")
        for u in sorted(g["used"]):
            w.append("  " + u)
        w.append("-" * 72)
        w.append(g["text"].rstrip("\n"))
    tmp = out + ".tmp"
    with open(tmp, "w") as fh:
        fh.write("\n".join(w) + "\n")
    os.replace(tmp, out)
    print("rule", RULE)
    print("packages", n, "raw-with-text", n - len(raw_none))
    print("OLD rule v1 passes", v1_pass, "| NEW rule v3 passes", v2_pass)
    print("raw v2 fail", len(raw_fail), "raw none", len(raw_none))
    for a in raw_fail:
        print("RAWFAIL", a[0], a[1], a[2], a[3], a[4])
    for m in raw_none:
        print("RAWNONE", m[0], m[1], m[2], m[3])
    print("unordered v2 passes", v2_unordered, "| ordered v3 passes", v2_pass)
    print("natural-text pass (fingerprint)", v2_pass, "reviewed-accept", len(accepted), "override route", len(via_override), "unresolved", len(unresolved))
    print("selfcheck pass", sc_pass, "reviewed-accept", len(sc_accept), "fail", len(sc_fail))
    for f in sc_fail:
        print("SELFFAIL", *f)
    print("texts", len(groups))


if __name__ == "__main__":
    main()
