# Discovery engine

The discovery module is a UI-independent, read-only filesystem enumerator.

## Current behavior

- Recursively examines caller-provided roots up to a caller-provided depth.
- Recognizes candidate extensions: qcow, qcow2, img, raw, vdi, vmdk, vhd, and vhdx.
- Records path, extension-derived format, and file length reported by filesystem metadata.
- Skips symbolic links.
- Returns filesystem problems as non-fatal issues rather than aborting the whole scan.
- Sorts results for deterministic presentation.

## Important limitations

An extension is not proof of the underlying file format. The module does not parse image headers, call qemu-img, detect running virtual machines, or modify files. Those are separate milestones and must retain read-only behavior.
