# Reading legacy libraries

`fotella-legacy`

The point of this crate is that someone who used the legacy photo manager for a decade should not lose that decade.

## The format

The legacy photo manager did not use a database. It stored its library as a set of column files, one file per field, each
holding that field's value for every photo, packed in order. The file is named after the table and the
field it belongs to.

The layout is a small header followed by the values: a magic number, a type tag, a fixed field, the type tag
again, and an element count, then the values themselves, contiguous.

Eight type tags cover the whole format: two string variants, and 1, 2, 4 and 8 byte numeric types. The
reader validates the header strictly, including the magic number and the element count, and rejects a file
that does not match rather than guessing.

## Settling the one ambiguity

The original analysis could not determine whether the element count stored in the file was the count itself
or a shifted form, because the structure holds `(count << 1) | flag` in memory, where the low bit records
whether the buffer is borrowed. A misreading would double or halve every column, which would be silent and
catastrophic.

This was settled empirically rather than by argument. The legacy photo manager was run under a Windows compatibility layer
against a disposable folder containing three generated images, with networking blocked and the host
filesystem deliberately unmapped so it could not go wandering. It wrote 25 real column files.

The counts in those files are odd numbers, which a shifted form cannot produce with the flag clear, and the
file sizes match exactly: a file with nine one-byte values is 20 bytes of header plus 9, not plus 18. **The
on-disk count is the raw count.** The reader now validates that, and a `.pmp` whose size does not match its
declared count is rejected.

Along the way the same run produced a useful negative result: the type tags that some accounts described as
routing to one set of functions actually route through a thread-safety wrapper first, which is why the
disassembly appeared to disagree with itself. That is now understood rather than a mystery.

## What is not done

- Migration into the index is in progress.
- Face names are **not** migrated. The mapping between the legacy photo manager's contacts file, its per-photo face rectangles
  and its album records has not been proven, and it is recorded as an open gate rather than promised.
- Writing `.pmp` files is deliberately out of scope. Reading someone else's format is a migration path;
  writing it is a commitment to a dead one.
