# User interface

The application uses GTK 4 and libadwaita and follows GNOME interaction conventions. The interface is organized around two primary destinations: **Dashboard** and **Images**.

## Dashboard

The Dashboard provides an at-a-glance view of the discovered image inventory:

- Number of recognized virtual disk images.
- Combined current file size.
- Estimated savings across images with supported native compression.
- Progress and completion status while the shared estimator processes eligible images.

The image inventory is discovered automatically when the application starts. The Dashboard distinguishes estimated savings from measured results and explains that sampling cannot guarantee the outcome of a later optimization.

## Images

The Images page is the primary workspace for inspecting and optimizing virtual disks.

The page uses a compact activity strip, a dedicated inventory toolbar, a secondary scan-status line, and a resizable split view. The inventory and selected-image panel use native GNOME typography and spacing rather than application-wide font-size overrides. The selected-image metrics emphasize values while keeping explanatory text secondary.

### Inventory

Each row presents the filename, parent folder, detected format, file size, and diagnostic status. The search field filters by filename, location, or format. The refresh control reruns discovery and diagnostics.

Critical images remain selectable for diagnostics but are not eligible for optimization. The diagnostic status is intentionally conservative: a clean result means only that the available checks did not report an issue.

### Selected-image details

The detail panel prioritizes the health summary and useful capacity metrics. The compression estimate is presented as a primary result. Advanced information is grouped into collapsed sections:

- Integrity and diagnostics.
- Compression options.
- Image configuration.
- Backing chain.
- Internal snapshots.
- Allocation map.

Technical sections show only information reported by QEMU. Missing fields remain unspecified rather than being filled with assumed values.

### Optimization

The selected-image panel contains an **Optimize image** button directly below the compression estimate. The button is disabled when the image does not meet the safety requirements. Starting it opens an explicit confirmation dialog reminding the user to shut down the VM and ensure that no other process is writing to the image.

Images currently open by another process are labeled **In use**. Their full diagnostics and compression estimates are skipped, and optimization is disabled. **In use** is an availability state, not a health result; it must never be presented as **No issue reported**.

The **Preferences** window contains the **Keep a backup of the original image** setting. It is enabled by default and saved between application sessions. When enabled, a separate .bak copy is created before replacement; existing backups are never overwritten.

During optimization, the Images page reports progress and the current operation state. On success, the final file size and measured space change are emphasized in the selected-image panel. The compression method, original size, estimate comparison, and backup path are available in the collapsed **Technical details** section.

## Terminology and presentation rules

- Use **image** for a virtual disk image and **virtual machine** for the VM that uses it.
- Use **file size** for bytes occupied by the image file and **virtual capacity** for the guest-visible disk capacity.
- Use **allocated on disk** only for the size reported by QEMU; do not imply that it is necessarily reclaimable.
- Use **estimate** for sampled predictions and **actual result** for measured post-optimization values.
- Use **optimize** for the modifying workflow and **inspect**, **analyze**, or **refresh** for read-only operations.
- Use **No issue reported** rather than an unqualified **Healthy** status.
- Keep advanced diagnostics in expandable sections and reserve prominent visual emphasis for primary actions and user-relevant results.

The application does not currently expose task scheduling or a persistent operation-history view. Navigation should show only workflows that are available in the shipped interface.
