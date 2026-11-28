# Roadmap

## Phase 0 — foundation
- [x] Establish repository and architecture baseline
- [x] Compile-ready application skeleton and CI
- [x] Documentation and safety constraints

## Phase 1 — GNOME application shell
- [x] Adwaita navigation and page structure
- [x] Dashboard and explicit empty states
- [ ] Keyboard/accessibility and responsive layout

## Phase 2 — discovery
- [x] Read-only filesystem discovery engine
- [x] Initial extension-based candidate classification
- [x] Unit tests for formats, recursion, and missing roots
- [x] Discover existing native and Flatpak GNOME Boxes image folders
- [x] Explicit asynchronous scan action from Dashboard and Images pages
- [x] Display discovered paths, extension-derived formats, file sizes, totals, and filesystem issues
- [ ] User-configured locations and additional libvirt storage pools
- [ ] File signature and QEMU metadata verification
- [ ] More complete UI treatment for inaccessible paths and scan cancellation

## Phase 3 — analysis
- Storage and virtual-capacity reporting
- Read-only image inspection
- Conservative savings estimation

## Phase 4 — optimization
- Candidate output generation
- Validation and reporting
- Recovery-oriented workflow

## Phase 5 — polish
- Tasks, history, preferences, notifications, localization

## Phase 6 — packaging
- CI/release pipeline, Flatpak, documentation, releases
