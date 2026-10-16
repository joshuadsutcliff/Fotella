# Criterion 1: a real Picasa-written sidecar, produced and proved

Status: **MET** 2026-10-16. Round 4's gate on criterion 1 can lift.

The one thing every prior round left open was that grainfold's `.picasa.ini` writer had only ever
been tested against a fixture reconstructed from format strings pulled out of `Picasa3.exe`. A real
sidecar now exists, written by Picasa 3.9.141.259 under Wine 11 on this machine, and grainfold's
parser round-trips it byte for byte.

## Why it had never been done

`.picasa.ini` is written when Picasa flushes a DIRTY folder or photo object, not when it scans. A
folder Picasa has merely indexed has nothing to write, which is why the RE phase's run produced 25
real `.pmp` files and no sidecar at all.

Worse, that run ended in `wine taskkill`. Kiro's static analysis of the binary found the writer is a
serializer, `0x68ac80` for the generic sections plus `0x68b320` for the `[Picasa]` photo keys, reached
only from the folder-persistence orchestrators `0x696000` and `0x69b240` on a clean flush. A hard kill
skips the flush, so the run never had a chance of producing a sidecar. That is the whole explanation.

Kiro's string claims were checked against the binary: at file offset `0x8a77e8` sit `%s=%s`,
`[encoding]`, `utf8=1`, `[Picasa]`, `star=yes`, `caption=%s`, `keywords=%s`, `crop=rect64(%s)`, and the
`.picasa.ini` literal is at file offset 8915564, which is exactly the VMA reported.

## How it was produced

Picasa's window under Wine 11 is a native Cocoa window, not X11, so no X server was needed. It was
driven with `cliclick` for the pointer and `osascript` System Events for keys, scoped to the process
id, with a screenshot check at each step.

- Run 1: select `photo_1.jpg`, press the toolbar Star button. `.picasa.ini` appeared within seconds at
  25 bytes. Then add a caption in the edit view. It was rewritten at 43 bytes.
- Then grainfold wrote a `[grainfold.edit:photo_1.jpg]` section, making 88 bytes.
- Run 2: relaunch with that file in place, rotate `photo_2.jpg`. Picasa rewrote the file at 139 bytes.

Two things were kept read-only throughout, with mtimes recorded before and after, and a sandbox profile
that denied kernel writes to both: `/tmp/codex-picasa-run-20261015/wine11-prefix` (unchanged,
Oct 15 18:01:16) and `~/.hermes/cache/scratch/picasa/payload` (unchanged, Oct 15 17:44:07).

## The proof, and the coordinator's independent reproduction

Fixtures now live at `crates/grainfold-catalog/tests/fixtures/`, marked `-text` in `.gitattributes` so
git cannot normalise their CRLF. The test is `crates/grainfold-catalog/tests/picasa_real.rs`, written by
the coordinator rather than taken from the producing agent, and it passes: **5 tests, 0 failures**.

1. All three Picasa-written sidecars round-trip byte for byte through `PicasaIni::parse` and
   `to_string_lossless`.
2. Picasa writes CRLF and no BOM.
3. The grainfold edit section survives a Picasa rewrite. The strongest form of this is asserted: the
   139-byte Picasa output begins with the exact 88 bytes grainfold wrote, so Picasa appended its own
   section rather than regenerating the file. `exposure=0.75` is still readable through `read_stack`.
4. A Picasa scan does not rewrite a sidecar it only scanned. The file's sha256 is identical before
   launch and after startup.
5. Picasa's own keys read back through the parser: `star=yes`, `backuphash=12061`,
   `rotate=rotate(1)`.

The workspace total is now 106 tests, 0 failures.

## Findings that change the fixture model

- **`caption=` is not what Picasa writes for a JPEG in 3.9.** It embedded the caption in the JPEG as
  XMP `dc:description` plus an IPTC "Photoshop 3.0" block, and wrote `backuphash=` into the sidecar
  instead. The reconstructed round-1 fixture's `caption=` under a JPEG section does not match observed
  behaviour. Whether `caption=` is still used for formats Picasa cannot embed into, such as BMP, is
  untested. This does not invalidate the writer, which preserves `caption=` losslessly either way, but
  the fixture's claim to realism was wrong on this point.
- Picasa writes during the session, not at exit, and it rewrites the whole file while keeping unknown
  sections in order and appending new sections at the end. There are no blank lines between sections.
- Picasa tolerates a foreign `[grainfold.edit:<file>]` section and leaves it intact. That was the open
  risk and it is now settled by observation rather than inference.

## Not covered

Behaviour when a foreign section sits BETWEEN Picasa's own keys, rather than after them. Only the
append-after case was exercised. Folder-level `[Picasa]` keys, `crop`, `filters` and albums follow the
same route and were not captured.


## Appendix: the non-interactive route, tested and closed

A parallel lane tried to produce a sidecar without driving the GUI, so that the result would not depend
on input automation. It failed, and the failure is a useful result rather than a gap, because it rules the
route out for anyone who tries it again.

What was tested, each ending in a clean close rather than a kill:

- A pre-existing sidecar plus a rescan. Picasa parsed the sidecar into `db3` and left the file
  byte-identical through startup, indexing and shutdown, sha256 `4396dc9f...a0669e` before and after.
- A cache-only mutation: a caption rewritten directly in `imagedata_caption.pmp` in `db3`. It stayed in
  the cache and was never flushed to the folder sidecar.
- An externally changed sidecar, and a newly added JPEG in a watched folder, both with `touch`. The
  sidecar stayed byte-identical, and 20 seconds into a live run `thumbindex.db` still had not registered
  the new file. This Wine build did not deliver a usable live folder watch.
- A bounded string inventory of `Picasa3.exe` for command-line switches: `/nosplash`, `/register`,
  `/unregister`, `/reconfig`, `/StiDevice` and disc-burning `option_*` strings, and no scan, rescan,
  help or sidecar-write switch.

**A hypothesis this falsifies.** The static lane suggested the most promising non-GUI lever was to get a
change into the `db3` cache and then let Picasa close cleanly, on the theory that shutdown reconciles the
cache into the folder sidecar. That was tested directly and it does not happen. The cache and the sidecar
are not reconciled on shutdown.

The conclusion matches the static analysis from the other direction: a write requires a Picasa-originated
dirty event on the folder or photo object, and no non-interactive input available here creates one. The
GUI route is the only one that works on this machine.

**Operational note for reuse.** A strict `(deny network*)` sandbox profile stops Wine from starting at all:
`wineserver: bind: Operation not permitted`. Wine needs a Unix-socket allowance. The working profile keeps
`(allow network-outbound (to unix-socket))` while denying all other network operations, which still blocks
Picasa's dead outbound services.
