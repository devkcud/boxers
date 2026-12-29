# Proton and UMU

Install the system `umu-run` launcher and Bubblewrap. The integration targets
UMU 1.4.x on x86-64 and modern GE-Proton builds with a ready-to-use default
prefix. A running Steam client is unnecessary.

```sh
boxers runtime install ge-proton
boxers runtime list
boxers create example --runner proton
boxers doctor example
boxers run example --dry-run ./setup.exe
boxers run example ./setup.exe
boxers run example 'C:\Games\Example\game.exe'
```

Use `boxers create example --proton GE-Proton10-34` for a specific installed
release, or supply an absolute path to a dedicated, trusted Proton directory.
The entire selected directory is visible read-only inside the box. Builds
that need to create their default prefix in the installation tree or apply
in-place Steam depot repairs can fail. Prepare such builds separately before
using them with Boxers.

## Runtime selection and updates

Boxers reads the selected Proton build's `toolmanifest.vdf`. It uses the
same x86-64 app IDs as [UMU's runtime resolver](https://github.com/Open-Wine-Components/umu-launcher/blob/main/umu/umu_runtime.py).
Unsupported or missing requirements stop launch.

| Required tool ID | Branch | Platform |
| --- | --- | --- |
| 1391110 | steamrt2 | soldier |
| 1628350 | steamrt3 | sniper |
| 4183110 | steamrt4 | steamrt4 |

Boxers first checks its managed Steam Linux Runtime index. If no index
exists for that branch, it looks for a compatible image in
`$XDG_DATA_HOME/umu/<branch>` and then in
`$XDG_DATA_HOME/Steam/steamapps/common/SteamLinuxRuntime_<name>`. Here
`<name>` is `soldier`, `sniper` or `4`. The default XDG data directory is
`~/.local/share`. Reusing an external image trusts the local installation
and its updater. Boxers checks its structure and leaves its files untouched.

During GE installation, if the required image is missing, the host downloads
Valve's public beta image from `https://repo.steampowered.com/<branch>/images/`,
following UMU's channel selection. It resolves a concrete build, verifies
the image against that build's SHA-256 manifest, checks its layout in
private staging and atomically selects the installed image. The checksum
detects mismatched bytes. It comes from the same HTTPS origin as the archive
and provides no independent publisher signature.

`boxers runtime update` checks the image branch required by the selected
GE release. An up-to-date image is reused. New builds live in separate
directories and earlier managed images stay on disk. The active image is
shared across boxes using that branch. A Proton version pin does not freeze
the Steam Linux Runtime image.

## What runs inside the box

The [UMU command](https://github.com/Open-Wine-Components/umu-launcher/blob/main/docs/umu.1.scd)
runs under Boxers' outer Bubblewrap policy with `PROTONPATH=/opt/proton`,
`WINEPREFIX=/prefix`, `PROTON_VERB=waitforexitandrun`, `GAMEID=0` and
an empty `STORE`. This requests no store-specific fixes. UMU creates the
prefix layout, normally with `pfx` pointing to the prefix itself, then
[derives the Steam compatibility variables](https://github.com/Open-Wine-Components/umu-launcher/blob/main/umu/umu_run.py)
including the data path, tool paths and mounts. The installed
[Proton](https://github.com/ValveSoftware/Proton) build handles Wine,
DXVK and VKD3D-Proton. The same launcher accepts Windows paths, MSI
execution through msiexec and the UMU winetricks verb interface.

UMU gets a fresh `UMU_FOLDERS_PATH=/opt/umu-data`. Boxers mounts selected
runtime components there read-only. The shim, install marker and Pressure
Vessel working directory stay in private temporary storage. A private
writable file covers the platform's `files/.ref` because Pressure Vessel
opens its lock for writing. This avoids a writable bind of the shared
image. Pressure Vessel can warn about cross-device links when it copies
runtime files into temporary storage. Expect extra startup time and
memory use.

The [Steam Linux Runtime](https://github.com/ValveSoftware/steam-runtime)
starts Pressure Vessel, which needs nested user and mount namespaces.
Its view of the machine begins at the outer sandbox. Its compatibility
mounts cannot expose additional host directories. Do not grant access to
the host root, D-Bus or a host container service to resolve startup failures.

## Troubleshooting

- If the image is missing, use `boxers runtime install ge-proton <version>`
  for the pinned release while the host can reach the download servers.
  The launch path never shares networking just to acquire a runtime.
- `UMU_RUNTIME_UPDATE=0` disables runtime updates. UMU 1.4.4 still probes
  network availability and can attempt a version lookup. Offline boxes
  depend on their network namespace to keep these probes local. A host
  security policy that forbids even creating an IPv4 socket can make
  UMU abort with `PermissionError` before launching Proton.
- If nested Bubblewrap or graphics helpers fail, check user namespace
  policy and 32-bit as well as 64-bit driver support. A working native
  Wine box does not establish that nested Pressure Vessel is supported.

Local checks with private networking verified `pv-verify` and inspected
the mount table from inside Pressure Vessel for Steam Linux Runtime 3
and 4. The selected Proton directory, installer and read-only grant
remained read-only. A writable grant remained writable. This environment
blocked UMU's IPv4 socket creation and killed a 32-bit helper with
`SIGSYS`. Those checks did not establish a complete Proton launch,
graphical operation, soldier support or live Valve downloads.
