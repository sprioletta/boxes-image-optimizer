# Boxes Image Optimizer

Boxes Image Optimizer is a native GNOME desktop application for inspecting and optimizing virtual disk images used by GNOME Boxes and QEMU. It combines an image inventory populated at startup and refreshed on demand, read-only diagnostics, sampled compression estimates, and a verified in-place optimization workflow.

The interface is built with GTK 4 and libadwaita. QEMU tools provide image-format detection, metadata inspection, consistency checks, allocation maps, conversion, and content verification.

## Capabilities

### Image inventory

- Automatically scans the standard per-user image directories used by native and Flatpak installations of GNOME Boxes when the application starts.
- Refreshes the inventory on request.
- Identifies supported image formats from QEMU metadata rather than relying only on filename extensions.
- Displays image location, detected format, file size, virtual capacity, and QEMU-reported allocated size when available.
- Supports searching by filename, folder path, and detected format.
- Does not follow symbolic links or scan the entire home directory.

### Image diagnostics

- Provides a concise image-health assessment based on the diagnostic information available.
- Runs non-repairing QCOW2 consistency checks.
- Inspects QCOW2 allocation maps, backing-file chains, and internal snapshot metadata.
- Groups repeated QEMU diagnostics to keep the detail view readable.
- Keeps advanced metadata in expandable sections so the inventory remains focused on the information needed for everyday decisions.

### Compression assessment

- Reports compression capabilities for the image's existing format.
- Estimates final file size and potential reduction using a bounded sample of guest data.
- Uses zlib/DEFLATE for the primary estimate and Zstandard when supported by the detected format and compatibility settings.
- Shares estimates between the Dashboard and selected-image view, reuses cached results while the file metadata remains unchanged, and processes one estimate at a time.

Estimates are analytical guidance, not a guarantee. Sampling cannot represent every region of an image, and the final result also depends on image metadata, sparse regions, and conversion behavior.

### Verified image optimization

- Optimizes supported QCOW, QCOW2, and VMDK streamOptimized images in their existing format.
- Creates a temporary output instead of converting directly over the source.
- Verifies the output format and virtual capacity, compares guest-visible content, and checks QCOW2 consistency before installation.
- Preserves persistent QCOW2 bitmaps when present and verifies their metadata.
- Keeps an independent `.bak` backup by default, configurable in application Preferences. Existing backup names are preserved; subsequent backups use `.bak.1`, `.bak.2`, and so on.
- Replaces the selected image only after successful verification and attempts rollback if installation fails.
- Refuses symbolic links and hard-linked images, checks visible process handles, and obtains an exclusive QEMU-compatible file lock before backup and replacement.
- Preserves source ownership, permissions, POSIX ACLs, and extended attributes on the optimized image and retained backup.
- Reports the measured file-size change and the optimization method used.

Optimization is a modifying operation. The virtual machine must be shut down, and no other process may be writing to the image. The application cannot reliably detect every active VM or external writer.

## Supported image formats

| Format | Inspection | Compression estimate | In-place optimization |
|---|---:|---:|---:|
| QCOW | Yes | zlib/DEFLATE | Yes |
| QCOW2 | Yes | zlib/DEFLATE; Zstandard when compatible | Yes, zlib/DEFLATE |
| VMDK | Yes | Conditional on streamOptimized support | Yes, streamOptimized only |
| RAW | Yes, with an explicit `.img` or `.raw` extension | No native compressed output | No |
| VDI | Yes | No native compressed output | No |
| VHD | Yes | No native compressed output | No |
| VHDX | Yes | No native compressed output | No |

QEMU may recognize additional formats that the application does not currently manage.

## Storage locations

The automatic inventory checks only these standard GNOME Boxes locations:

- Native installation: `~/.local/share/gnome-boxes/images`
- Flatpak installation: `~/.var/app/org.gnome.Boxes/data/gnome-boxes/images`

Directories that do not exist are ignored. Custom folders, additional libvirt storage pools, and system-wide locations are not scanned.

## Installation

### Fedora RPM

Download the `boxes-image-optimizer-0.3.4-1.x86_64.rpm` package from the project's [GitHub Releases](https://github.com/sprioletta/boxes-image-optimizer/releases), then install it with DNF:

```bash
sudo dnf install ./boxes-image-optimizer-0.3.2-1.x86_64.rpm
```

DNF resolves the required runtime dependencies. The RPM requires `qemu-img`; on Fedora, that package also provides `qemu-io`. Zstandard support is optional and can be installed separately:

```bash
sudo dnf install zstd
```

### Build from source

The application is written in Rust and requires a Rust toolchain compatible with the edition and minimum version declared in `Cargo.toml`. On Fedora, install the build dependencies:

```bash
sudo dnf install gtk4-devel libadwaita-devel qemu-img gzip
```

## Build and run

```bash
git clone https://github.com/sprioletta/boxes-image-optimizer.git
cd boxes-image-optimizer
cargo build --release
cargo run --release
```

## Typical workflow

1. Open Boxes Image Optimizer. The Dashboard and image inventory are populated automatically from the standard GNOME Boxes locations.
2. Select an image in **Images** to review its health assessment, capacity, diagnostics, and compression estimate.
3. Review any warnings, incomplete checks, backing files, or internal snapshots before considering optimization.
4. Shut down the virtual machine and make sure no other process is using the image.
5. In **Preferences**, choose whether to keep a separate backup of the original image. Keeping the backup is recommended.
6. In the selected-image details, activate the **Optimize image** button and confirm that the virtual machine is shut down.
7. Wait for conversion and verification to finish. Review the final image size and measured space change.
8. Refresh the inventory to read the updated metadata and diagnostics.

## Safety and operational limits

- Discovery, metadata inspection, consistency checks, and compression estimates are read-only.
- Optimization is explicit and requires a separate confirmation that the VM is shut down.
- The application does not automatically detect all active VMs or external writers.
- Images with backing files, internal snapshots, critical integrity findings, or unresolved warnings are not eligible for in-place optimization.
- A retained backup is a full independent copy and requires additional free disk space.
- The application does not repair damaged images, modify backing chains, or manage internal snapshots.
- A successful comparison verifies guest-visible content; it does not guarantee that every external workflow or application-specific dependency is preserved.
- Compressed QCOW/QCOW2 clusters are read-only and may be rewritten uncompressed when a guest later modifies them.

Read the [Discovery and analysis guide](docs/discovery.md) and [Safety model](docs/safety.md) before optimizing important virtual machines.

## Development checks

```bash
cargo fmt -- --check
cargo build
cargo test
cargo clippy --all-targets --all-features -- -D warnings
```

Formatting, build, test, and Clippy checks are currently run locally during development. The GitHub Actions workflow is available for manual dispatch.

## Project documentation

- [Architecture](docs/architecture.md)
- [Discovery, diagnostics, and compression](docs/discovery.md)
- [Safety model](docs/safety.md)
- [User interface](docs/ui.md)
- [Product roadmap](docs/roadmap.md)

## License

MIT.
