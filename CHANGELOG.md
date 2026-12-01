# Changelog

All notable project changes are documented here.

This version sequence is reset at **0.1.0**, which records the current repository baseline. Earlier experimental version numbers are outside this sequence. This entry documents the baseline; it does not by itself mean that a Git tag or public release has been published.

## 0.1.0 — Project baseline

- Established the independent per-user D-Bus worker architecture.
- Added GNOME Boxes machine discovery through the session libvirt connection.
- Added persistent SQLite job and event records, worker heartbeat, and recovery diagnostics.
- Added the Overview, Machines, Jobs, and Logs interface.
- Added local build-number display for development builds.
- Image optimization execution is not yet connected to the current worker workflow.

## Unreleased — 0.2.0 development

The 0.2.0 milestone is refocused on interface design and refinement, leveraging existing D-Bus and persistent functionality rather than creating a disconnected mock UI.

- Target approximately 90% design maturity for the application interface.
- Polish and optimize existing pages, navigation, visual system, and interaction patterns.
- Make effective use of existing worker, inventory, jobs, events, and diagnostic capabilities.
- Correct and validate architectural issues when required.
- Identify and prioritize functionality for subsequent milestones.

This development entry is not a release and does not authorize or imply an image-compression workflow.
