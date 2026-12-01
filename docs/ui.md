# User interface

The 0.1.0 application is a GTK 4/libadwaita desktop client for the independent per-user worker. Its primary navigation contains four destinations: Overview, Machines, Jobs, and Logs.

The UI presents worker-owned state. It does not perform GNOME Boxes discovery or own persistent job and event storage.

## Overview

Overview provides a concise status view of:

- Worker readiness and heartbeat health.
- Machine inventory size and freshness.
- Verified GNOME Boxes machines and declared QCOW2 candidates.
- Discovery issues and inventory health.
- Job activity, including queued, completed, cancelled, failed, interrupted, and recovery-related counts.

Additional worker diagnostics are available from the information control on the Worker status card. Job-state detail is available from the Job activity information control.

## Machines

Machines displays the current inventory reported by the worker.

The page summarizes discovered machines and disk declarations, including verified provenance, machine state, attachment details, and declared-candidate status. Discovery issues are presented so incomplete or unverified results remain visible.

A declared QCOW2 candidate is an inventory classification only. The page does not offer an optimization action and does not imply that a candidate has passed file-level safety checks.

The refresh control requests a worker-side inventory refresh. The request is asynchronous; the UI reads the new snapshot after the worker completes it.

## Jobs

Jobs presents persisted job records and their current states. Selecting a job loads its transition history and related diagnostic details.

The page also presents the worker's read-only recovery assessment. Recovery information is intended to explain what evidence is available and what attention may be required.

The current 0.1.0 interface does not create, start, cancel, resume, or recover optimization jobs. Displayed lifecycle states and persistent records are part of the job-management foundation, not proof of a connected execution pipeline.

## Logs

Logs displays recent persisted worker events, including severity, component, event code, timestamp, and available structured context.

The worker bounds event-list responses to the most recent 200 records. The page provides a **Copy loaded events** action for the entries currently displayed. The database retains the persistent event history independently of the currently loaded UI list.

## Navigation and layout

The application uses a GNOME-style navigation sidebar and a responsive split view. The main destinations are:

- **Overview** — worker and inventory status.
- **Machines** — discovered GNOME Boxes machines and disk declarations.
- **Jobs** — persisted job state, transitions, and recovery diagnostics.
- **Logs** — recent worker event history.

Preferences and image-optimization controls are not part of the current 0.1.0 navigation.

## Application menu and About dialog

The main header bar provides the standard GNOME application menu:

- **Help** opens the project home page.
- **Documentation** opens the project documentation directory.
- **About** opens the native libadwaita About dialog.

The About dialog displays the application name and description, the package version
from Cargo metadata, developer name, MIT license, project website, and issue tracker.
The version is not duplicated in the UI source: it is read from
`CARGO_PKG_VERSION` at build time.

## Terminology

- Use **machine** for a libvirt domain represented in the GNOME Boxes inventory.
- Use **disk** for a disk attachment declared by a machine.
- Use **provenance** for the evidence that a domain was created by GNOME Boxes.
- Use **declared candidate** for a disk that meets the inventory classification rules; never use it as a synonym for safe or authorized.
- Use **job state** for the persisted lifecycle value; do not imply that a worker is actively executing that state unless execution is actually connected.
- Use **recovery assessment** for diagnostic evidence; it is not an automatic recovery action.
- Use **event** for a persisted worker record and **loaded events** for the bounded list currently displayed.
