# LinuxGameRun

A native Linux desktop app (`gamerun-gui`) and fast launch wrapper (`gamerun`) that puts **launch options, presets, lifecycle hooks, OptiScaler / FSR 4, and Proton version management** in one place for **Steam, Heroic, and custom games**.

Instead of editing launch options per game in Steam, juggling ProtonUp-Qt, and copying OptiScaler DLLs by hand, you set `gamerun` once and manage everything from a single GTK4 / Libadwaita interface.

---

## Features

- **Unified Game Library:** Automatically discovers your installed **Steam** and **Heroic** (Epic, GOG, Amazon, Sideloaded) games with cover art, plus supports **Custom** entries for Lutris, Bottles, emulators, or native games.
- **Launch Options, Presets & Session Rules:** Build reusable presets (e.g., *Default*, *Low Latency*, *Tools*) from fully customizable wrappers (`gamescope`, `mangohud`, `gamemoderun`, etc.), environment variables, and game arguments. Override anything per game, and automatically adjust settings in specific sessions like **SteamOS / Gaming Mode**.
- **Built-in Proton Version Manager:** Download, update, and remove **GE-Proton**, **Proton-CachyOS** (auto-matched to your CPU architecture), **Proton-EM**, **dwproton**, or any custom GitHub/Gitea fork for Steam and Heroic.
  - Supports **rolling `<Name> Latest` slots** (e.g., `Proton-CachyOS Latest`, `Proton-GE Latest`) with 1-click in-place updates so you never have to re-assign games.
  - Assign Proton versions directly on each game's page, change Steam's global default, rename display labels, or batch-migrate games off old builds.
- **Built-in OptiScaler & FSR 4 Manager:** Download and install OptiScaler (Stable, Beta, Nightly), FSR 4 INT8/FP8 DLL swaps, Frame Generation components, OptiPatcher, and Fakenvapi per game — with anti-cheat detection, safe backups, and clean uninstall.
- **Lifecycle Hooks:** Automatically run shell commands when your first game starts and when your last game exits (e.g., switching LACT GPU profiles, `scx` schedulers, or desktop game mode).
- **Safe & Portable:** Always backs up Steam VDF files before patching (and refuses to touch them while Steam is running). Everything lives in one human-readable config file with built-in **Export / Import Backup**.

---

## Installation

### From Source (Recommended)

Make sure you have **Rust (`cargo`)**, **GTK4**, and **Libadwaita** development libraries installed, then run:

```bash
git clone https://github.com/GwynnN7/LinuxGameRun.git
cd LinuxGameRun
./install.sh
```

This compiles release binaries and installs:
- `gamerun` and `gamerun-gui` to `~/.local/bin/`
- The app icon and desktop launcher entry so **LinuxGameRun** appears in your application menu.

> **Note:** Make sure `~/.local/bin` is in your `PATH` (including for your graphical desktop session so Steam and Heroic can find `gamerun`).

### Arch Linux (PKGBUILD)

A `PKGBUILD` is included in `packaging/PKGBUILD`:

```bash
cd packaging
makepkg -si
```

---

## Quick Setup

### Steam

1. **Via the GUI (easiest):** Close Steam completely, open **LinuxGameRun**, and click **Apply to Steam** in the sidebar (for all unconfigured games) or **Apply in Steam** on an individual game. LinuxGameRun always creates a timestamped backup of `localconfig.vdf` first.
2. **Manual:** Right-click any game in Steam → **Properties** → **General** → **Launch Options**:
   ```text
   gamerun %command%
   ```

### Heroic Games Launcher

Set `gamerun` **once** globally in Heroic:

- Open Heroic → **Settings** → **Game Defaults** → **Advanced** → **Wrapper** → set to `gamerun`.

Heroic automatically tells `gamerun` which game is launching across Epic, GOG, Amazon, and Sideloaded apps — no per-game wrapper edits needed.

### Lutris, Bottles, Emulators & Native Games

Click **+** in the sidebar (**Add Custom Game**) to create a `custom:<id>` profile, then launch it via:

```bash
gamerun --game custom:my-emu -- /usr/bin/my-emu /path/to/rom
```

---

## Technical Details

### Zero Hard-Coded Options

Every wrapper, toggle, choice, environment variable, dynamic CLI flag, lifecycle hook, preset, session rule, OptiScaler setting, and custom Proton source lives in `~/.config/gamerun/config.toml` (`schema_version = 1`) and is editable from `gamerun-gui`.

### Placeholders & Argument Injection

- **Options, Wrappers & Game Arguments:**
  - `{home}` — expands to `$HOME`.
  - `{monitor_hz}` — lazily detects the active/focused monitor's refresh rate (rounded to an integer) with fallbacks across **Hyprland** (`hyprctl`), **Sway** (`swaymsg`), **Niri** (`niri`), **KDE Plasma** (`kscreen-doctor`), **wlroots** (`wlr-randr`), and **X11 / XWayland** (`xrandr`), defaulting to `60` if none succeed.
  - `{injected_args}` — expands to flags injected into this wrapper by other active options (e.g., an **Enable HDR** toggle injecting `--hdr-enabled`, or an **Overlay** choice injecting `--mangoapp` into `gamescope`). Emits zero tokens when nothing injects into it.
- **Lifecycle Hooks (`on_start` / `on_end`):**
  - Supports `{home}`, `{session}`, and `{game}` (e.g., `steam:1245620`, `heroic:Sugar`, `custom:my-emu`).

### CLI Usage & `--dry-run`

Any option, choice, or hook configured with a `cli_flag` automatically becomes a CLI flag (`--<flag>`, plus `--no-<flag>` for toggles and hooks). Flag parsing stops at `--` or the first non-flag game executable token:

```bash
# List dynamically configured options, hooks, and presets
gamerun --list-options
gamerun --list-hooks
gamerun --list-presets

# Invoke a preset or ad-hoc flags directly
gamerun --preset low-latency -- ./my-game --fullscreen
gamerun --my-wrapper --no-other-flag --env CUSTOM_VAR=1 /path/to/game --game-arg

# Inspect the exact resolved command, env, hooks, and OptiScaler state without launching
SteamAppId=123456 gamerun --dry-run --session steamos -- /bin/true
gamerun --config /path/to/config.toml --dry-run --preset low-latency -- ./game
```

### Files & Directories

- `~/.config/gamerun/config.toml` — Main configuration file (saved atomically).
- `~/.local/share/gamerun/optiscaler/` — Cached OptiScaler / FSR 4 releases and `catalog.json`.
- `~/.local/share/gamerun/proton/` — Proton release `catalog.json` (actual Proton builds are installed directly into Steam's `compatibilitytools.d/` or Heroic's `tools/proton/`).
- `~/.local/state/gamerun/last_launch.log` — Resolved summary of the last 20 launches.
- `~/.local/state/gamerun/backups/` — Timestamped Steam `localconfig.vdf` and `config.vdf` backups.

### Workspace Layout

- `crates/gamerun-core` — TOML config schema & atomic persistence, option/preset/override/session-rule resolution engine, 5-slot command pipeline, placeholder expansion, dynamic CLI flag parser, Steam & Heroic library discovery (with lossless VDF patching), OptiScaler/FSR 4 manager (`optiscaler-net`), and Proton version manager (`proton-net`, pure-Rust `tar.gz` / `tar.xz` extraction & SHA-512 verification).
- `crates/gamerun-cli` (`gamerun`) — Minimal, fast launcher wrapper linking zero GUI or networking libraries; resolves the command, runs lifecycle hooks, writes `last_launch.log`, and replaces itself via `exec()` (or supervises hooks when enabled).
- `crates/gamerun-gui` (`gamerun-gui`) — Native desktop GUI built with **GTK4 + Libadwaita** (`io.github.gwynnn7.LinuxGameRun`).
- `assets/` — FreeDesktop launcher entry (`gamerun-gui.desktop`) and scalable SVG app icon (`gamerun-gui.svg`).
- `packaging/` — Arch Linux `PKGBUILD`.
