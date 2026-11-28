# Safety model

1. Scanning and metadata inspection are read-only.
2. Treat image paths, metadata, and command output as untrusted input.
3. QEMU inspection uses `qemu-img info --output=json` and, for QCOW2, `qemu-img map --output=json` to read metadata and allocation state; neither command converts or writes to images.
4. Optional QEMU metadata, snapshot lists, and allocation-map fields may be absent or format-specific. Never treat missing fields as zero or as proof of a healthy image. Internal snapshot validation checks duplicate IDs, missing IDs/names, and nanosecond field ranges. Findings are warnings only; no snapshot or image-chain operation is performed. Backing-chain validation checks file existence, repeated paths, layer-reference consistency, reported format consistency, and available virtual-size metadata. Different virtual sizes are surfaced for review and are not automatically classified as corruption. Findings are warnings only; no missing file is recreated and no reference is changed.
5. Allocation-map classifications use QEMU's documented `data`, `zero`, `depth`, and optional `offset` fields. They describe guest-visible extents and backing-chain resolution, not host filesystem allocation. Unallocated extents are counted only when `data=false`, `zero=false`, `depth=0`, and `offset` is absent; missing fields are never inferred. The preallocated indicator counts `data=false` extents with a reported file offset; it is a review signal only, not a reclaimable-space or savings estimate.
6. Read-only queries can still observe inconsistent state if another process modifies an image during inspection. VM activity detection remains a prerequisite for any future modification workflow.
7. Discovery inspects regular files regardless of filename extension and does not follow symbolic links.
8. Raw images have no reliable identifying signature; extensionless files reported as raw are not automatically classified as disk images.
9. Do not infer that an image is inactive solely from its filename or location.
10. If activity cannot be reliably determined, classify the image as unsafe to modify.
11. Never alter an original image during the initial optimization workflow.
12. Generate a separate candidate, validate it, and report verification results.
13. Replacement requires an explicit future design, backup/recovery checks, and user confirmation.
14. Errors and incomplete checks must remain visible.

These are design constraints. Discovery and QEMU metadata inspection are read-only. VM activity checks and optimization safeguards are not yet implemented.
