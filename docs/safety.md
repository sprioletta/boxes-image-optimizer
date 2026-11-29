# Safety model

Boxes Image Optimizer separates read-only inspection from explicit image modification. The application is designed to avoid changing an image during discovery, diagnosis, and estimation. In-place optimization is a separate operation with preconditions, verification, and recovery handling.

## Read-only operations

The following operations do not intentionally modify source images:

- Filesystem discovery of regular files in the standard GNOME Boxes image directories.
- QEMU format and metadata inspection using `qemu-img info`.
- QCOW2 consistency checks using `qemu-img check` without repair options.
- QCOW2 allocation-map and backing-chain inspection.
- Internal snapshot metadata inspection.
- Sampled compression estimation using `qemu-io` and compression utilities in memory.

Read-only inspection can still return incomplete or inconsistent information if another process changes an image while it is being inspected.

## Image-health interpretation

An image detected as open by another process is labeled **In use**. This is an availability state rather than a health assessment: diagnostics and estimates that could conflict with the active image are skipped, and optimization is blocked. The application must not describe such an image as **No issue reported**.

The inventory uses four diagnostic states:

- **Critical:** QEMU reports corruption or consistency-check errors. The image is not selectable for optimization.
- **Review:** the available checks report backing-chain, snapshot, or cluster-leak anomalies. Optimization is blocked pending review.
- **Partial:** one or more diagnostic checks could not be completed. The result is incomplete and must not be interpreted as a clean bill of health.
- **No issue reported:** the available checks did not report a known anomaly. This is not proof that the image is fault-free or safe to modify.

Missing metadata is not treated as zero, and unavailable checks are not treated as successful checks.

## Preconditions for optimization

The application restricts in-place optimization to supported formats and image states. Images with backing files, internal snapshots, critical integrity findings, review warnings, or an unsuccessful QCOW2 consistency check are not eligible.

The user must explicitly confirm that the virtual machine is shut down. In addition, the optimizer refuses symbolic links and files with multiple hard links, scans visible `/proc/<pid>/fd` entries for open handles to the same device/inode, and obtains an exclusive Linux OFD byte-range lock over the complete image before backup and replacement. The lock is compatible with QEMU's Linux OFD locking behavior. If process inspection or lock acquisition fails, optimization is blocked. These checks reduce concurrency risks but cannot detect every running VM, inaccessible process, mount, external writer, remote host, or storage system that does not provide the expected locking semantics. The user remains responsible for ensuring that no external access conflicts with replacement.

## Temporary output and verification

Optimization does not convert directly over the source image.

1. A private temporary working directory is created.
2. QEMU converts the source into a temporary image in the same format using the supported compression mode.
3. The application checks the output format, virtual capacity, and compression configuration.
4. `qemu-img compare` verifies guest-visible content against the source.
5. QCOW2 output receives a non-repairing consistency check.
6. Persistent QCOW2 bitmap metadata is requested during conversion and checked against the source when present.
7. The source is rechecked for unexpected changes before installation.
8. Source ownership, permission bits, POSIX ACLs, and extended attributes (including SELinux labels when exposed as xattrs) are copied to the verified output before replacement. Metadata-copy failures block installation.

If conversion or verification fails, the source is not replaced.

## Backup and recovery

The option to retain the original image as a backup is enabled by default.

- The backup is a full independent copy of the source image, verified byte-for-byte against the source before it is accepted.
- Ownership, permissions, POSIX ACLs, and extended attributes are preserved on the backup; failures block the operation.
- The first backup uses the `.bak` suffix. Existing backup names are never overwritten; numbered suffixes are used for subsequent copies.
- A full backup requires additional free space approximately equal to the current source file size.
- If backup retention is disabled, the original is staged temporarily for rollback and removed only after the verified output is installed.
- If installation fails, the application attempts to restore the original image.

A backup should not be considered a substitute for an independent backup strategy. Users should ensure that the backup destination is on reliable storage and that sufficient free space is available.

## Important limitations

- The application cannot guarantee that an image is inactive. The user is responsible for shutting down the VM and stopping other writers.
- QEMU consistency checks do not prove that every guest filesystem or application inside the VM is healthy.
- `qemu-img compare` verifies guest-visible disk content; it does not validate guest operating-system behavior or external dependencies.
- Compression estimates are sampled predictions, not guaranteed results.
- Allocation-map byte counts describe guest-visible ranges and must not be presented as host filesystem allocation or guaranteed recoverable space.
- QCOW/QCOW2 compressed clusters are read-only. A later guest write to a compressed cluster may cause it to be rewritten uncompressed.
- The application does not repair images, edit snapshots, merge backing chains, or perform format migration.

For important virtual machines, maintain a separate backup and verify recovery procedures before optimizing the only copy.
