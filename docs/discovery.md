# Discovery engine

The discovery module is a UI-independent, read-only filesystem enumerator.

## Current behavior

- Recursively examines caller-provided roots up to a caller-provided depth.
- Recognizes candidate extensions: qcow, qcow2, img, raw, vdi, vmdk, vhd, and vhdx.
- Records path, extension-derived format, and file length reported by filesystem metadata.
- Skips symbolic links.
- Returns filesystem problems as non-fatal issues rather than aborting the whole scan.
- Sorts results for deterministic presentation.

## GNOME Boxes integration

The application offers an explicit **Analyze images** action from the Dashboard and Images pages. It scans these existing per-user locations only:

- `~/.local/share/gnome-boxes/images` for the native package.
- `~/.var/app/org.gnome.Boxes/data/gnome-boxes/images` for the Flatpak package.

Folders that do not exist are ignored. The scan runs on the GIO blocking-I/O thread pool so the GTK interface remains responsive. The interface displays candidate paths, extension-derived formats, file sizes, and non-fatal filesystem issues.

The application does not scan the entire home directory, invoke qemu-img, query libvirt, inspect VM activity, or modify files. Custom locations and additional libvirt storage pools are not included in this milestone.

## Important limitations

An extension is not proof of the underlying file format. The module does not parse image headers, call qemu-img, detect running virtual machines, or modify files. Those are separate milestones and must retain read-only behavior.
