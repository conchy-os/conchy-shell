# Conchy Shell

Launch an app, choose a wallpaper or adjust a display from the keyboard. The panel, dock, notifications, on-screen indicators and control center share one Wayland process built with Rust and GPUI.

[Conchy OS](https://github.com/conchy-os/conchy-os) · [Window manager](https://github.com/conchy-os/conchy-wm) · [Wallpaper](https://github.com/conchy-os/conchy-wallpaper) · [Settings](https://github.com/conchy-os/conchy-config)

![Typing ;wp in the launcher and moving between wallpaper previews](docs/media/launcher.gif)

## Discover the launcher

Type `;` in the launcher to list commands. A space after a command opens its module.

| Command | What you can do |
| --- | --- |
| `;wp` | Browse wallpapers and pick a light or dark palette |
| `;cfg` | Edit shortcuts, fonts, input devices, monitor profiles and startup apps |
| `;equ` / `;mic` | Adjust the equalizer or microphone effects |
| `;power` | Manage power and lid behavior |
| `;pkg` / `;snap` | Manage packages and updates or inspect snapshots |

## Control an existing shell

```sh
conchy-shell toggle-launcher
conchy-shell toggle-launcher ';wp '
conchy-shell toggle-control-center
conchy-shell toggle-overview
conchy-shell toggle-minimize
```

The commands talk to `$XDG_RUNTIME_DIR/conchy-shell.sock`. You can also bind `close-window`, `osd volume-up`, `osd volume-down`, `osd volume-mute`, `osd brightness-up` and `osd brightness-down` in the compositor.

## Make it yours

The [configuration reference](docs/CONFIG_SPEC.md) covers the KDL files in `~/.config/conchy/`. Edit shortcuts in `;cfg` or inspect `shortcuts.kdl`. Display profiles remember monitor arrangements, with a timed confirmation when changing modes.

![Wallpaper selection in Conchy Shell](docs/media/wallpapers.jpg)

[Browse the desktop wallpapers](https://github.com/conchy-os/conchy-wallpaper) to see how individual scenes work.

## Build from source

In an empty directory, check out the local dependencies and create the path aliases used by Cargo. See [CI](.github/workflows/ci.yml) for the Void Linux development packages.

```sh
for repo in shell config wm vpnx portal; do
    git clone "https://github.com/conchy-os/conchy-$repo.git"
done
ln -s conchy-config config
ln -s conchy-wm compositor
ln -s conchy-vpnx vpnx
cd conchy-shell
cargo build --locked --release -p conchy-shell
target/release/conchy-shell --validate
```

Conchy Session normally starts `conchy-shell daemon`. For development, run the daemon on a private Wayland display and session bus. The optional `--features hyprland` build adds the Hyprland backend.

## Inside the shell

| Directory | Responsibility |
| --- | --- |
| [app](crates/app) | Layer surfaces, launcher, IPC, portal dialogs and the polkit agent |
| [services](crates/services) | Compositor events, PipeWire, Bluetooth, NetworkManager, power and tray services |
| [ui](crates/ui) and [assets](crates/assets) | Components, fonts, theme extraction and icons |
| [story](crates/story) | Standalone gallery for testing widgets and palettes |

The dock restores minimized windows through Conchy WM. Background services publish updates to the UI, including changes from `org.conchy.Config`.

GPL-3.0-or-later
