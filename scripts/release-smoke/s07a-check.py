#!/usr/bin/env python3
"""S07a persistence assertion (P7-I7b verbs, P7-I4 follow-up), shared by the
macOS and Linux smoke legs. Reads what the edit-script verbs caption=,
keywords=, album-title=, album-description= and text= stored, straight from the
files the app wrote, and compares a digest of the read-back values with a digest
of the values the script sent.

usage: python3 -I s07a-check.py HOME

Prints one `key=value` line per fact and a final `RESULT PASS` or
`RESULT FAIL <reasons>`. Exit 0 on PASS, 1 on FAIL. The values are code points,
so this file stays ASCII and does not depend on the locale.
"""
import hashlib
import os
import sys
import urllib.parse

# Tokyo camera, photo management, Cafe Muenchen (the same strings as the smoke).
S1 = "東京カメラ"
S2 = "照片管理"
S3 = "Café Münchën"


def parse_ini(path):
    """{section: {key: value}} from a sidecar or album book, read as UTF-8."""
    sections, cur = {}, None
    with open(path, "rb") as fh:
        text = fh.read().decode("utf-8")
    for line in text.splitlines():
        line = line.rstrip("\r")
        if line.startswith("[") and line.endswith("]"):
            cur = sections.setdefault(line[1:-1], {})
        elif "=" in line and cur is not None:
            k, v = line.split("=", 1)
            cur[k] = v
    return sections


def digest(fields):
    h = hashlib.sha256()
    for f in fields:
        h.update(f.encode("utf-8"))
        h.update(b"\n")
    return h.hexdigest()


def main(home):
    fails = []
    sidecars, books = [], []
    for root, _dirs, files in os.walk(home):
        for name in files:
            if name == ".fotella.ini":
                sidecars.append(os.path.join(root, name))
            elif name == "fotella-albums.ini":
                books.append(os.path.join(root, name))
    print("sidecars_found=%d" % len(sidecars))
    print("album_books_found=%d" % len(books))
    # The album record: title S3, description S2.
    token = None
    got_title = got_desc = ""
    for b in books:
        for sec, kv in parse_ini(b).items():
            if sec.startswith("fotella.album:") and kv.get("title") == S3:
                token = sec.split(":", 1)[1]
                got_title, got_desc = kv.get("title", ""), kv.get("description", "")
    if token is None:
        fails.append("album-record-absent")
    # The photo: caption S1, keywords S2,S3, member of the album, text op S1.
    got_caption, got_keywords, got_text, got_member = "", "", "", ""
    for s in sidecars:
        secs = parse_ini(s)
        for sec, kv in secs.items():
            if sec.startswith("fotella.meta:") and kv.get("caption") == S1:
                got_caption = kv["caption"]
                got_keywords = kv.get("keywords", "")
                got_member = "yes" if token and token in kv.get("albums", "").split(",") else "no"
                photo = sec.split(":", 1)[1]
                edit = secs.get("fotella.edit:" + photo, {})
                enc = edit.get("text", "")
                if enc.startswith("text(") and "," in enc:
                    got_text = urllib.parse.unquote(enc[len("text("):].split(",", 1)[0])
    if not got_caption:
        fails.append("caption-absent")
    if got_keywords != S2 + "," + S3:
        fails.append("keywords-mismatch")
    if got_member != "yes":
        fails.append("album-membership-absent")
    if got_text != S1:
        fails.append("text-op-absent-or-mismatch")
    expected = digest([S1, S2 + "," + S3, S3, S2, S1, "yes"])
    readback = digest([got_caption, got_keywords, got_title, got_desc, got_text, got_member])
    print("expected_digest=" + expected)
    print("readback_digest=" + readback)
    if expected != readback and not fails:
        fails.append("digest-mismatch")
    if fails:
        print("RESULT FAIL " + " ".join(fails))
        return 1
    print("RESULT PASS")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1]))
