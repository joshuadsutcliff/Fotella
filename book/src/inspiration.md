# Inspiration

## The legacy photo manager

The legacy photo manager was Google's desktop photo organiser, from 2004 until its retirement in 2016. It was free, it was
fast, and it took a position that almost nothing since has taken: **your photos stay where they are.**

The legacy photo manager did not import. You pointed it at the folders you already had, and it read them in place, building an
index off to the side. Edits were stored as instructions in a small file next to the picture, and the
original was copied into a hidden folder if it needed to be changed at all. Uninstalling the legacy photo manager left your
photos exactly as they were. Nothing was locked in.

It also had a dense, information-rich interface that a professional could work in, with a thumbnail grid
that stayed responsive at scale, an editable "photo tray" of selections, and keyboard shortcuts for
everything.

fotella keeps that model. The in-place scan, the sidecar edit files, the originals preserved, and the
dense grid are all deliberate continuations, not coincidences.

## What taking it apart told us

The legacy photo manager was reverse engineered for this project, in a mixture of static analysis and actually running it.
The findings that shaped the design:

**The catalogue is not a database.** The legacy photo manager stored its library as a set of column files, one per field, with
a small header carrying a magic number, a type tag and an element count, followed by the raw values. Each
column is a single field's values for every photo, packed in order. This is a real design decision, and a
good one: reading one field for the whole library touches one contiguous file.

**The type system is tiny and strict.** Eight tags, covering strings, 1, 2, 4 and 8 byte integers and
doubles, and the format is validated on read. Our reader is read-only and validates the header strictly,
because a misread of the element count would silently double or halve every column.

**Editing was non-destructive by construction.** The legacy sidecar holds the crop, the star, the
caption, the keywords and the rotation as text. It also holds keys that only the legacy photo manager understood, and it must
survive a round trip through a program that does not understand them. fotella reads and writes that file
and preserves every byte it does not model, which is why it does not use an off-the-shelf INI library.

**The thumbnail store was a packed block file with five size tiers.** fotella builds its own, for the same
reason: a rescan must not regenerate work.

**Faces used a 2006 technique called elastic bunch graph matching**, driven by a trained model shipped inside
the program. That is not retained. It is superseded, and the replacement is a modern free model, running
locally.

## What is deliberately not continued

- **The upload and sharing targets.** The legacy photo manager uploaded to the legacy app's web albums, Google Plus, Blogger, TiVo and
  others. Every one of those destinations is gone or changed. There is no point rebuilding a client for a
  service that no longer exists.
- **CD burning and gift discs, and the screen saver.** Products of their moment.
- **The custom skin format.** The legacy photo manager's interface was driven by 2,909 declarative layers across more than
  fifty namespaces. That system is not interpreted. The layout and the feel are reproduced in modern code,
  which is what a rebuild should do.
- **The 52 compiled image filters.** Their pixel maths was not recovered and does not need to be. A modern
  filter set replaces them.

## The modernisation

The legacy photo manager was eclipsed by tools that added what it never had: colour-managed RAW editing, a real video
pipeline, cloud integration, and the compute to do machine learning locally. fotella takes the legacy photo manager
model and adds the things that have since become standard. See [The feature set](features.md).
