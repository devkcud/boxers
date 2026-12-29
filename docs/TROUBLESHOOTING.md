# Troubleshooting

Start with `boxers doctor` and `boxers doctor NAME`. A failed required check returns status 1. Warnings identify optional features and unselected runners. Use `boxers inspect NAME` for the utility launch plan or `boxers run NAME --dry-run ./setup.exe` for a specific installer.

| Symptom | What to check |
| --- | --- |
| Cannot create XDG paths | Run as the desktop user in a normal login session. Boxers requires private directories owned by that user. Check XDG paths for symlinks and permission errors. |
| Namespace or loopback failure | Check the distribution's unprivileged user namespace policy, security modules and any outer container's syscall restrictions. Bubblewrap must create a private network namespace and configure loopback. A restricted build shell can block NETLINK_ROUTE or socket creation. Run tests in a normal login session. |
| Unknown Bubblewrap option | Upgrade to a build with descriptor mounts, capability dropping, private namespaces and `--disable-userns`. There is no unsandboxed fallback. |
| No Wayland socket | Check WAYLAND_DISPLAY and XDG_RUNTIME_DIR. The default requires a local Wayland socket. Use `--headless` for a console program or explicitly opt into `--x11` for XWayland. |
| X11 authorization failure | Use a local DISPLAY such as `:0` and check XAUTHORITY. Do not disable server access control. |
| No hardware acceleration | Verify render-node ACLs, Vulkan ICDs and both 32-bit and 64-bit drivers. Try `--no-gpu` to isolate the driver issue. A software driver may be needed. |
| Audio unavailable | Check `pactl info` and the PulseAudio compatibility socket in the desktop session. Boxers does not pass the full runtime directory or direct sound devices. |
| Setup cannot find data | Put the required files together in a dedicated host directory and add `--adjacent`. The directory remains read-only. Use a separate writable grant for data the installer must change. |
| Runtime missing | Check `boxers runtime list` and `boxers config show NAME`. Install the exact pinned release. See [UMU and Proton](PROTON.md) for nested namespaces, Steam runtimes and first-run requirements. |
| Runtime checksum failure | Check the upstream release and try again. Verified archives are checked again on reuse. A cache mismatch triggers another download. Never disable checksum checking. |
| Application exits immediately | Repeat in the foreground with `--verbose`. Check the guest working directory, permissions and runner version. `boxers logs NAME` contains supervisor events only. |
| Stop finds no instances | Use the original user's XDG directories. A process started outside Boxers is outside its control. Use `boxers kill NAME` to force a tracked instance to exit. |
| Resource scope fails | Check `systemctl --user status`, a unified cgroup hierarchy and delegated controllers. Requested limits must be read back successfully. |

## Native Wine initialization

A fresh native Wine prefix runs Wineboot inside the same sandbox. Boxers sets
`WINEDEBUG=fixme-all,err+all` by default. An Arch Wine 11.23 test with a minimal
environment aborted during startup without an explicit debug setting. The
installer and detached lifecycle tests passed with that default. If a
custom setting causes startup trouble, restore the default.

## Display isolation

[Gamescope](https://github.com/ValveSoftware/gamescope) can run a nested compositor with its own XWayland server. Boxers currently supports direct Wayland and explicitly shared local X11. It does not start or verify a private Gamescope server. Nested composition would need separate display authentication, socket selection and lifecycle management. Running Gamescope elsewhere does not prove that an application's X11 connection is isolated.
