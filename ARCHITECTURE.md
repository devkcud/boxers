# Boxers architecture

Each launch has one host supervisor and one outer [Bubblewrap](https://github.com/containers/bubblewrap) sandbox. A box persists between launches. Its namespaces and temporary files last only for the current launch.

## Storage and identity

`platform::Paths` resolves XDG directories and checks private directory ownership and permissions. All paths below are relative to the corresponding XDG base directory.

| Base    | Boxers path            | Contents                                               |
| ------- | ---------------------- | ------------------------------------------------------ |
| Config  | `boxers/config.toml`   | Global defaults                                        |
| Data    | `boxers/boxes/<uuid>/` | Box metadata and persistent guest directories          |
| Data    | `boxers/runtimes/`     | Managed Proton releases and Steam Linux Runtime images |
| Cache   | `boxers/downloads/`    | Archives indexed by checksum                           |
| State   | `boxers/logs/`         | Supervisor events by box ID                            |
| Runtime | `boxers/instances/`    | Live instance records and control pipes                |

`boxes` assigns a UUID at creation. Renaming changes the display name in TOML, so running instances and paths keep their identity. Cloning creates a fresh ID and copies symlinks as links. Box creation and configuration writes use temporary paths followed by rename.

The host keeps `config.toml` and `apps.toml` at the box root. The sandbox receives individual writable mounts for `prefix`, `home`, `applications`, `imports`, `data` and `cache`. The home mount appears at `/home/player`. Treat everything in those six directories as guest-controlled, including Wine drive mappings.

## Launch path

1. The CLI resolves the box under the catalog lock. `config` combines built-in defaults, global settings and local overrides. Launch options take precedence. Unknown schema versions and invalid settings fail validation.
2. `permissions` restricts explicit grants to distinct destinations directly under `/mnt`. An external executable gets a read-only mount under `/input`. Sharing its containing directory requires an explicit choice.
3. `sandbox` builds a mount list, environment, working directory and argument vector. It opens bind sources with `openat2` restrictions against symlinks and magic links and checks their types. The launch command takes ownership of those descriptors until spawn. A dry run describes this plan and redacts user-defined environment values. Arguments remain visible.
4. The supervisor starts Bubblewrap with a cleared environment. Bubblewrap builds a private root, mounts selected system resources read-only and creates private process, IPC, user and hostname namespaces. Networking is private by default. Online launches share the host network. The kernel, exposed devices and individual session sockets remain shared attack surfaces.
5. Wine or [UMU](https://github.com/Open-Wine-Components/umu-launcher) starts inside this boundary. Prefix initialization and helper processes inherit it. Native Wine launches disable further user namespaces. UMU needs nested namespaces for Pressure Vessel. A namespace failure aborts execution.

For native Wine, the Boxers binary is mounted read-only at `/opt/boxers-wine`. It enters its helper mode only at PID 2 under Bubblewrap. The helper initializes a new prefix with Wineboot, runs the selected Wine command and waits for [wineserver shutdown](https://man.archlinux.org/man/wineserver.1.en) so registry writes finish before namespace teardown. Proton uses UMU's own lifecycle inside the outer sandbox. A generated machine ID comes from the box UUID.

## Runtime preparation

Host-side runtime commands retrieve [GE-Proton releases](https://github.com/GloriousEggroll/proton-ge-custom/releases) and select the [Steam Linux Runtime](https://github.com/ValveSoftware/steam-runtime) branch required by Proton's `toolmanifest.vdf`. Existing compatible installations can supply runtime files. Launching an offline box never grants network access for preparation.

`downloads` uses HTTPS, checks GE archives against SHA-512 manifests and Valve images against SHA-256 manifests, and rechecks cached archives. These checks rely on the upstream distribution channel. They provide no independent publisher authentication. The extractor uses libarchive to read entries, bounds sizes and counts, and delays symlink creation until file writes finish. Each validated tree is published separately by rename. A failed Valve download can leave a valid GE release installed.

The outer sandbox mounts the selected Proton directory and required runtime components read-only. A private temporary area holds UMU state and a writable runtime lock. The guest receives no access to the download cache or runtime catalog.

## Supervision and reuse

`processes` publishes a locked instance record before releasing the catalog lock. Shared directory locks prevent cloning, destruction and managed runtime removal during a launch, even across different session directories. Other commands send requests through a private FIFO. The supervisor checks process ancestry and namespace IDs and uses Linux pidfds to forward signals. Forced shutdown targets the sandbox. Optional systemd user scopes enforce requested cgroups v2 limits, while the supervisor handles timeouts.

## Local web interface

`cli::web` embeds the files in `web/` at compile time. Rebuild the binary after editing them. The server binds to IPv4 loopback and serves a fixed set of assets. Its JSON API accepts typed operations, checks the session key and runs blocking catalog work outside the HTTP event loop. Each operation locks the same catalog as the CLI.

Launch requests start the running Boxers executable with a specific subcommand, `--by-id` and `--detach`. The child acquires the catalog lock and follows the normal launch path. The server never holds the lock while waiting for startup. The interface polls for changes while visible and uses stable IDs across renames.
