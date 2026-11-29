# Product roadmap

This document separates capabilities available in the current application from optional future extensions.

## Current product capabilities

- Native GTK 4/libadwaita desktop application.
- Automatic discovery of images in the standard native and Flatpak GNOME Boxes directories.
- QEMU-based format identification and metadata inspection.
- QCOW2 integrity, allocation-map, backing-chain, and internal-snapshot diagnostics.
- Image inventory search, health summaries, capacity information, and expandable technical details.
- Shared, cached sampled compression estimates.
- In-place optimization for supported QCOW, QCOW2, and VMDK streamOptimized images, with a contextual action in the selected-image details.
- Persistent application preferences, including the original-image backup setting.
- Temporary output generation, content comparison, QCOW2 verification, backup retention, and rollback handling.
- Manually dispatchable GitHub Actions checks for formatting, compilation, unit tests, and Clippy.

## Potential future extensions

The following items are not part of the current user interface or supported workflow. They should be designed and implemented only when there is a clear product requirement:

- User-configured image directories and additional libvirt storage pools.
- Reliable VM activity integration, if a safe and supported source of state becomes available.
- Persistent operation history and detailed operation reports.
- A task queue for multiple long-running operations.
- Notifications and further desktop integration improvements.
- Additional packaging and distribution channels, including Flatpak.
- Expanded localization and accessibility review.

## Release-quality principles

Future changes should preserve the following product standards:

1. Never describe an estimate as a guaranteed result.
2. Keep read-only inspection separate from operations that modify images.
3. Explain why an operation is unavailable and what the user can do next.
4. Preserve the original until the converted output has passed all required checks.
5. Never overwrite an existing backup.
6. Keep primary workflows clear and advanced diagnostics discoverable without overwhelming the interface.
7. Update user documentation whenever behavior, supported formats, safety conditions, or visible terminology changes.
