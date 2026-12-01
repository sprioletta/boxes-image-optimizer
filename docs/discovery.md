# GNOME Boxes discovery and machine inventory

This guide describes the discovery workflow implemented by the 0.1.0 worker. It replaces the earlier direct image-folder scanning guide, which described the previous application architecture.

## Discovery source

The worker connects to the per-user libvirt session used by GNOME Boxes:

```text
qemu+unix:///session
```

Discovery is scoped to that connection. It does not scan arbitrary filesystem paths, all system-wide libvirt connections, custom storage pools, or every VM that may exist on the host.

The provider obtains domain snapshots and passes domain XML to the discovery layer. The XML parser is deliberately separated from the libvirt connection so that provenance and disk-classification rules can be tested against snapshots.

## GNOME Boxes provenance

The discovery parser recognizes the current GNOME Boxes custom-metadata namespace:

```text
https://wiki.gnome.org/Apps/Boxes
```

It also recognizes the legacy namespace:

```text
http://live.gnome.org/Boxes/
```

Machines with recognized Boxes metadata are represented with verified Boxes provenance. Missing or unrecognized metadata remains unverified; a machine is not treated as a GNOME Boxes machine merely because its name, disk path, or file extension looks familiar.

## Machine and disk inventory

The inventory records machine identity, name, active state, persistence information when available, provenance, and attached disk declarations.

Disk declarations preserve information such as attachment identity, target, source type, device type, driver format, source path, read-only state, and whether the disk meets the conservative declared-candidate rules.

A disk is marked as a declared QCOW2 candidate only when the parsed metadata establishes the supported combination of:

- Verified GNOME Boxes provenance.
- A disk device rather than removable media.
- File-backed storage.
- QCOW2 driver format.
- A non-empty absolute file source path.
- Writable attachment.
- An inactive machine.

The exact parser and classification rules live in `src/core/boxes_discovery.rs`; provider access and snapshot collection live in `src/core/libvirt_provider.rs`; inventory mapping lives in `src/core/machine_inventory.rs`.

**Declared candidate is not optimization authorization.** It means only that the disk declaration meets the inventory's current classification rules. It does not prove that no external process is using the file, validate all file contents, or authorize a modifying operation.

## Refresh lifecycle

The worker performs an initial inventory refresh and then refreshes periodically. The current interval is 30 seconds. The D-Bus `Refresh` method queues a refresh and returns immediately; the updated result is read from `GetSnapshot` after the background refresh completes.

The UI displays the worker's cached snapshot rather than performing libvirt discovery on the GTK main thread. The snapshot includes the connection URI, machines, discovery issues, refresh timestamp, worker status, and any last error.

## Discovery issues and uncertainty

Provider and parser issues are retained in the inventory so the UI can explain incomplete discovery. Missing metadata is not silently converted into trusted provenance or a successful candidate classification.

The inventory is a snapshot of one libvirt connection at a point in time. Machine state, disk attachment, and external file usage can change after the snapshot is collected.

## Scope not covered by this workflow

The current worker discovery path does not:

- Scan the former native or Flatpak image directories directly.
- Search arbitrary folders or system-wide storage.
- Discover every libvirt connection on the host.
- Inspect guest filesystems.
- Run QCOW2 consistency checks or allocation-map analysis as part of the machine inventory.
- Estimate compression or modify disk images.

Earlier image discovery and optimization modules remain in the repository but are not the discovery workflow used by the 0.1.0 Machines page.
