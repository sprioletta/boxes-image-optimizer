# Safety model

1. Scanning and metadata inspection are read-only.
2. Treat image paths, metadata, and command output as untrusted input.
3. Discovery classifies candidates by extension only; it does not prove that a file is a valid disk image.
4. Discovery does not follow symbolic links and never writes to candidate files.
5. Do not infer that an image is inactive solely from its filename or location.
6. If activity cannot be reliably determined, classify the image as unsafe to modify.
7. Never alter an original image during the initial optimization workflow.
8. Generate a separate candidate, validate it, and report verification results.
9. Replacement requires an explicit future design, backup/recovery checks, and user confirmation.
10. Errors and incomplete checks must remain visible.

These are design constraints. Discovery is implemented as read-only enumeration; VM activity checks, image-format verification, and optimization safeguards are not yet implemented.
