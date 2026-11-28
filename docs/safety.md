# Safety model

1. Scanning and metadata inspection are read-only.
2. Treat image paths, metadata, and command output as untrusted input.
3. Do not infer that an image is inactive solely from its filename or location.
4. If activity cannot be reliably determined, classify the image as unsafe to modify.
5. Never alter an original image during the initial optimization workflow.
6. Generate a separate candidate, validate it, and report verification results.
7. Replacement requires an explicit future design, backup/recovery checks, and user confirmation.
8. Errors and incomplete checks must remain visible.

These are design constraints, not yet implemented operational guarantees.
