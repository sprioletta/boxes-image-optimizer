# Contributing

## Quality bar
- Format with rustfmt.
- Keep Clippy warning-free.
- Add tests for logic and safety-related behavior.
- Avoid unsafe Rust. Any exception must be justified and documented.
- Do not implement destructive operations without documented safety review.

## Changes
Prefer small, focused commits. Document module contracts and user-visible behavior. Do not report operations as successful unless they have actually succeeded.
