# Theme customisation

Any colour in Fotella's palette can be changed with a small text file.

## Location

The file is `theme.toml`, in the same directory as the settings file. On macOS that is normally `~/Library/Application Support/Fotella/`, on Windows `%APPDATA%\Fotella\`, and on Linux `$XDG_CONFIG_HOME/fotella/` or `~/.config/fotella/`. If the app is started with another settings path, the file is looked for beside that path instead.

## Syntax

A flat table, one token per line. A partial file is fine: tokens it does not name keep the active preset's value.

```toml
selection = "#ff8800"
canvas = "#202020"
scrim = "#00000080"
```

A colour is a quoted `"#rrggbb"` or `"#rrggbbaa"`, in hexadecimal digits of either case. `#rrggbb` is fully opaque, so giving it to a token that is normally translucent, such as `scrim` or `hist_red`, makes that token opaque.

The file applies on top of whichever preset is active, Classic Light, Dark, Pro 18 percent grey or OLED Black, and stays applied when Follow system changes the preset.

## When a file is refused

Refusal is whole-file. Any one of these means no customisation is applied at all, the active preset is used as it is, and the reason appears in the settings panel and the status line, naming the file and the key or error:

- a key that is not in the token list below
- a value that is not a string, or a colour in another form
- malformed TOML, or text that is not valid UTF-8
- a path that cannot be read, or that is a directory or another non-regular file
- a file larger than 64 KiB

No file at all is not an error, and nothing is shown. Fotella never writes to this file.

## Restart needed

The file is read once, when the app starts. Restart Fotella to see a change.

## Tokens

| Token | Meaning |
|---|---|
| `menu_bar` | The menu bar. |
| `ink` | Menu titles and every primary label. |
| `toolbar` | The toolbar band, the Edit sidebar and the stock background. |
| `rule` | The line under the toolbar and the rail's edge. |
| `rule_soft` | The softer line above the toolbar's rule. |
| `field` | The search field's fill. |
| `field_border` | The search field's border, and the edge of a tool button shown as on. |
| `rail` | The rail below its rows. |
| `rail_row` | A folder row. |
| `rail_header` | The rail section header's fill. |
| `rail_header_shade` | The rail section header's bevel line. |
| `rail_text` | Folder row and header text. |
| `rail_selected` | The selected folder row. |
| `rail_selected_text` | The selected row's text. |
| `canvas` | A folder section's body. |
| `header_band` | A folder section's header band. |
| `active_header` | The selected folder's header band. |
| `active_body` | The selected folder's body. |
| `title` | The folder title. |
| `date` | The folder date and thumbnail captions. |
| `prompt` | The Add a description prompt. |
| `faint` | Faint secondary labels. |
| `folder_edge` | The large folder icon's edge. |
| `folder_fill` | The large folder icon's fill. |
| `selection` | The selected thumbnail's outer outline, focus frames and the stock primary colour. |
| `selection_inner` | The selected thumbnail's inner outline, and crop grips. |
| `straighten_grid` | The Straighten panel's level grid over the photo, translucent where drawn. |
| `photo_ink` | The crop tool's shade over the photo and its grip edges. |
| `menu_hover` | A hovered menu item. |
| `strip` | The facts strip. |
| `strip_text` | The facts strip's text. |
| `tray` | The selection tray, left. |
| `tray_actions` | The action half of the tray. |
| `tray_label` | The word Selection in the tray. |
| `button_label` | The labels under Email, Print and Export. |
| `share` | The Share button. |
| `stage` | The stage behind the photo. |
| `tab_off` | An unselected sidebar tab. |
| `tool_text` | Tool names under the tiles. |
| `hist_text` | The camera information text. |
| `caption_field` | The caption field. |
| `disabled` | Disabled text and icons. |
| `placeholder` | A placeholder cell while its thumbnail decodes. |
| `failed` | A cell whose thumbnail failed. |
| `strip_badge` | The STRIP badge. |
| `held` | A held photo's frame in the tray. |
| `scrim` | The modal scrim over the whole window. |
| `warn` | The settings panel's warning text. |
| `warning` | The palette's warning hue. |
| `strip_notes` | The facts strip's right-hand notes. |
| `on_accent` | Text and glyphs on a saturated fill. |
| `stage_text` | Text on the Edit stage. |
| `hist_red` | The histogram's red channel. |
| `hist_green` | The histogram's green channel. |
| `hist_blue` | The histogram's blue channel. |
| `tool_hover` | A hovered flat tool button. |
| `pressed` | A pressed button. |
| `raised_hover` | A hovered raised button or rail row. |
| `raised` | A raised button at rest. |
| `tool_on` | A tool button shown as on. |
| `share_hover` | The Share button hovered. |
| `share_disabled` | The Share button disabled. |
| `share_edge` | The Share button's edge. |
| `glyph_ink` | Glyph ink. |
| `glyph_blue` | Glyph blue. |
| `glyph_blue_light` | Glyph light blue. |
| `glyph_red` | Glyph red. |
| `glyph_yellow` | Glyph star yellow. |
| `glyph_folder_front` | The folder glyph's front. |
| `glyph_folder_back` | The folder glyph's back tab. |
| `glyph_folder_edge` | The folder glyph's edge, a muted brown. |
