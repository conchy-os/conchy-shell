# Conchy Shell Configuration Specification

`conchy-shell` is configured in **KDL**, like the rest of Conchy OS, through
`conchy-config`. Three files live in `~/.config/conchy/`:

| File | Written by | What it holds |
|---|---|---|
| `shell.kdl` | you, and the settings editor (one node at a time) | everything in the settings window |
| `state.kdl` | the shell | dock pins, service modes, Night Light and the automatic power profile preference |
| `theme.kdl` | the theme picker, and you | colors and radius scale |

Anything left out takes its default. `conchy-shell --validate` parses all three
and says where one gave up.

### Quill

The shell exports the active palette to
`$XDG_CONFIG_HOME/conchy/themes/Conchy.tdesktop-theme` (normally under
`~/.config`). In Quill's Appearance settings, import this file once and turn
off chat wallpapers and automatic night mode. Keep **Use system window frame**
off on Wayland. Quill watches the imported file, including atomic replacements.
The palette supplies its own light or dark colors and translucent backgrounds.
Conchy WM applies the same blur as Files. Game mode and software rendering
disable compositor blur.

Select another theme in Quill to stop following Conchy. The shell only writes
the exported file, leaving Quill preferences and Telegram sessions untouched.

### Automatic power profile

Open `;power` or select the battery card and toggle **Auto**. The shell saves
`auto_power_profile true` in `state.kdl`. The default is off. When enabled,
login, enabling Auto and changes of power source select Power Saver on battery
and Balanced on AC. A manual selection stays active until the next source change
or shell restart. Disabling Auto keeps the current profile. Charge limits are
independent.

## 1. How a setting is spelled

```kdl
// Comments are kept: the settings editor edits only the node it changes.
watch_config true

bar {                                  // a section is a node with a block
    position "top"                     // a value is one argument
    size 32.0                          // 32.0 is a float, 32 an integer
    start "LauncherBtn" "Workspaces" "Spacer" "ActiveWindow"   // two or more arguments make a list
    (list)center "Clock"               // a list of one (or none: `(list)center`)
    modules {
        clock format_horizontal="%a, %d %b  %H:%M"    // properties are a one-line section
        tray                               // a bare node is a section at its defaults
        spacer size=8.0                    // or use "Spacer:16" in a slot for a custom gap
        separator style="line" margin=4.0 thickness=1.0
    }
}

launcher {
    modules {
        web {
            providers {                // a list of sections: one `-` node per item
                - shebang="g" name="Google" url="https://www.google.com/search?q={query}"
                - {
                    shebang "w"
                    name "Wikipedia"
                }
            }
        }
    }
}
```

Rules:

- A key can be set once in a section.
- `null` is the same as leaving the key out.
- A list of lists uses `-` items: `- "Systray" "KeyboardLayout"` is a group.
- A file that does not parse is not applied and not overwritten: the shell keeps
  the last good settings and says why in a notification.

Every key, its type and its default are in the settings window (`;cfg`, or the
Settings button in the control center); `conchy-config list shell` prints the
current values.

## 2. Editing

- **The settings window** applies a change at once and writes it to `shell.kdl`
  about 300 ms later (a slider drag is written once). There is no Save. Each
  change rewrites only its own node, so your comments and layout stay.
- **A text editor**: saving the file reloads the shell. The `watch_config`
  switch turns that off.
- **The CLI**: `conchy-config set shell bar.size 36` edits the file, the daemon
  announces it over D-Bus, the shell reloads.

```bash
conchy-config get shell bar.size
conchy-config set shell bar.position bottom
conchy-config list shell
conchy-config watch shell
```

The CLI addresses single values by dotted path. Lists and sections are easier
to change in the editor.

## 3. Dynamic D-Bus API (`org.conchy.Config`)

- **Service:** `org.conchy.Config`
- **Object Path:** `/org/conchy/Config`

Methods: `Get(channel, key)`, `Set(channel, key, value)`, `List(channel)`.
Signal: `PropertyChanged(channel, key, value)`. The shell reads `shell.kdl`
again on any `PropertyChanged` for the `shell` channel.

## 4. Keyboard shortcuts (`shortcuts.kdl`)

Shortcuts belong to the compositor, not the shell, so they are not in `shell.kdl`.
`conchy-wm` reads `~/.config/conchy/wm.kdl` and then `shortcuts.kdl` next to it. Once
`shortcuts.kdl` has a `binds` block, **those binds are all the binds**: it replaces the
`binds` of `wm.kdl` instead of merging with them. That is how the editor can remove one.

Edit them in the settings window (`;cfg`, Shortcuts): rebind a key, change what it runs,
remove it, or add one. Keys and actions are typed in the search line (`Mod+Shift+T`,
`spawn "alacritty"`), or an action is picked from a list. The first change copies the binds
of `wm.kdl` into `shortcuts.kdl`; `wm.kdl` itself is never written. If `wm.kdl` includes
other files, their binds are not copied, so the editor does not seed from it (and the Super
shortcut below is not added automatically).

Before saving, the shell asks `conchy-wm validate` whether it accepts the result, if it is
installed; a rejected change is not written.

### The Super key

A modifier on its own is a *tap*: a bind that runs when you press and release it with
nothing in between. The shell adds one on its first start, unless you already have it:

```kdl
binds {
    Mod allow-inhibiting=false {
        spawn "conchy-shell" "toggle-launcher"
    }
    // ...your other binds
}
```

The key is written `Mod`, not `Super`: on a real screen `Mod` is Super, in a nested window
it is Alt (the host keeps Super), so one bind works in both. An older `Super` tap is
rewritten to `Mod` on start.

Super+click, Super+drag and Super+any key are not taps, so moving windows with Super held
works as before. In Shortcuts, **Super opens the launcher** turns the bind on and off, and
**Also over fullscreen apps** chooses what happens while a fullscreen window has focus:

| | `shortcuts.kdl` |
|---|---|
| over fullscreen (default) | `allow-inhibiting=false`: also works where a game or VM has grabbed the keyboard |
| not over fullscreen | `allow-when-fullscreen=false`: Super goes to the fullscreen app |

## 5. Wallpaper and theme from the wallpaper

`launcher { modules { wallpaper { ... } } }` (the `;wp` module, and the
Wallpaper settings page):

| Key | Default | Meaning |
| --- | --- | --- |
| `directory` | `~/Pictures/Wallpapers` | Folder the picker lists |
| `columns` | `3` | Thumbnails per row |
| `matugen` | `true` | Offer dark and light Material You themes generated from the wallpaper you set |
| `auto_theme` | `true` | Recolour the shell whenever a wallpaper is set, and at startup. At startup only a default theme or one made from an earlier wallpaper is replaced; a theme you picked by hand is kept |
| `matugen_scheme` | `"scheme-tonal-spot"` | Material You variant: `scheme-tonal-spot`, `-vibrant`, `-expressive`, `-content`, `-fidelity`, `-neutral`, `-monochrome`, `-rainbow`, `-fruit-salad` |

Colours are extracted in-process (no external tool needed); `matugen` is only a
fallback for image formats the shell can't decode. The same switch and variant
picker sit in the Themes pane of `;cfg`.

The `;wp` picker combines the configured directory and
`/usr/share/backgrounds/conchy`. With `conchy-wallpaper`, press **Enter** to
apply a still PNG, JPEG, WebP or BMP to every display. **Shift+Enter** applies
the same image with motion. Use **Enter** on it again to stop the effect.
GIFs play automatically. **Tab** or a right-click opens the actions menu.

The session normally supervises `conchy-wallpaper daemon`. Shell can also start
it when running standalone. The daemon restores its own settings and manages
output hotplug and the overview backdrop. A running `awww` session keeps using
that engine until the next login if the native daemon is absent. Shell also
supports `awww` when `conchy-wallpaper` is missing and, with the `hyprland`
Cargo feature, `hyprpaper` when only that engine is installed.

For CLI changes, use `conchy-wallpaper set /path/to/image.png --motion` or
omit `--motion` to apply the static image. Shell follows changes to the global
source path in `$XDG_STATE_HOME/conchy/wallpaper` and reads the active source
with `conchy-wallpaper query`. Palette extraction uses the source image or
first GIF frame once per selection. With `sync_lock_greeter` enabled, the lock
and login screens use a static background. Shell converts GIF and BMP sources
to `$XDG_STATE_HOME/conchy/lock-background.png` for their image decoders.

## 6. Night Light (`night_light`)

Night Light warms display colors through Wayland `zwlr_gamma_control_manager_v1`
(`conchy-wm` supports this out of the box), with a quick toggle and temperature
slider in the Control Center and local astronomical sunrise/sunset scheduling
from manually configured coordinates (no geolocation daemon or network requests):

```kdl
night_light {
    enabled false
    temperature 4000          // 1500..=6500 K (6500 K is neutral)
    schedule "sun"            // "off" (manual), "sun" (sunset..sunrise), or "custom"
    latitude 55.7558          // manual latitude (-90..90) for "sun"
    longitude 37.6173         // manual longitude (-180..180) for "sun"
    start_time "21:00"        // HH:MM for "custom"
    end_time "07:00"          // HH:MM for "custom"
}
```

## 7. Coming from TOML

The first start after the upgrade carries `shell.toml` / `config.toml` (and
`theme.toml`, `state.toml`) over to KDL: the old file is renamed `*.toml.migrated`
and a template `shell.kdl` that is replaced is kept as `shell.kdl.bak`. Comments
in the old file are not carried.
