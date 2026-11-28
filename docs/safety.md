# Safety model

1. Scanning and metadata inspection are read-only.
2. Treat image paths, metadata, and command output as untrusted input.
3. QEMU inspection uses `qemu-img info --output=json` to read format and optional metadata; it does not convert or write to images.
4. Optional QEMU metadata may be absent or format-specific. Never treat missing fields as zero or as proof of a healthy image.
5. Discovery inspects regular files regardless of filename extension and does not follow symbolic links.
6. Raw images have no reliable identifying signature; extensionless files reported as raw are not automatically classified as disk images.
7. Do not infer that an image is inactive solely from its filename or location.
8. If activity cannot be reliably determined, classify the image as unsafe to modify.
9. Never alter an original image during the initial optimization workflow.
10. Generate a separate candidate, validate it, and report verification results.
11. Replacement requires an explicit future design, backup/recovery checks, and user confirmation.
12. Errors and incomplete checks must remain visible.

These are design constraints. Discovery and QEMU metadata inspection are read-only. VM activity checks and optimization safeguards are not yet implemented.
