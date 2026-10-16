# The library and its index

`grainfold-catalog`

## The model

Your photos stay where they are. grainfold walks the folders you point it at, records what it finds, and
writes nothing into those folders except the sidecar edit files that Picasa also used.

The scanner prunes excluded directories before descending into them rather than filtering afterwards, so
pointing it at a home directory does not cost a walk through every cache folder on the disk. The default
exclusions include the scratch directories Picasa itself created, `#db3`, `#db3_d`, `#cache`, `#tmp` and
`#tmp_d`, and `.picasaoriginals`, the folder Picasa used to keep untouched copies of edited photos.

Symlink traversal is off by default. That is not a performance choice. It is the lesson from running Picasa
under Wine, where the compatibility layer mapped a virtual drive to the filesystem root by default and
Picasa's first-run scan cheerfully began indexing the entire Mac. A photo manager that follows links out of
the tree you pointed it at is a photo manager that will surprise you.

## The index

The index is SQLite, statically linked so there is no system dependency, and it is written to a cache
directory rather than into your photos. It is keyed on path, so re-scanning is idempotent: the same folder
scanned twice produces the same rows, not duplicates.

The index is a **projection**. It exists to make queries fast. If it is deleted or corrupted, the next scan
rebuilds it from the photos and their sidecars. Nothing is lost. This is why the index is allowed to be
unambitious.

## The sidecar file

`.picasa.ini` is the file Picasa wrote next to photos in a folder, holding per-folder settings and per-file
edits: crop rectangles, stars, captions, keywords, rotation, red-eye markers and album membership.

The hard requirement is that grainfold must be able to read one, change one value, and write it back
**without disturbing anything else**. Picasa wrote keys that only Picasa understood, and a file may have
been written by a version of the software nobody has anymore. A generic INI library will normalise
whitespace, reorder keys, drop comments and discard keys it does not recognise. For a configuration file
that is fine. For someone's edit history it is data loss.

So the sidecar is modelled as an **ordered list of verbatim lines**, not as a map. Known keys get typed
accessors layered on top. Everything else, including comments, blank lines, key order, exact spacing and
whether the file uses CRLF or LF, is carried through untouched. Setting a value is surgical: it rewrites
exactly one line and leaves the rest alone.

The tests are the point of this module. One parses a sidecar containing keys the parser does not model,
writes it back, and asserts the output is byte-for-byte identical to the input. Another changes a single
value and asserts exactly one line differs.

## What is not done

- Migration from a real Picasa library into the index is in progress.
- Face-name migration is gated on proving how names map across Picasa's files. It is recorded as unproven
  rather than assumed.
- The canonical media extension list now lives in `grainfold-image` and is imported, so the two cannot drift.
