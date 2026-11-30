# SpotCrab 🦀

A rewrite of [rofi](https://github.com/davatorium/rofi) in Rust, for Wayland.
Application launcher, window switcher, run dialog, ssh launcher, file browser
and a drop-in `dmenu` replacement — with rofi's command line, `.rasi` themes,
config files and script protocol.

| `-show drun` (built-in *crab* theme) | `-dmenu` |
| --- | --- |
| ![drun](docs/drun.png) | ![dmenu](docs/dmenu.png) |

An unmodified rofi grid theme (adi1090x style launchpad) at 1.5× fractional scale:

![launchpad](docs/launchpad.png)

## Highlights

- **Wayland native**: a `wlr-layer-shell` overlay (niri, Hyprland, sway, river,
  MangoWC, labwc, …), fractional scaling (`wp-fractional-scale-v1` +
  `wp-viewporter`), key repeat, mouse/scroll support, cursor-shape protocol.
- **rofi compatible CLI**: `-show drun`, `-modes`, `-dmenu`, `-p`, `-l`, `-i`,
  `-format`, `-mesg`, `-theme`, `-theme-str`, `-kb-*`, `-display-*`, exit codes
  `10-28` for `kb-custom-*`, `-dump`, `-e`, `-replace` …
- **rofi themes**: `.rasi` parser with `@import`, `@theme`, variables, `var()`,
  `inherit`, colors (`#rgba`, `rgba()`, `hsl()`, named, `white / 5%`), distances
  (`px em ch % mm`), custom container widgets (`children`, `orientation`,
  `expand`), grid launchers (`columns`, `element { orientation: vertical; }`).
  Existing themes like adi1090x's launchers render as expected.
- **Config**: `~/.config/spotcrab/config.rasi`, falling back to
  `~/.config/rofi/config.rasi`, so an existing rofi setup just works.
- **Modes**: `drun`, `run`, `window` (wlr-foreign-toplevel-management),
  `ssh`, `filebrowser`, `combi` (with `!bang` filtering), `keys`, script modes
  (`name:/path/to/script`, full rofi-script(5) protocol) and `dmenu`.
- **Matching**: `normal`, `fuzzy`, `regex`, `glob`, `prefix`; tokenized,
  negation with `-word`, smart case, highlight of matched characters,
  frecency history per mode.
- **Fast**: software rendering (tiny-skia + cosmic-text), fonts resolved through
  fontconfig instead of scanning every installed font, icons loaded in a
  background thread.

## Install (Arch Linux)

```sh
# from the repository
git clone https://github.com/mustafabayramguven/SpotCrab
cd SpotCrab/packaging/arch
makepkg -si
```

Every push builds a real Arch package with `makepkg` inside an
`archlinux:base-devel` container (see *Actions → Arch Linux package*);
tagged versions (`v*`) attach the `.pkg.tar.zst` to the GitHub release:

```sh
sudo pacman -U spotcrab-git-*.pkg.tar.zst
```

Build by hand: `cargo build --release` (needs `fontconfig` and `libxkbcommon`).

## Usage

```sh
spotcrab -show drun                       # application launcher
spotcrab -show window                     # window switcher
spotcrab -show run                        # run a command
spotcrab -modes drun,run,window -show drun  # several modes; Shift+Left/Right switches
spotcrab -show combi -combi-modes drun,run  # one list; type "!r htop" to bang a mode
spotcrab -modes "power:~/bin/power.sh" -show power   # script mode
printf 'a\nb\nc\n' | spotcrab -dmenu -p pick         # dmenu
spotcrab -e "Hello <b>world</b>" -markup             # message box
```

niri:

```kdl
binds {
    Mod+D { spawn "spotcrab" "-show" "drun"; }
    Mod+Tab { spawn "spotcrab" "-show" "window"; }
}
layer-rule {
    match namespace="^spotcrab$"
    shadow { on; }
}
```

Hyprland: `bind = SUPER, D, exec, spotcrab -show drun` and
`layerrule = blur, spotcrab`.

Scripts that call `rofi` keep working if you point `rofi` at spotcrab:
`ln -s /usr/bin/spotcrab ~/.local/bin/rofi`.

## Keys (rofi defaults)

| Action | Keys |
| --- | --- |
| accept | `Return`, `KP_Enter`, `Control+j`, `Control+m` |
| accept custom input | `Control+Return` |
| accept alt (terminal / multi-select mark) | `Shift+Return` |
| cancel | `Escape`, `Control+g`, `Control+bracketleft` |
| up / down | `Up`/`Control+p`, `Down`/`Control+n`, `Tab`/`Shift+Tab` |
| page / first / last | `Page_Up`, `Page_Down`, `Home`, `End` |
| next / previous mode | `Shift+Right`, `Control+Tab` / `Shift+Left`, `Control+Shift+Tab` |
| delete entry (history / close window) | `Shift+Delete` |
| complete | `Control+l` |
| custom 1…19 (exit code 10…28) | `Alt+1` … |
| select row N | `Super+1` … `Super+0` |
| paste | `Control+v`, `Insert` (`wl-paste`) |

`spotcrab -show keys` lists all bindings; change them with
`-kb-<name> "Key,Other+Key"` or in `configuration { }`. A key given to one
action is removed from the others automatically.

## Configuration

See [`packaging/config.rasi`](packaging/config.rasi) for an annotated example
and run `spotcrab -dump-config` / `spotcrab -dump-theme` to see the effective
values. Extra options compared to rofi:

| option | default | |
| --- | --- | --- |
| `launch-prefix` | `""` | prepended to launched commands, e.g. `uwsm app --` |
| `layer-namespace` | `spotcrab` | layer-shell namespace for compositor rules |
| `layer` | `overlay` | `overlay`, `top` or `bottom` |
| `drun-exclude` | `""` | desktop ids/names to hide, comma separated |

## Script mode

SpotCrab implements rofi-script(5): the script is called with no argument
(`ROFI_RETV=0`), then with the selected row as `$1` (`ROFI_RETV=1`, `2` for
custom input, `3` for delete, `10..28` for custom keys with
`use-hot-keys`). `ROFI_INFO` and `ROFI_DATA` are passed back. Mode options
(`\0prompt\x1f…`, `message`, `markup-rows`, `urgent`, `active`, `delim`,
`no-custom`, `keep-selection`, `keep-filter`, `new-selection`, `data`) and row
options (`\0icon\x1f…`, `display`, `meta`, `info`, `nonselectable`,
`permanent`, `urgent`, `active`) are supported. If the script prints nothing,
SpotCrab exits.

## Differences from rofi

- Wayland only (no X11 backend); requires `wlr-layer-shell`.
- The `window` mode needs `zwlr_foreign_toplevel_manager_v1` (niri, sway,
  Hyprland, river, labwc, Wayfire …); workspaces are not shown.
- Pango markup is supported for the common subset (`b i u s small big tt span`).
- Not implemented (yet): `listview { layout: horizontal; }`, `timeout {}`,
  `-async-pre-read` streaming (stdin is read fully first), background images.

## License

MIT
