# 0.5.0 Prototype Research Notes

## GNOME Boxes scope and storage
GNOME documentation states that Boxes stores disk images by default in `~/.local/share/gnome-boxes/images/`, and can also read images from storage used by software interfacing with libvirt. For this prototype, the default location is a discovery starting point, not proof that every detected file is a Boxes-native managed image. Audit identification and edge cases before implementation.
- https://gnome.pages.gitlab.gnome.org/gnome-boxes/disk-images.html
- https://gnome-boxes-51ec8e.pages.gitlab.gnome.org/backup.html

The Boxes backup documentation describes the disk image and machine configuration (XML) as distinct components. Image-only optimization must not imply that it backs up or restores a complete VM configuration.

## GNOME UI references
Use GTK4/libadwaita patterns and widget conventions, prioritizing adaptive layout, accessible controls, empty/loading/error states, and native dialogs. UI must remain on GTK's main thread; GTK objects are not thread-safe.
- https://gtk-rs.org/gtk4-rs/stable/latest/docs/gtk4/
- https://github.com/GNOME/libadwaita

## Durable job queue reference
A SQLite-backed Rust job queue project describes persistence, durable jobs and recovery/heartbeat concepts. This is a reference for evaluation only; it is not a selected dependency.
- https://github.com/apalis-dev/apalis-sqlite

## Research limitations and next audits
- Inspect Boxes source/documentation and actual storage conventions across releases; establish criteria to distinguish native images from arbitrary files.
- Evaluate competing GNOME/GTK apps for navigation, inventory/table, split view, logs and settings patterns, not their image domain.
- Compare systemd user-service, socket activation, IPC protocol and SQLite options, with portability and recovery as primary criteria.
- Verify QEMU QCOW2 feature/version requirements across distributions.

## Adaptive professional UI direction
Libadwaita documentation supports adaptive navigation and split layouts (NavigationSplitView, OverlaySplitView, Breakpoints, Clamp, StatusPage and adaptive dialogs). These patterns inform the UI blueprint; layout should adapt rather than enforce fixed widths.
- https://gnome.pages.gitlab.gnome.org/libadwaita/doc/main/adaptive-layouts.html
- https://github.com/GNOME/libadwaita/blob/main/doc/adaptive-layouts.md

## Initial architecture assessment of current code
Repository audit confirms the 0.3.4 UI/coordinator is concentrated in a large main.rs (roughly 122 KB), and current docs describe in-memory inventory/estimate cache with no persistent job history. Core discovery, compression and optimizer code exist as separate files and provide safety logic to audit. The prototype must shift long-running execution and logging ownership out of the GUI.
