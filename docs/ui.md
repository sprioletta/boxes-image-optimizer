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

### Inventory

Each row presents the filename, parent folder, detected format, file size, and diagnostic status. The search field filters by filename, location, or format. The refresh control reruns discovery and diagnostics.

Critical images remain visible for context but cannot be selected for optimization. The diagnostic status is intentionally conservative: a clean result means only that the available checks did not report an issue.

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

The optimization controls are presented separately from read-only analysis. The interface explains why an image is ineligible, reminds the user to shut down the VM, provides an enabled-by-default backup option, and requires explicit confirmation before the operation can start.

During optimization, the interface reports progress and the current operation state. On success, the final file size and measured space change are emphasized. The compression method, original size, estimate comparison, and backup path are available in the collapsed **Technical details** section.

## Terminology and presentation rules

- Use **image** for a virtual disk image and **virtual machine** for the VM that uses it.
- Use **file size** for bytes occupied by the image file and **virtual capacity** for the guest-visible disk capacity.
- Use **allocated on disk** only for the size reported by QEMU; do not imply that it is necessarily reclaimable.
- Use **estimate** for sampled predictions and **actual result** for measured post-optimization values.
- Use **optimize** for the modifying workflow and **inspect**, **analyze**, or **refresh** for read-only operations.
- Use **No issue reported** rather than an unqualified **Healthy** status.
- Keep advanced diagnostics in expandable sections and reserve prominent visual emphasis for primary actions and user-relevant results.

The application does not currently expose task scheduling or a persistent operation-history view. Navigation should show only workflows that are available in the shipped interface.
