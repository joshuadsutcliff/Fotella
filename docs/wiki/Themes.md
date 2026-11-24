# Themes

Fotella has five theme choices and a Reduce Motion setting. Both are in the Settings panel.

## The five themes

| Choice | What it does |
|---|---|
| Follow system | Dark when the system is dark, otherwise Classic Light |
| Classic Light | The default |
| Dark | Dark palette |
| Pro grey | 18 percent neutral grey |
| OLED Black | Black palette |

The default is Classic Light, so an upgrade does not change the look of the app.

![The library in the Dark theme](../../assets/screenshots/theme-dark.png)

## Reduce Motion

Reduce Motion has three choices: Follow system (the default), always reduce motion, and never reduce motion.

## Your own colours

You can change any colour with a `theme.toml` file in the same folder as the settings file. A partial file is fine.
Tokens you do not name keep the active theme's value. Fotella reads the file once at startup, so restart to see a
change. If any line is invalid, Fotella ignores the whole file and shows the reason in the Settings panel. Fotella never
writes this file. The full token list is in `docs/theme-customisation.md`.

| System | Folder |
|---|---|
| macOS | `~/Library/Application Support/Fotella/` |
| Windows | `%APPDATA%\Fotella\` |
| Linux | `$XDG_CONFIG_HOME/fotella/` or `~/.config/fotella/` |

Related pages: [Getting Started](Getting-Started.md), [Files Fotella Writes](Files-Fotella-Writes.md).
