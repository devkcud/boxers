# Boxers

Boxers runs Windows applications on Linux through Bubblewrap and either native Wine or UMU with Proton. Each box has a persistent prefix, home, cache, application directory, grants and shortcuts. No Steam client, Lutris, Docker, root launcher or background service is needed.

**Networking is off by default.** A normal launch shares a Wayland display, accessible GPU render nodes and the PulseAudio socket if available. That socket can permit recording. Use `--no-audio` to withhold it. Read [the security model](SECURITY.md) before running unfamiliar software. The guest shares your kernel.

## Install

Use stable Rust with edition 2024 support, a C/C++ build toolchain, CMake and libarchive with gzip and xz support. Use a recent Linux kernel with unprivileged user namespaces, openat2, pidfds and close_range. Bubblewrap must support descriptor binds and disabling nested user namespaces. Run inside an unprivileged login session with writable XDG directories.

On Arch, enable multilib for 32-bit drivers and UMU. These are example package commands for an administrator. Install only the runners and drivers you use.

```sh
pacman -S --needed base-devel rust cmake libarchive bubblewrap
pacman -S --needed umu-launcher wine winetricks
pacman -S --needed mesa lib32-mesa vulkan-icd-loader lib32-vulkan-icd-loader
pacman -S --needed vulkan-radeon lib32-vulkan-radeon pipewire-pulse
```

See the Arch packages for [Bubblewrap](https://archlinux.org/packages/extra/x86_64/bubblewrap/), [UMU](https://archlinux.org/packages/multilib/x86_64/umu-launcher/), [Wine](https://archlinux.org/packages/extra/x86_64/wine/), [RADV](https://archlinux.org/packages/extra/x86_64/vulkan-radeon/) and [32-bit RADV](https://archlinux.org/packages/multilib/x86_64/lib32-vulkan-radeon/). On other distributions install the corresponding packages, including libarchive development files. Boxers looks for system programs under `/usr/bin` and `/bin`.

```sh
cargo build --release
cargo install --locked --path .
boxers doctor
```

Include Cargo's binary directory in your PATH, including your desktop session if you export menu entries. You can also use `target/release/boxers` directly. The Makefile provides `make build`, `make install`, `make check`, `make test` and `make live`.

## Local web interface

Run `boxers web` and open the full private link printed in the terminal. The server listens on `127.0.0.1` and chooses a free port. Use `boxers web --port 8765` to choose one yourself. Keep the link private. Anyone with the link and access to the listener can control your boxes.

Create, rename, clone or delete boxes, manage shortcuts, run an EXE or MSI, open Wine tools and stop running apps. The interface also shows logs, installed runtimes, file grants and diagnostics. You can change display, GPU, audio and networking settings for future launches. Use the CLI for runtime installation and filesystem grant changes.

For **Run file** and **Add shortcut**, enter a Windows path inside the box or an absolute Linux path on the host. Launches run detached. Press Ctrl+C in the terminal to stop the server and invalidate the link. Running apps continue until they exit or you stop them.

## Run a game

```sh
boxers runtime install ge-proton
boxers create example --runner proton
boxers doctor example
boxers run example --dry-run ./setup.exe
boxers run example ./setup.exe
boxers app add example game 'C:\Games\Example\game.exe' --desktop
boxers app run example game
boxers permissions list example
boxers ps
boxers stop example
boxers destroy example
```

The first command downloads GE-Proton from the [official releases](https://github.com/GloriousEggroll/proton-ge-custom/releases) and prepares the matching Steam Linux Runtime. Allow several GiB for archives, extraction and prefix creation. Preparation uses host networking. Launch never enables it automatically. Destructive operations prompt unless you supply `--yes`.

Each installer runs in the selected runner, including its prefix initialization. A host installer gets a single read-only file under `/input`. For a multi-part installer, put all parts in a dedicated directory and request `--adjacent`. This exposes **the entire directory** read-only. Windows paths use the box's drive mappings. Use single quotes in your host shell to preserve backslashes.

```sh
boxers create editor --runner wine
boxers run editor ./installer.msi -- /quiet
boxers run editor --adjacent './setup files/setup.exe'
boxers run editor --cwd 'C:\Program Files\Editor' 'C:\Program Files\Editor\editor.exe' -- 'report 1.txt'
boxers run editor --env DXVK_LOG_LEVEL=warn --offline --no-audio --no-gpu ./demo.exe
boxers run editor --detach --timeout 1800 --memory 8G --cpu-quota 400% --tasks 512 ./demo.exe
```

The launcher forwards arguments following `--` literally. A working directory must already exist inside the guest. Use an absolute guest Linux path or a C: directory. Native paths and direct arguments retain their Unix bytes. Windows code pages, Wine and UMU may impose further limits. TOML grant paths and environment strings require UTF-8.

## Settings and permissions

See the [global defaults](examples/config.toml) and [box example](examples/box.toml). Global defaults live at `$XDG_CONFIG_HOME/boxers/config.toml` or `~/.config/boxers/config.toml`. Use `boxers info NAME` for the persistent box root. Replace the example grant source with an existing directory.

```sh
boxers config show example
boxers config edit example
boxers config set example network.enabled true
boxers config set example graphics.backend wayland
boxers config set example environment.DXVK_LOG_LEVEL warn
boxers config set example devices.controllers '["/dev/input/js0"]'
boxers config reset example
boxers permissions grant example ~/Games/Shared --read-write --destination /mnt/shared
boxers permissions grant example ~/Downloads/Installer --read-only
boxers permissions revoke example ~/Games/Shared
```

Built-ins are overridden by global TOML, box TOML, shortcut settings and finally launch flags. Tables merge by key. Arrays replace earlier arrays. Creation records the chosen runner and pins a resolved Proton version. Reset keeps identity, runner and version. Editing uses a single executable from VISUAL or EDITOR, falling back to vi. Schema 1 is the initial format. Unknown versions are rejected without rewriting files. Config show prints the effective values, including explicit environment values. Do not share it without reviewing it.

Grants use `/mnt/<basename>` by default. Source symlinks, reserved paths, collisions and destinations outside a single child of `/mnt` are rejected. Grants take effect on the next launch. A writable grant permits changes to real host files. To withdraw a running application's access, stop its box.

- `--online` shares host networking, including local services and the LAN. `--offline` overrides a persistent grant for one launch.
- `--wayland` is the default. `--x11` shares the host X server and may expose keystrokes and other windows. There is no automatic switch. `--headless` withholds both display sockets.
- `--no-gpu` withholds DRM nodes and requests software GL. Rendering requires appropriate software drivers. Controllers are opt-in Linux joystick nodes. No raw keyboard or mouse devices are granted.
- Timeout is in seconds. Memory, CPU quota and task limits require systemd 254+ user scopes and cgroups v2. Unavailable requested limits abort the launch.

## Management

```sh
boxers list
boxers clone example backup
boxers rename backup testing
boxers app list example
boxers app add example offline 'C:\Games\Example\game.exe' --offline --no-audio --env QUALITY=high -- --fullscreen
boxers app remove example offline
boxers winecfg example
boxers regedit example
boxers explorer example
boxers cmd example -- /d /c ver
boxers winetricks example corefonts
boxers shell example
boxers ps example
boxers kill example
boxers logs example
boxers inspect example
```

Prefix setup and utilities run inside the sandbox. Some Winetricks verbs require an explicit online launch. A shell is a Linux shell inside the box. Only registered shortcuts can be exported with `--desktop`. Use `--icon` with an icon theme name. Generated entries refer to stable box IDs and keep working after rename. No Wine-generated host entries are imported.

Foreground launches return the runner status. Timeout returns 124. Detachment confirms sandbox startup, redirects guest streams to the null device and leaves a per-launch supervisor until exit. It cannot confirm a game's successful initialization. Logs record launch and exit events without raw guest output. Keep XDG roots consistent between calls. Use one box per concurrently running application to avoid multiple Wine servers writing the same prefix.

## Runtime versions and diagnostics

```sh
boxers runtime available
boxers runtime list
boxers runtime install ge-proton GE-Proton11-20
boxers runtime default GE-Proton11-20
boxers create pinned --proton GE-Proton11-20
boxers create custom --proton /opt/my-proton
boxers runtime update
boxers runtime remove GE-Proton10-34
```

Update installs the latest GE release alongside existing ones and updates the matching shared Steam runtime. Existing version pins remain unchanged. Only managed, unreferenced GE releases can be removed. The launcher checks same-origin checksums. These do not independently establish publisher identity. See [Proton compatibility](docs/PROTON.md).

Use `--json` for machine-readable management results, `--verbose` for additional diagnostics and `--quiet` to reduce launcher output. Dry runs include command arguments and mount paths, with custom environment values redacted. See [troubleshooting](docs/TROUBLESHOOTING.md), [architecture](ARCHITECTURE.md) and [contributing](CONTRIBUTING.md).
