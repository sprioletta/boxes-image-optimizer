# Architecture

Boxes Image Optimizer is a native GTK 4/libadwaita application. The implementation keeps image inspection and optimization logic independent from the GTK presentation layer wherever practical.

## Application structure

- **Application entry point — `src/main.rs`:** creates the Adwaita application, window, navigation, Dashboard and Images pages; coordinates discovery, estimation, and optimization; presents operation status and results.
- **Core discovery — `src/core/discovery.rs`:** enumerates configured roots, invokes QEMU metadata commands, classifies supported formats, and collects image diagnostics.
- **Core compression — `src/core/compression.rs`:** describes format capabilities and calculates read-only sampled estimates.
- **Core optimizer — `src/core/optimizer.rs`:** performs guarded in-place optimization through a temporary output, validation, backup handling, and replacement.
- **Library boundary — `src/lib.rs`:** exposes the UI-independent core modules so their domain behavior can be tested without starting GTK.

## Runtime workflow

1. The application starts and presents the Dashboard and Images views.
2. Discovery runs asynchronously against the standard native and Flatpak GNOME Boxes image directories.
3. QEMU metadata and read-only diagnostics are collected for recognized images.
4. A shared estimate manager schedules compression estimates. It processes one job at a time, coalesces requests for the same path, prioritizes a selected image over queued Dashboard work, and caches successful results using file size and modification time.
5. When the user explicitly starts optimization, the core optimizer creates a temporary output and validates it before replacing the source image.

GTK objects remain on the main context. Filesystem discovery, QEMU inspection, estimation, and conversion work are dispatched through GIO's blocking worker pool so long-running commands do not block normal UI interaction.

## External process execution

QEMU and compression utilities are invoked as child processes with individual arguments rather than through a shell command string. Standard output, standard error, and exit status are interpreted according to the operation. Errors are returned to the application and surfaced to the user.

## Data and state

- The image inventory is held in application memory and refreshed by discovery.
- Compression estimates are cached in memory for the lifetime of the application. A changed file size or modification time invalidates the corresponding cached result.
- The application does not maintain a persistent task database or operation history.
- The application does not manage libvirt domains, VM power state, snapshots, or backing-chain mutations.

## Design constraints

- Discovery and analysis must remain read-only.
- Missing optional QEMU metadata must remain unknown; it must not be silently interpreted as zero or healthy.
- Guest-visible allocation-map data must not be described as host filesystem allocation or guaranteed reclaimable space.
- Optimization must use a temporary output and complete validation before source replacement.
- Destructive operations require explicit user action and clear recovery information.
- UI wording must distinguish a diagnostic result, an estimate, and a measured optimization result.
