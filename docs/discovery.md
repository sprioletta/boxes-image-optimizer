# Discovery, diagnostics, and compression

This guide describes the image inventory, read-only analysis, compression estimates, and verified optimization workflow exposed by Boxes Image Optimizer.

## Automatic image discovery

When the application starts, it checks the standard per-user GNOME Boxes image directories:

- Native installation: `~/.local/share/gnome-boxes/images`
- Flatpak installation: `~/.var/app/org.gnome.Boxes/data/gnome-boxes/images`

Directories that do not exist are ignored. The application does not scan the entire home directory, system-wide storage, custom folders, or additional libvirt pools. The refresh control runs the same discovery process again.

Discovery recursively examines regular files up to the configured maximum depth. Symbolic links are skipped. QEMU metadata, rather than a filename extension alone, is used to identify supported image formats.

### Recognized formats

The inventory supports QEMU-reported QCOW, QCOW2, RAW, VDI, VMDK, VPC/VHD, and VHDX formats. RAW has no reliable identifying header, so a file is classified as RAW only when it has an explicit `.img` or `.raw` extension. Unknown formats and ambiguous files are omitted rather than guessed.

For each recognized image, the application records the filesystem file size and available QEMU metadata such as virtual capacity, allocated size, backing-file information, and format-specific configuration.

## Image diagnostics

### Health assessment

The inventory presents diagnostic states plus a separate availability state. Known corruption and review findings take precedence; otherwise an active image is labeled **In use** rather than being presented as clean:

- **In use:** another process has the image open. Full diagnostics and compression estimates are skipped, and optimization is disabled. This is an availability state, not a health assessment.

- **Critical:** QEMU reports corruption or consistency-check errors. Critical images cannot be selected for optimization.
- **Review:** available checks report cluster leaks, backing-chain anomalies, or internal snapshot metadata anomalies. Optimization is blocked.
- **Partial:** one or more diagnostic operations could not be completed. The result is incomplete.
- **No issue reported:** the available checks did not report a known anomaly. This does not prove that the image is fault-free.

The assessment is based only on the checks and metadata available for the image. Missing information is not treated as a successful check.

### QCOW2 consistency

For QCOW2 images, the application runs `qemu-img check --output=json` without repair options. It records QEMU's exit status and available counters for clusters, corruption, leaks, and consistency errors. Diagnostic messages emitted by QEMU are grouped by category to keep repeated findings readable while retaining an example and occurrence count.

This is an inspection only. The application never invokes QEMU repair mode.

### Backing chains and snapshots

For QCOW2 images, QEMU backing-chain information is inspected when available. The application reports layer filenames, formats, virtual capacities, allocated sizes, and declared backing references. It flags missing files, unresolved or repeated paths, format mismatches, missing metadata, and differing virtual capacities for review.

Internal QCOW2 snapshot metadata is displayed when QEMU provides it. The application checks for duplicate or missing identifiers and names and invalid nanosecond fields. It does not create, delete, apply, merge, or edit snapshots.

### Allocation map

For QCOW2 images, `qemu-img map --output=json` provides a read-only view of guest-visible extents. The application classifies data, known-zero, top-level unallocated, backing-chain-resolved, and preallocated extents using the fields returned by QEMU.

These values describe guest-visible address ranges. They are not measurements of host filesystem allocation, and they must not be added together as unique coverage or interpreted as guaranteed recoverable disk space. Missing map fields are not inferred.

## Compression capabilities

The Images detail panel reports compression options for the detected format. Capability information is not a prediction of how much a particular image will shrink.

| Format | Available compression behavior |
|---|---|
| QCOW | zlib/DEFLATE-compressed clusters |
| QCOW2 | zlib; Zstandard when the compatibility level and QEMU support it |
| VMDK | compressed output only for the `streamOptimized` subformat |
| RAW, VDI, VHD, VHDX | no native compressed output through the supported QEMU conversion workflow |

QCOW2 compatibility level 0.10 is limited to zlib. Zstandard requires compatible QCOW2 metadata, normally compatibility level 1.1. If the compatibility metadata is unavailable, Zstandard support is shown as conditional.

Compressed QCOW/QCOW2 clusters are read-only. If a guest later modifies a compressed cluster, QEMU rewrites that cluster uncompressed.

## Sampled compression estimate

The estimate presents an estimated final image-file size and potential overall reduction for the current image. It is calculated without modifying the source.

1. The application reads the QEMU allocation map and considers guest-visible extents marked as data, excluding known-zero extents.
2. For QCOW and QCOW2, it reads the cluster size reported by `qemu-img info` and uses one cluster as the sample unit. Other supported formats use 256 KiB samples.
3. It selects up to 64 evenly distributed sample windows across eligible extents. The maximum sample budget therefore depends on the QCOW cluster size (for example, 4 MiB for 64 KiB clusters).
4. `qemu-io` reads the selected guest-visible byte ranges. Samples are held independently in memory; no sample image or temporary sample file is created.
5. Each sample is compressed as an independent stream with gzip as a proxy for QEMU's zlib/DEFLATE behavior. This prevents matches from crossing sample/cluster boundaries and overstating compression. Zstandard is measured independently in the same way when it is available and supported for the image.
6. `qemu-img measure` supplies a required-output-size baseline using the destination format options. The sampled payload reduction is applied to that baseline to estimate final file size and overall reduction.

The estimate is intentionally bounded to keep analysis responsive. It can miss unusual data regions and does not reproduce every conversion detail, including image metadata changes, sparse zero-block handling, and QEMU conversion behavior. The estimate must therefore be treated as guidance, not as a guaranteed final size or recoverable-space promise.

### Calibration reference: Fedora QCOW2

A Fedora QCOW2 image was used as a real-world calibration case. The image had an 80 GiB virtual capacity and an approximately 53.8 GiB source file. A completed optimization produced a 22.5 GiB file (approximately 58.3% reduction).

With the current cluster-based, independently compressed sampling method, the read-only estimate for the same source image was:

| Algorithm | Estimated final size | Estimated reduction |
|---|---:|---:|
| zlib/DEFLATE | 22.7 GiB | 57.8% |
| Zstandard | 22.8 GiB | 57.6% |

This is a useful calibration point: the zlib estimate was 0.2 GiB above the observed result, and the Zstandard estimate was 0.3 GiB above it. It validates the method against this particular image and QEMU environment only; it is not a general accuracy guarantee. Keep this case as a regression reference when changing the estimator, and compare future estimates with actual optimized file sizes before adjusting its sampling or extrapolation logic.

A shared in-memory estimate manager serves both the Dashboard and selected-image detail panel. It coalesces duplicate requests for the same path, processes one estimate at a time, prioritizes a selected image over queued background work, and reuses successful results while the file size and modification time remain unchanged. Results are recalculated after the application is restarted or when the file metadata changes.

The optional Zstandard estimate requires the `zstd` command. The primary estimate requires `gzip` and `qemu-io`.

## Verified in-place optimization

The Images detail panel provides an explicit **Optimize image** operation for supported QCOW, QCOW2, and VMDK streamOptimized images. This operation modifies the selected image after creating and validating a temporary output.

### Eligibility

Optimization is blocked when the image is critically damaged, has review warnings, has a backing file, contains internal snapshots, fails the required QCOW2 consistency check, or does not have a supported native compression method.

The user must confirm that the virtual machine is shut down. The application cannot reliably detect every active VM or external writer; the user must ensure that no process is using the image.

### Conversion and verification

- The source is converted to a temporary image in the same format. QCOW2 output uses zlib/DEFLATE; VMDK output uses the streamOptimized subformat.
- The application checks the output format, virtual capacity, and expected compression configuration.
- Persistent QCOW2 bitmap metadata is requested during conversion and compared with the source when present.
- `qemu-img compare` verifies guest-visible content.
- QCOW2 output must pass a non-repairing consistency check.
- The source is rechecked before replacement to detect unexpected changes.
- Source file permissions are applied to the verified output before installation.

The source is not replaced if conversion or verification fails.

### Backup and replacement

The **Keep a backup of the original image (.bak)** option is enabled by default. The application creates a full independent copy before replacing the source. If the first backup name already exists, numbered names such as `.bak.1` and `.bak.2` are used; existing backups are never overwritten. The backup requires additional free space approximately equal to the current image file size.

When backup retention is disabled, the original is staged temporarily for rollback and removed only after the verified output is installed. If installation fails, the application attempts to restore the original.

### Result reporting

After successful optimization, the interface emphasizes the final image-file size and the measured space recovered. If the result is larger than the source, it reports the additional space used instead. The method, original size, estimate comparison, and backup path are available under **Technical details**.

The measured change is calculated from complete image-file sizes. It is not the same metric as the sampled guest-data estimate, which is based on selected payload bytes. The two values can legitimately differ.

After optimization, refresh the inventory to update the displayed metadata and diagnostic results.
