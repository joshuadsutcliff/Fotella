# The interface

`grainfold-ui`

## Choosing a toolkit was a measurement, not a preference

The interface toolkit was the single largest technical risk in the project, so it was decided by
measurement rather than taste. Two candidates were built against an identical workload: a virtualised grid
of 50,000 items, scrolled at 3000 pixels per second, zoomed continuously, and jumped around at random,
with a churn mode that forces fresh GPU textures onto newly visible items.

iced 0.14 was adopted. On this Apple M4, at 60 Hz, it lost no presented frames in any phase. egui 0.37 was
built as the recorded fallback and also performs well, with tighter frame pacing but **2.2 times the memory**
under texture churn, because it allocates a GPU texture per image where iced packs them into an atlas.

The measured numbers, and the decision document behind them, are in the repository under
`docs/build-reports/`.

## The grid is one widget, not fifty thousand

The first version built a widget per visible cell. It worked, but at the smallest zoom levels, where
roughly 500 cells are on screen, its frame pacing degraded, with intervals regularly exceeding 25
milliseconds.

The grid was then rewritten as **a single custom widget**: one layout node inside a scroll container,
culled to the visible region, drawing images, quads and text directly. It reports its visible region back to
the application, so the app requests exactly the thumbnails it is about to draw and no others.

The result was the intended one. At the smallest zoom, p95 frame intervals went from about 21 milliseconds
to 17.2, and intervals over 25 milliseconds went from as many as 15 per run to **zero** in every run.

The honest caveat, recorded by the person who did the work: the win is pacing, not raw throughput. With
presentation synchronisation off, the single-widget version is slower in absolute terms than the
widget-per-cell version, and caption text had to be shaped once and cached rather than re-shaped every
frame to recover it.

## Loading

The interface thread never decodes. A decode pool sits behind a small trait, results stream back as they
complete, the most recently requested items are served first, and anything that scrolled out of view while
waiting is dropped rather than decoded.

Thumbnails are kept in a bounded budget of 4,000, evicting the furthest from the current view first, so
scrolling through a very large library does not grow memory without limit.

## What is not done

- Themes are not implemented. Dark, light and OLED, and user customisation, are designed and absent.
- The dialog system, the editor, albums, the timeline, people and places views are absent.
- Only the scripted benchmark and the unit tests exercise scrolling and dragging. No human has judged the
  feel of it by eye.
