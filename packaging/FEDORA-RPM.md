# Fedora RPM package

This repository can produce a native Fedora RPM using `cargo-generate-rpm`.
The RPM installs the application binary, GNOME launcher, scalable SVG icon,
AppStream metadata, and a helper for creating a per-user desktop shortcut.

## Build on Fedora

Install the build and runtime prerequisites:

```bash
sudo dnf install gcc gtk4-devel libadwaita-devel qemu-img gzip zstd desktop-file-utils
```

From the repository root:

```bash
cargo build --release
desktop-file-validate data/desktop/io.github.sprioletta.BoxesImageOptimizer.desktop
cargo install --locked cargo-generate-rpm
cargo generate-rpm
```

The RPM is written to `target/generate-rpm/`. The package version is read
directly from `Cargo.toml`.

## Install

Install the generated package (the wildcard is convenient because the RPM
filename includes the version and architecture):

```bash
sudo dnf install ./target/generate-rpm/boxes-image-optimizer-*.rpm
```

The application is then available from the GNOME applications grid as
**Boxes Image Optimizer**. The RPM installs its icon in the system hicolor
icon theme and its launcher in `/usr/share/applications`.

## Add a desktop shortcut

RPM packages install application launchers system-wide; they should not write
into individual users' home directories during package installation. After
installing, run this command as the desktop user (never with `sudo`):

```bash
boxes-image-optimizer-create-desktop-shortcut
```

The helper copies the installed launcher into the user's configured Desktop
folder and marks it trusted when GNOME's GIO metadata is available.

GNOME does not display desktop icons by default on every installation. If the
shortcut file exists but no icon appears on the desktop, enable a desktop-icons
extension such as Desktop Icons NG. The application remains available from the
GNOME applications grid regardless.

## Uninstall

```bash
sudo dnf remove boxes-image-optimizer
```

Removing the RPM removes the system application, launcher, icon, and helper.
A desktop shortcut previously copied into a user's Desktop folder is a
per-user file and is intentionally not deleted by RPM.
