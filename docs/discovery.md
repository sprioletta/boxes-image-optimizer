# Discovery engine

The discovery module is a UI-independent, read-only filesystem enumerator and QEMU format inspector.

## Current behavior

- Recursively examines caller-provided roots up to a caller-provided depth.
- Inspects regular files regardless of extension using `qemu-img info --output=json`.
- Recognizes QEMU-reported QCOW, QCOW2, RAW, VDI, VMDK, VPC/VHD, and VHDX formats.
- Detects extensionless and backup-named QCOW2 files.
- Requires an explicit `.img` or `.raw` extension for RAW classification because arbitrary files have no reliable RAW signature.
- Records path, verified format, and file length reported by filesystem metadata.
- Skips symbolic links.
- Returns filesystem and QEMU execution problems as non-fatal issues.
- Sorts results for deterministic presentation.

## GNOME Boxes integration

The application offers an explicit **Analyze images** action from the Dashboard and Images pages. It scans the existing standard per-user locations and any additional folders configured by the user on the Images page:

- `$XDG_DATA_HOME/gnome-boxes/images` for native installations, falling back to `~/.local/share/gnome-boxes/images`.
- `~/.var/app/org.gnome.Boxes/data/gnome-boxes/images` for Flatpak installations.

Custom folders are stored in `$XDG_CONFIG_HOME/boxes-image-optimizer/locations.txt`, falling back to `~/.config/boxes-image-optimizer/locations.txt`. Users can add or remove existing folders without changing the default locations. Missing configured folders are reported as scan issues rather than silently discarded.

Folders that do not exist are ignored. The scan runs on the GIO blocking-I/O thread pool so the GTK interface remains responsive. The interface displays candidate paths, QEMU-verified formats, file sizes, and non-fatal issues.

The application does not scan the entire home directory, query libvirt, inspect VM activity, or modify files. Additional libvirt storage pools are not discovered automatically; users may add their filesystem paths as custom folders.

## Important limitations

QEMU metadata inspection does not prove that an image is safe to modify or inactive. RAW files cannot be distinguished reliably from arbitrary files by content alone. VM activity checks and optimization safeguards remain separate milestones.
