# Changelog

All notable URAAM changes are documented here.

## [5.4.0] - 2026-12-22

### Added
- Experimental Rust engine, opt-in and reversible (`URAAM_API_ENGINE=rust`), alongside the default Bash engine: read-only JSON API, plan, backup and guarded apply/restore sharing one lock and one durable journal.
- GTK4 frontend can use the Rust bridge read-only and shows which engine answered; Bash remains the default.
- Catalogue identity policy: `--catalogue` is the only selector; a manifest-pinned hash is verified and an unpinned catalogue needs its exact SHA-256 approval.
- Conditional-reversibility policy in both engines: `guaranteed` keeps the ordinary confirmation, `conditional` requires a named warning and `APPLY N CONDITIONAL`, `unavailable` is refused.
- `device_mutation` (confirmed / potential / uncertain / none) replaces the single boolean in reports.
- Hybrid packaging: stripped Rust payload beside the Bash engine, SHA-256 sums, launcher with architecture/libc detection, local offline install/verify/rollback.

### Fixed
- Restore and APK installer now share the apply lock and refuse a pending operation journal.
- Restore refuses a package whose APK code is gone (`APK_MISSING`) instead of sending a command that must fail.

### Notes
- `guaranteed` names APK code persistence, not restore success and not application-data recovery.
- Shizuku and root remain served by the Bash engine.

## [5.3.0] - 2026-12-21

### Added
- Validate every debloat profile offline against the bundled UAD-NG catalogue, using the same package-ID grammar as the runtime.
- Add regression suites for installation layouts, release resolution, update provenance and APK/restore safety parity.

### Fixed
- Standalone Linux, Termux and GTK4 installations now ship the UAD-NG catalogue and the curated profiles. Uninstall uses the real `uraam` package name and keeps user configuration, backups and logs.
- Release resolution no longer depends on the GitHub API: the stable release redirect and deterministic asset names are used, with downgrade refusal and a local `.deb` fallback that needs no network.
- Updates are pinned to a release tag, verified against the published `SHA256SUMS` before any privileged write, and replace the engine and metadata transactionally with rollback and preserved arguments.
- APK installation no longer grants every runtime permission implicitly (`-g` is opt-in and warned about); install and restore commands are bounded by the device timeout and recheck device identity before a batch.
- Termux package maintainer scripts use `$PREFIX`, and the GTK4 launcher finds a `/usr/local` installation.

### Changed
- `Safe-*` profiles were conservatively cleaned of entries absent from the pinned UAD-NG catalogue or no longer classified Recommended; duplicate IDs, missing metadata and one invalid JSON profile were repaired.
- CI actions are pinned by commit SHA, the dead GUI workflow path is fixed, `installer.sh` is covered, and macOS is documented as unsupported best effort because it requires `flock` and Bash 4+.
- README screenshots now use the existing project captures.

### Safety and compatibility
- A release checksum proves integrity, not authenticity: it is published beside the assets, so a signature with an out-of-band key remains a maintainer decision.
- No real Android device was validated for this release; hardware validation remains Rom's responsibility.

### Validation
- Mocked shell suites, the offline profile validator, the UAD-NG metadata check and the Python API/GUI contracts are run in CI; package builds are validated in pull-request mode.
- No physical device, root backend or Shizuku service is used by the automated tests.

## [5.2.0] - 2026-11-15

### Added
- Complete the optional GTK4 desktop foundation with a branded Cyberpunk Glass interface.
- Add a read-only desktop dashboard for device status and Android user-0 package inventory.
- Package the GTK frontend, API protocol adapter, bridge process, stylesheet, desktop launcher and SVG icon in the Debian package.
- Add desktop database and icon-cache refresh handling to the Debian package lifecycle.
- Validate Debian package installation, upgrade, removal and preservation of user configuration, backups and logs in CI.
- Build and validate Debian and Termux packages automatically for published releases.

### Safety and compatibility
- Keep the GTK frontend read-only; package-changing Android operations remain in the Bash CLI.
- Preserve the existing Bash engine, command-line workflows and user-data paths.
- Keep GTK4 dependencies optional and Termux CLI-only.
- Validate the read-only JSON bridge and enforce its documented command boundary.

### Validation
- GTK4 frontend smoke test and Python syntax/bindings checks.
- Bash syntax, ShellCheck and shell-safety regression tests.
- Debian package layout, desktop-file validation, install/uninstall lifecycle and upgrade preservation tests.
- Debian and Termux package metadata and payload validation.

## [5.1.0] - 2026-11-12

### Added
- Optional GTK4 desktop frontend installation from the universal Linux installer.
- Desktop application-menu entry and official SVG icon for Linux desktop environments.
- Debian package support for the GUI payload while keeping GTK4 dependencies optional.
- Read-only desktop integration for device information and Android user-0 package inventory.

### Compatibility and safety
- Bash remains the complete interface for package-changing operations.
- Termux remains CLI-only.
- Existing user configuration, backups, and logs are preserved by the GUI installation lifecycle.
