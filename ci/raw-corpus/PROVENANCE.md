# RAW corpus provenance

Fotella's hosted RAW corpus is published under release tag `raw-corpus-2026-11-03` as
`fotella-raw-corpus-2026-11-03.tar`. The earlier release, tag `raw-corpus-2026-10-31` with asset
`fotella-raw-corpus-2026-10-31.tar`, stays published and unchanged.

The `cc0/` set contains public-domain camera samples from [raw.pixls.us](https://raw.pixls.us/)
under CC0 1.0 Universal. The `josh/` set contains Josh Sutcliff's own camera files. He retains all
rights and licenses them to this repository for test use.

`manifest.json` is the authority for the archived file list, byte counts, SHA-256 digests, and
provenance. Each set's `SHA256SUMS.txt` is archived as data. The `cc0/SHA256SUMS.txt` file lists
itself with the digest of an empty file because it was written while its list was generated.
`cc0/SHA256SUMS.txt` is carried unchanged and lists only the 2026-10-31 files, so the manifest is the
authority for the files added on 2026-11-03 and consumers use it for verification.

From the repository root, verify a restored corpus with:

```sh
python3 scripts/raw-corpus.py verify --corpus /path/to/restored/root --manifest ci/raw-corpus/manifest.json
```

[codex 2026-10-31]

## 2026-11-03 sampling

The 2026-11-03 release adds 30 files to the `cc0/` set, all from
[raw.pixls.us](https://raw.pixls.us/). Each file's licence and exact `source_url` live in its
manifest entry. The site publishes these files as "Creative Commons 0 - Public Domain", linking
<https://creativecommons.org/publicdomain/zero/1.0/>; the manifest keeps that wording in
`licence_as_published` and the link in `licence_url`. Each file's SHA-256 matched the digest the site
publishes in its repository index, <https://raw.pixls.us/json/getrepository.php?set=all>.

Refused, and why:

- Canon's vendor sample images: vendor terms do not permit redistribution.
- The 146 CC BY-NC-SA 4.0 samples on raw.pixls.us: non-commercial and share-alike terms do not suit a
  republished asset.

Files are stored under sanitised names, `<make>-<model>-<site id>.<ext>`, because the site's own names
contain colons and spaces that are unsafe on Windows runners. The site id stays in the manifest as
`pixls_sample_id`.

The harvest's decode check used the worker's plain `decode` subcommand. It does not establish that the
app admits these files: the admission table holds keys for CR2, DNG and RAF only.

[claude 2026-11-03]

## 2026-11-10 full-frame addition

Release tag `raw-corpus-2026-11-10`, asset `fotella-raw-corpus-2026-11-10.tar`, holds the 48 files of
`raw-corpus-2026-11-03` unchanged plus four full-frame Canon CR3 files in a new top-level
`fullframe/` set. The 2026-11-03 release stays published and unchanged. Its manifest is kept as
`manifest-2026-11-03.json` and verifies the older tar. `manifest.json` now describes the 2026-11-10
release (52 files).

All four files are CC0 ("Creative Commons 0 - Public Domain") from [raw.pixls.us](https://raw.pixls.us/).
Each SHA-256 matches the `#sample` row of
`crates/fotella-image/measurements/raw-reservations/results.tsv`. The manifest entries carry the
source URL and site id; they do not carry the `metadata_*` and `rawler_*` fields that the 2026-11-03
entries have, because those were not re-measured.

- `fullframe/canon-eos-r5-4693.cr3`: sample 4693, EOS R5, mode 3:2, results.tsv lines 9 and 182.
- `fullframe/canon-eos-r5-4698.cr3`: sample 4698, EOS R5, mode 3:2, results.tsv lines 12 and 200.
- `fullframe/canon-eos-r5-mark-ii-7881.cr3`: sample 7881, EOS R5 Mark II, mode RAW (3:2), results.tsv lines 13 and 206.
- `fullframe/canon-eos-r5-mark-ii-7882.cr3`: sample 7882, EOS R5 Mark II, mode CRAW (3:2), results.tsv lines 14 and 212.

`FOTELLA_RAW_CORPUS` points at the restored root (it contains `cc0/`). `FOTELLA_RAW_FULLFRAME`
points at `<root>/fullframe`.

[kiro 2026-11-10]
