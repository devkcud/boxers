# Contributing to Boxers

Use Rust stable, edition 2024, on Linux. Install the build dependencies in [the README](README.md). Commit Cargo.lock. Keep changes small enough to review and include a regression test for any change to the sandbox.

## Local checks

```sh
cargo fmt --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test
cargo build --release
```

The default suite prints explicit reasons for ignored tests. The web tests bind ephemeral IPv4 loopback ports and use temporary XDG directories. Use an unprivileged desktop session for the opt-in checks. Each test uses temporary data. The desktop checks connect to real display and audio services. Avoid running them during a sensitive session.

| Command                                                                | Coverage and prerequisites                                                                                                                                                                                                   |
| ---------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `make live`                                                            | Real Bubblewrap, user and network namespaces, pidfds, Wine, x86-64 MinGW GCC, Python 3 and a locally discoverable GE-Proton with matching UMU and Steam runtime                                                              |
| `cargo test --test live filesystem_and_process_isolation -- --ignored` | Filesystem, process, environment and persistence assertions with explicit shared networking. Does not test offline networking.                                                                                               |
| `cargo test --test shortcuts -- --ignored`                             | Wine command resolution and dry runs                                                                                                                                                                                         |
| `cargo test --test msi -- --ignored`                                   | Uses MinGW and sandboxed Wine to create and install a tiny MSI and check for its target directory                                                                                                                            |
| `cargo test --test session -- --ignored`                               | A live Wayland session with XWayland, wayland-info, glxinfo, Vulkan GPU, vulkaninfo, pactl, PulseAudio socket and systemd user scopes                                                                                        |
| `cargo test --release --test download -- --ignored`                    | Downloads and verifies official releases, compiles a harmless Windows installer with MinGW, installs and runs it offline, then destroys the box. Requires network access for downloads and several GiB of temporary storage. |

The download test can reuse an existing test archive directory on the same filesystem via `BOXERS_TEST_ARCHIVES`. It rechecks upstream manifests and hashes. Use `make test 'TEST_ARGS=--test live -- --ignored'` to select a suite through Make.

## Review boundaries

- Exercise new resource access with a positive case and a denial case. Use harmless synthetic files and avoid personal data.
- Keep guest-writable paths out of host-side command discovery, configuration, logs and desktop entry creation. Preserve OS strings and pass arguments individually.
- Never run a Windows installer or prefix tool outside Bubblewrap. Keep runtime acquisition separate from launch. Namespace errors must stop execution.
- Check [the threat model](SECURITY.md) and [architecture](ARCHITECTURE.md) when changing a mount, device, environment key or process boundary.
- Schema 1 has no earlier format. When adding a version, test conversion from the previous format, reject unknown newer versions, validate before atomic replacement and preserve the old data on failure.
- Report the actual runner, runtime and kernel features exercised. Identify skipped tests and distinguish dry runs from application execution.
