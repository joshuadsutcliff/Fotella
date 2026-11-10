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
            for it in lst:
                if it["type"] == "file" and PAT.match(it["name"]):
                    txt = urllib.request.urlopen(it["download_url"]).read().decode("utf-8", "replace")
                    found.append(((d + "/" if d else "") + it["name"], txt))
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


SIG = {
    "MIT": r"permission is hereby granted", "Apache-2.0": r"apache license",
    "BSD": r"redistribution and use", "Zlib": r"altered source|zlib",
    "ISC": r"permission to use, copy", "Unicode": r"unicode", "MPL": r"mozilla",
    "CC0": r"cc0|creative commons", "Unlicense": r"unlicense|public domain",
    "BSL": r"boost", "0BSD": r"permission to use", "LGPL": r"lesser general",
    "OFL": r"sil open font", "Ubuntu": r"ubuntu", "OpenSSL": r"openssl",
    "NCSA": r"university of illinois", "bzip2": r"bzip",
}


def ambiguous(expr, files):
    """True when no collected text matches any licence named in the declared expression."""
    low = "\n".join(t for _, t in files).lower()
    return not any(k.lower() in expr.lower() and re.search(p, low) for k, p in SIG.items())


def main():
    jdir, out = sys.argv[1], sys.argv[2]
    cache_path = sys.argv[3] if len(sys.argv) > 3 else None
    cache = json.load(open(cache_path)) if cache_path and os.path.exists(cache_path) else {}
    crates = load_closure(jdir)
    rows, missing, groups, amb = [], [], {}, []
    for (name, ver), c in sorted(crates.items()):
        files = packaged_files(c["dir"])
        src = "packaged in the crate"
        if not files:
            key = "%s %s" % (name, ver)
            if key not in cache:
                got, label = upstream_files(c["repo"], c["dir"])
                cache[key] = {"files": got, "label": label}
            files, src = cache[key]["files"], cache[key]["label"]
        if not files:
            missing.append((name, ver, c["expr"], c["repo"], src))
            rows.append((name, ver, c["expr"], c["repo"], "NONE"))
            continue
        rows.append((name, ver, c["expr"], c["repo"], src))
        if ambiguous(c["expr"], files):
            amb.append((name, ver, c["expr"], [f for f, _ in files], src))
        for fname, text in files:
            h = hashlib.sha256(text.encode()).hexdigest()
            g = groups.setdefault(h, {"text": text, "used": []})
            g["used"].append("%s %s (%s; %s)" % (name, ver, os.path.basename(fname), src))
    if cache_path:
        json.dump(cache, open(cache_path, "w"))
    w = []
    w.append("FOTELLA 1.0.0 THIRD-PARTY CRATE NOTICES\n")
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
    w.append("rawler 0.8.0 is LGPL-2.1 and is linked only into fotella-raw-worker; see")
    w.append("LICENSE-LGPL-2.1.txt and RAWLER-SOURCE-OFFER.txt.\n")
    w.append("Packages: %d. With text: %d. Without text: %d.\n" % (len(rows), len(rows) - len(missing), len(missing)))
    w.append("NO LICENCE TEXT FOUND (%d)" % len(missing))
    w.append("-" * 72)
    if missing:
        w.append("These crates ship no licence file in their package and none was found upstream.")
        w.append("Their declared licence is listed. No text is supplied for them.")
        for name, ver, expr, repo, why in missing:
            w.append("%s %s | %s | %s | %s" % (name, ver, expr, repo or "no repository", why))
    else:
        w.append("none")
    w.append("\nTEXT FOUND BUT DOES NOT MATCH THE DECLARED LICENCE (%d)" % len(amb))
    w.append("-" * 72)
    if amb:
        w.append("The text below is what the package or upstream carries. It does not contain the")
        w.append("wording of any licence named in the crate's declared expression. Review needed.")
        for name, ver, expr, fl, src in amb:
            w.append("%s %s | declared %s | files %s | %s" % (name, ver, expr, ", ".join(fl), src))
    else:
        w.append("none")
    w.append("\nCRATE INDEX (name version | declared licence | repository | text source)")
    w.append("-" * 72)
    for name, ver, expr, repo, src in rows:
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
    open(out, "w").write("\n".join(w) + "\n")
    for a in amb:
        print("AMBIGUOUS", a[0], a[1], a[2], a[3])
    print("crates", len(rows), "with text", len(rows) - len(missing), "missing", len(missing), "texts", len(groups))
    for m in missing:
        print("MISSING", m[0], m[1], m[2], m[3])


if __name__ == "__main__":
    main()
