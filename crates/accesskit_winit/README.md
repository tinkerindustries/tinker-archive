# accesskit_winit, changed

This is [accesskit_winit](https://github.com/AccessKit/accesskit/tree/main/adapters/winit) 0.34.3, which is under the
Apache License 2.0 ([`LICENSE-APACHE`](LICENSE-APACHE)). The workspace's `Cargo.toml` puts it in the place of the
published crate, for Slint as well.

Slint has no roles for a heading, a dialog or an item of a tree, and it builds the accessibility tree out of the app's
reach. Everything it builds passes through this crate.

What is different from the published crate:

- `revise_updates` sets a function that every update of the tree goes through before the system sees it. The app's is
  in [`spoken.rs`](../gui/src/spoken.rs).
- Android, iOS, tokio and raw-window-handle 0.5 are left out.

To move to a new version, copy its `src` and make the same two changes. When Slint has these roles, delete this crate
and the `[patch.crates-io]` entry.
