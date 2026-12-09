# RAW corpus hosts and restore (WI-02)

Date: 2026-11-10. Release: `raw-corpus-2026-11-10` (52 files, asset
`fotella-raw-corpus-2026-11-10.tar`). The older `raw-corpus-2026-11-03` and `raw-corpus-2026-10-31`
releases stay published and unchanged.

## Hosts that hold the corpus

| Host | Path | State |
|---|---|---|
| macos-build-host | `/Users/josh/Fotella-Corpus/raw-2026-11-10` | restored and verified 2026-11-10 (52 files). Verified again 2026-11-11 by lane R: `verified 52 files`, exit 0 |
| macos-build-host | `/Users/josh/Fotella-Corpus/fullframe-2026-11-08` | the four full-frame CR3 files for `FOTELLA_RAW_FULLFRAME`, present 2026-11-11 |
| macos-build-host | `/Users/josh/Fotella-Corpus/raw-2026-11-03` | older release, verified (48 files) |
| macos-build-host | `/Users/josh/Fotella-Corpus/raw` | stale 2026-10-31 set, 10 non-checksum cc0 files, not usable for the ignored suite |
| plex | unverified | not checked in this lane |
| sigmagamehostvm | unverified | not checked in this lane |

## Restore command

From a checkout of the repository, with `gh auth status` logged in:

```sh
mkdir -p /path/to/scratch/dl /path/to/corpus
gh release download raw-corpus-2026-11-10 --pattern fotella-raw-corpus-2026-11-10.tar --dir /path/to/scratch/dl
tar -xf /path/to/scratch/dl/fotella-raw-corpus-2026-11-10.tar -C /path/to/corpus
python3 scripts/raw-corpus.py verify --corpus /path/to/corpus --manifest ci/raw-corpus/manifest.json
export FOTELLA_RAW_CORPUS=/path/to/corpus
export FOTELLA_RAW_FULLFRAME=/path/to/corpus/fullframe
```

The verify step prints `verified 52 files`. The asset is 1,433,507,840 bytes with SHA-256
`7bf79647ffa3410340411ca5a4ce1c552e19f012777555d7ff2560a606c4f041`.

To restore the 2026-11-03 set instead, use tag `raw-corpus-2026-11-03` and
`ci/raw-corpus/manifest-2026-11-03.json`; verify prints `verified 48 files`.

## Variables

- `FOTELLA_RAW_CORPUS`: a root that contains `cc0/` and `josh/`.
- `FOTELLA_RAW_FULLFRAME`: the `fullframe/` directory (four CR3 files). The full-frame test reads this
  variable and not `FOTELLA_RAW_CORPUS`.

[kiro 2026-11-10]
