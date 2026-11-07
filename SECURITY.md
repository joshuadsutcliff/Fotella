# Security policy

## Supported versions

Fotella is unreleased (version 1.0.0). There is no supported release. Only the
`main` branch is considered, and fixes land there.

## Reporting a vulnerability

Do not open a public issue for a security problem. Once this repository is
public, report privately through GitHub private vulnerability reporting (the
"Report a vulnerability" button on the repository's Security tab). While the
repository is private, report directly to the maintainer.

No response times are promised.

## What is in scope

- Untrusted image files are parsed. Crashes, hangs, memory exhaustion or
  incorrect memory behaviour triggered by a crafted image are in scope.
- RAW decoding is isolated in a separate `fotella-raw-worker` process. The
  parent side (`crates/fotella-image/src/raw/isolated.rs`) bounds the worker
  with a preflight file size check, a wall-clock timeout (30 seconds by
  default) and a resident-memory ceiling sampled while it runs, and kills and
  reaps the child on every exit path. A way around these bounds is in scope.
- Sidecar files are written beside the user's photos. Anything that lets a
  crafted file cause writes outside the intended location, or corrupt or
  overwrite an original photo, is in scope.

## Network behaviour

A search of `crates/fotella-app` and `crates/fotella-ui` (source and
`Cargo.toml`) for `reqwest`, `ureq`, `hyper`, `TcpStream` and `http::` found no
matches on 2026-11-02, and these two crates make no network calls in normal
use. This covers only those two crates; other workspace crates were not
searched for this statement.
