# RAW fixture provenance

- File: `canon-eos-r5-mark-ii-7884.cr3`
- Camera: Canon EOS R5 Mark II
- Mode: CRAW (3:2). The site notes this sample as APS-C mode, and the worker decodes it to 5376 x 3574.
- Origin: [raw.pixls.us](https://raw.pixls.us/), <https://raw.pixls.us/getfile.php/7884/nice/Canon - EOS R5 Mark II - CRAW (3:2).CR3>
- License: [CC0 1.0 public-domain dedication](https://creativecommons.org/publicdomain/zero/1.0/)
- SHA-256: `6a597497776a6abbfab8fcf12d0086ac7a3f8afea2879d61accf6bbf48d357d7`
- Verified: 2026-11-03 against the site's published digest and the corpus manifest
- Size: 7,564,960 bytes

This is the smallest CR3 in the corpus, about the size of the 7,489,116-byte `eos20d-raw.cr2` already
committed in `crates/fotella-app/tests/fixtures/raw/`. It is committed so the test runs on a machine that
has only this repository. The fixture decodes through the worker's plain
`decode` subcommand, and the app's admission path refuses CR3 today.

[claude 2026-11-03]
