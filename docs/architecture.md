# Architecture

The project is organized around separation of concerns.

- **UI:** GTK4/libadwaita presentation and navigation.
- **Application:** lifecycle, actions, and orchestration.
- **Core:** domain types, discovery, analysis, optimization policy, safety, and history.
- **Services:** use-case orchestration, keeping the UI independent of implementation.
- **Infrastructure:** filesystem and QEMU integrations.

Domain logic should avoid GTK dependencies. External processes must be invoked with argument arrays (not shell interpolation), validated, and surfaced through structured errors. Discovery and inspection are read-only.

