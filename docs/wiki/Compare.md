# Compare

Compare shows a photo before and after your edits, so you can judge an edit without stepping through Undo. It lives on
the [Edit screen](Editing.md).

## The controls

The Edit screen toolbar has `A`, `AB`, `AA`, and **Hold Before** buttons (`compare.png`).

| Control | What it shows |
|---|---|
| `AB` | Before on the left, After on the right |
| Hold Before | The Before view for as long as you hold the button |

![Compare (AB): the Before pane in colour on the left and the After pane in black and white on the right](../../assets/screenshots/compare.png)

## What "Before" means

Before is your edit record with every edit removed except the ones that decide the frame. Rotate, Flip, Crop, and
Straighten stay in Before. Every other edit is dropped. Before and After therefore show the same part of the photo, and
one pan or zoom moves both panes (`crates/fotella-ui/src/gallery/compare.rs:1-9`, `:52-58`).

In the screenshot, the photo has B&W applied. The left pane shows the colour original frame. The right pane shows the
black and white result.

## Hold Before

Press and hold **Hold Before** to see the Before view. Release it to return to the edited view. The animation below
presses Hold Before twice on a black and white edit.

![Pressing Hold Before twice on a black and white edit to show the colour Before view](../../assets/screenshots/compare-toggle.gif)

## Limits

Compare and Hold Before are disabled while a tool is open or the photo is still rendering (see [Editing](Editing.md)).

Related pages: [Editing](Editing.md), [Keyboard Shortcuts](Keyboard-Shortcuts.md).
