# Security model

Assume an installer can run arbitrary Linux code through Wine, spawn children,
rewrite its prefix and persist across launches. All applications in a box
share that trust level. A clone copies potentially hostile state. Use separate
boxes for unrelated applications.

Boxers trusts the host kernel, account, system binaries, Bubblewrap and the
integrity of its private XDG directories. A process already running outside
the sandbox as your user can change your files and policy. Review configuration,
shortcuts, custom runtimes and grants before using them.

## What provides isolation

- **Wine prefixes** separate registries, installed software and Windows user
  files. Wine can still follow Unix paths. A drive such as `Z:\` sees the
  root of the process's mount namespace.
- **Linux namespaces** separate user, PID, IPC and hostname state. The
  [Bubblewrap policy](https://github.com/containers/bubblewrap#sandbox-security)
  drops capabilities and creates a new session, private process view,
  minimal devices, temporary directories and shared memory. Proton needs
  nested user namespaces for Pressure Vessel. Native Wine disables them.
  Failure to establish a required boundary stops launch.
- **Filesystem isolation** starts with an empty root. System programs,
  libraries, selected resources and runtimes are read-only. Only individual
  guest directories are writable by default, including the synthetic home
  and prefix. Host home, other boxes, launcher metadata, agent sockets,
  D-Bus and systemd control sockets are omitted. Boxers pins mount sources
  with `openat2` and rejects symlink traversal. Guest symlinks resolve within
  the guest filesystem. Never follow them blindly from the host.
- **Networking** defaults to a [private network namespace](https://man7.org/linux/man-pages/man7/network_namespaces.7.html).
  Online mode shares host networking, including localhost, LAN devices and
  abstract Unix sockets. Offline mode still permits communication through
  shared files and explicitly exposed filesystem sockets.
- **Virtual machines** can run a separate guest kernel. Boxers shares the
  host kernel and adds no general syscall filter. Kernel exploits, side
  channels and denial of service remain risks. Optional cgroup limits do
  not bound disk usage. Use stronger isolation for suspected malware.

## Shared resources

Wayland, accelerated graphics and audio are enabled by default when available.

| Resource                        | Exposure                                                                                                                          |
| ------------------------------- | --------------------------------------------------------------------------------------------------------------------------------- |
| Wayland                         | The compositor and its supported protocols, including clipboard transfers.                                                        |
| X11 or XWayland                 | Explicitly shares the X server and available Xauthority file. Clients may observe other windows or capture and inject input.      |
| PulseAudio compatibility socket | May permit microphone recording, monitoring playback and controlling streams. Disable audio to withhold this socket.              |
| GPU                             | Accessible [DRM render nodes](https://docs.kernel.org/gpu/drm-uapi.html#render-nodes), device metadata and driver interfaces.     |
| Controllers                     | Selected joystick devices only. Device numbering can change between sessions.                                                     |
| Foreground terminal             | Guest output can contain deceptive prompts and terminal control sequences. Redirected standard streams can convey sensitive data. |

An external executable is exposed read-only. Adjacent-file access exposes
its directory. A directory grant includes its contents and may include
sockets or nested mounts. A read-only mount still allows communication
through sockets. A writable grant lets the guest alter files later trusted
by the host. Use dedicated exchange directories. Revocation applies to
future launches. Stop running instances to withdraw existing access.

The launcher clears the inherited environment. Treat explicitly supplied
variables and arguments as visible to the guest and potentially visible in
host process listings. Dry runs include paths and arguments. Keep secrets
out of these inputs and redact diagnostic reports.

## Local web interface

`boxers web` starts a loopback listener only for the current session. Online
guests and other local users may reach this port. Each start generates a new
key in the printed URL fragment. The page removes the fragment, keeps the key
in tab session storage and sends it in an authorization header on API requests.
The server checks the host and rejects foreign origins.

Treat the entire link as a credential, including in `--json` output. Use a
trusted browser and keep the link out of screenshots and logs. Closing the tab
leaves the server running. Stop it with Ctrl+C when finished.

## Runtime trust

Host-side downloads are separate from guest networking. Boxers checks
GE-Proton SHA-512 and Valve SHA-256 digests before bounded extraction in
private staging. Same-origin checksums cannot authenticate a publisher
independently. GE releases with recognised detached signature assets are
refused without a trusted verification key. Existing installations rely on
local trust. See [Proton compatibility](docs/PROTON.md) for update behaviour
and verification limits.

## Review of the reference script

`lutris-bwrap` covered only Lutris-prefixed calls. Helpers and prefix setup
could run outside it. It exposed an entire game tree, multiple runner trees,
all DRM devices, broad sysfs data and host account files. It also forwarded
host PATH, loader variables and broad environment prefixes. Path checks
and later binds were separate operations. Boxers builds its own policy
and launches installers, utilities and runners through the same boundary.
