# Discovery engine

The discovery module is a UI-independent, read-only filesystem enumerator and QEMU format inspector.

## Current behavior

- Recursively examines caller-provided roots up to a caller-provided depth.
- Inspects regular files regardless of extension using `qemu-img info --output=json`.
- Recognizes QEMU-reported QCOW, QCOW2, RAW, VDI, VMDK, VPC/VHD, and VHDX formats.
- Detects extensionless and backup-named QCOW2 files.
- Requires an explicit `.img` or `.raw` extension for RAW classification because arbitrary files have no reliable RAW signature.
- Records path, verified format, and file length reported by filesystem metadata.
- Captures QEMU virtual size, reported allocated size, and backing-file metadata when available.
- Captures QCOW2 compatibility, compression type, lazy-refcount, refcount-bit, corruption, and extended-L2 fields when reported.
- Runs `qemu-img check --output=json` for QCOW2 images without any repair option; reports the QEMU consistency status and available cluster/corruption/leak counters. Exit codes 0, 2, and 3 are retained as distinct outcomes; unsupported formats and execution errors are reported separately.
- Reads the optional `snapshots` array from `qemu-img info --output=json` and displays internal snapshot IDs, names, VM-state sizes, and UTC epoch timestamps when provided. Validates snapshot metadata read-only, reporting duplicate IDs, missing IDs or names, and nanosecond fields outside the valid range; incomplete snapshot entries are retained so missing identifiers remain visible.
- Runs `qemu-img info --backing-chain --output=json` for QCOW2 images and lists each layer's filename, format, virtual size, allocated size, next backing reference, and declared backing format when reported.
- Validates reported backing-chain paths and metadata read-only, warning about missing backing files, unresolved references, repeated/circular paths, path mismatches, declared-versus-detected backing-format mismatches, missing format/virtual-size metadata, and differing virtual sizes between overlay and backing layers. Size differences are review findings rather than automatic proof of corruption or invalidity.
- Runs `qemu-img map --output=json` for QCOW2 images and classifies map extents using QEMU's `data`, `zero`, `depth`, `length`, and optional `offset` fields.
- Reports guest-visible bytes and extent counts for data extents (`data=true`), known-zero extents (`zero=true`), explicit top-level unallocated extents (`data=false`, `zero=false`, `depth=0`, no `offset`), and extents resolved from a backing image (`depth>0`).
- Counts extents where QEMU reports `data=false` with a file offset as preallocated but not currently in use.
- The unallocated classification is intentionally conservative: it requires all four fields to be present with the stated values. Missing fields are not treated as holes. These classifications are independent indicators; they must not be added together as unique coverage or interpreted as host allocation or guaranteed savings.
- Displays map-inspection failures separately from image-discovery failures; missing map fields are never inferred.
- Displays available metadata alongside each image in the Images page; missing optional fields remain unspecified.
- Keeps the selected image's health summary and key capacity metrics visible; technical metadata is grouped into collapsed, expandable sections so the inventory remains readable at a glance.
- Skips symbolic links.
- Returns filesystem and QEMU execution problems as non-fatal issues.
- Sorts results for deterministic presentation.

## GNOME Boxes integration

The application offers an explicit **Analyze images** action from the Dashboard and Images pages. It scans these existing per-user locations:

- `~/.local/share/gnome-boxes/images` for native installations.
- `~/.var/app/org.gnome.Boxes/data/gnome-boxes/images` for Flatpak installations.

Folders that do not exist are ignored. The scan runs on the GIO blocking-I/O thread pool so the GTK interface remains responsive. The interface displays candidate paths, QEMU-verified formats, filesystem file sizes, QEMU metadata, and non-fatal issues.

The discovery scan does not scan the entire home directory, query libvirt, inspect VM activity, or modify files. The consistency check is strictly non-repairing: it never passes `-r`/ `--repair` to QEMU. Internal snapshot metadata and backing-chain details are informational only; the application does not create, apply, delete, merge, or rewrite snapshots or image layers. A separate, explicit compression action is documented below. Custom locations and additional libvirt storage pools are not included in this milestone.

## Important limitations

QEMU metadata inspection and the non-repairing consistency check do not prove that an image is safe to modify or inactive. The application cannot reliably detect every active VM or other writer; users must shut down the VM before compression. Consistency checks may be expensive for large images and can report inconsistent results if another process writes to the image concurrently. The reported allocated size is informational and is not an estimate of recoverable space or guaranteed optimization savings. The allocation map identifies preallocated extents that QEMU reports as not currently in use, known-zero guest ranges, and explicit unallocated guest ranges. These byte totals describe guest-visible ranges, not host filesystem allocation or predicted reclaimable storage. Query results may be inconsistent if another process modifies an image during inspection. No estimate of final host file size or guaranteed storage savings is presented. RAW files cannot be distinguished reliably from arbitrary files by content alone. VM activity checks and optimization safeguards remain separate milestones.


## Current-format compression capabilities

The Images detail pane reports compression capabilities for the image's detected format only. It does not propose or perform conversion to a different format and does not estimate savings.

- QCOW: QEMU supports zlib/deflate-compressed clusters; compressed clusters are read-only and rewritten uncompressed if modified.
- QCOW2: zlib is supported; zstd requires compatibility level 1.1. Compatibility level 0.10 is limited to zlib. The configured compression type is displayed separately from the available algorithms.
- VMDK: QEMU compressed output is supported only for the `streamOptimized` subformat. The detected VMDK create type is used when available; otherwise support is shown as conditional.
- RAW, VDI, VHD, and VHDX: QEMU's `qemu-img convert -c` does not provide native compressed output for these formats. Sparse allocation and zero-block reclamation are separate from data compression.

These are QEMU format capabilities, not a prediction that the current image contains compressible data or will become smaller. The capability assessment is read-only.


## Sampled compression estimate

For formats with confirmed native compression support, the Images detail pane places the **Estimate compression** action at the top, directly below the selected image's capacity metrics and before the technical detail sections.

- Reads the QEMU allocation map and selects up to four evenly distributed 256 KiB samples from guest-visible data extents (\`data=true\`, \`zero!=true\`), keeping the total sample budget at 1 MiB.
- Reads each exact guest-visible byte range with `qemu-io` (`read -v OFFSET LENGTH`) and parses QEMU's hexadecimal dump. This avoids `qemu-img dd` offset/count limitations and creates no temporary sample files. The `qemu-io` utility must be installed.
- Concatenates the samples in memory and starts each compression utility only once. Measures DEFLATE using \`gzip\` as a proxy for QEMU's zlib/deflate stream, and Zstandard when the format/compatibility level permits it and \`zstd\` is installed.
- Extrapolates the sampled reduction across the data bytes reported by the allocation map. The result is a compressibility estimate for guest-data payload only; it excludes image metadata, filesystem allocation effects, sparse holes, and any other conversion overhead.
- It is not a predicted final image size, guaranteed host-space savings, or proof that conversion will produce the same result. Sampling may miss unusual data regions, and the image can change if another process writes to it during inspection.
- The estimator never modifies the source image, creates temporary files, runs `qemu-img convert`, or creates a target image. Sampled bytes are captured from `qemu-io` output and held in memory.


## Consistency-check diagnostics and compression evidence

The QCOW2 consistency check retains QEMU's exit status and numeric JSON counters, and also parses error/warning lines emitted on standard error. Repeated messages are grouped by diagnostic category with an occurrence count and one example, avoiding a large unbounded list of cluster-level messages in the interface. For example, repeated `OFLAG_COPIED data cluster` findings are shown as one category with a count. These diagnostics explain why an image is marked critical; they do not attempt to repair or reinterpret QEMU's findings.

When QEMU reports compressed clusters, the detail pane shows both the count and its share of total clusters when that denominator is available. This is evidence that the inspected QCOW2 image contains compressed clusters; it is not a compression ratio by bytes and must not be confused with the sampled DEFLATE/Zstandard estimate. The estimate remains a separate, read-only prediction based on sampled guest-data payload.

## In-place compression test

The Images detail pane offers an explicit **Compress image** action for supported formats. This is a modifying operation, separate from the read-only sampled estimate.

- Uses QEMU's qemu-img convert -c in the existing format: QCOW, QCOW2, or VMDK streamOptimized. QCOW2 output uses zlib/DEFLATE so the actual result can be compared with the sampled DEFLATE estimate.
- The original image is never used as the conversion destination. QEMU writes a temporary sibling image first.
- Before replacing the source, the application checks the output format and virtual capacity, runs qemu-img compare to verify guest-visible content, and runs qemu-img check on QCOW2 output. Persistent QCOW2 bitmaps are requested during conversion and their reported metadata is compared before replacement.
- QCOW2 source images must pass a fresh consistency check. Images with a backing file or internal snapshots are refused because a simple conversion could flatten the backing relationship or omit internal snapshots.
- The user must explicitly confirm that the VM is shut down. The application cannot reliably detect all active writers; never compress an image in use.
- **Keep original as .bak** is enabled by default. The original is retained as image-name.bak; if that path already exists, the next copies use .bak.1, .bak.2, and so on. Existing backups are never overwritten. The backup is a full independent file copy created before the source is swapped. It therefore requires enough free disk space for another image-sized file.
- If backup retention is disabled, the original is staged temporarily for rollback and removed only after the verified conversion is installed.
- If conversion or verification fails, the original remains in place. If installation fails, the application attempts to restore it automatically.
- The result reports the original and compressed file sizes, the actual whole-file size change, and the sampled DEFLATE payload estimate when available. These percentages are not identical metrics: the sampled estimate describes guest-data payload, while the actual file-size change also reflects sparse zero-block handling and image metadata.
- After a successful operation, run **Analyze images** again to refresh inventory and diagnostics.

Compressed QCOW/QCOW2 clusters are read-only and are rewritten uncompressed if later modified by a guest. Compression is therefore best suited to images that are not expected to be actively written.

