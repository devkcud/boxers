# Boxers implementation plan

- [x] Build the Rust CLI and exercise typed configuration, precedence and XDG storage with temporary roots.
- [x] Verify stable IDs, cloning, locking, confirmations and symlink-safe deletion.
- [x] Inspect the resolved mount policy and run negative and positive sentinel tests in real namespaces.
- [x] Exercise Wine, utilities, argument preservation, signal forwarding and simultaneous instances.
- [x] Verify UMU and Pressure Vessel requirements, offline runtime selection and prefix handling.
- [x] Test GE release selection, checksum failures, bounded extraction, atomic install and removal protection.
- [x] Exercise shortcuts, desktop entries, permission overrides and resource controls.
- [x] Run doctor, document setup, threat model, script review and compatibility limits.
- [x] Run release build, formatting, strict Clippy and tests. Record unavailable live checks separately.

## Verification on Arch Linux

- Release build and installation into a temporary root passed. Formatting and strict all-target Clippy passed.
- `cargo test` passed 31 tests and listed 18 opt-in tests. The release suite with `--include-ignored` passed all 49 with zero skipped.
- Verified a fresh GE-Proton11-20 and Steam Linux Runtime 4 download. Reused the checksum-verified archives in the final offline installer and shortcut workflow. All test boxes were temporary.
- Native Wine 11.23 installed an EXE and an MSI. UMU 1.4.4 ran the test installer and application. Windows tests were headless. Separate live checks covered Wayland, Vulkan, X11 GL, PulseAudio and systemd limits.
- Remaining compatibility work includes commercial games, anti-cheat, physical controllers, interactive GUI utilities, older runtime branches and other distributions. See [Proton notes](docs/PROTON.md) for offline warnings.
