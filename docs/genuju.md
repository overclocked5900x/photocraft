# GenUju's fork

This is ArtCraft's PhotoCraft with a small addition: beside GenUju it shows the person's own pictures and Elements on Home
and in the **Assets** panel, and **Save to GenUju** stores a picture back. It is built two ways:

- **On the site**: the web build, inside GenUju's page. `apps/photocraft-web/src/host.rs` talks to the page.
- **On a computer**: the desktop build with the `genuju` feature, which GenUju's desktop app installs.
  `apps/photocraft/src/genuju.rs` talks to that app. While GenUju isn't running, it is a normal PhotoCraft.

Without the feature, a desktop build is upstream's.

Kept small on purpose, so taking a new upstream version stays a short merge.

Our files:

- `crates/ui-egui/src/host_extras.rs`: Home's pictures, the panel, the save box. Knows nothing about either connection.
- `crates/ui-egui/src/host_control.rs`: what GenUju's AI asks for beside the control protocol: the picture, a file to open
  or to place as a layer. The desktop build takes it over its control port, which GenUju's app opens with a key of its own;
  the web build from the page.
- `crates/ui-egui/src/web_wheel.rs`, `apps/photocraft-web/src/host.rs`: the web half.
- `apps/photocraft/src/genuju.rs`: the desktop half. The messages and how they are framed are at its top.
- `docs/genuju.md`: this page.

Upstream's files call them on lines marked `// GenUju` (`grep -rn "GenUju" crates apps` lists them all).

What else the `genuju` feature changes: settings live in a folder of their own (`GenUju/PhotoCraft`), so it can sit
beside ArtCraft's PhotoCraft; it never updates itself (GenUju's app does that); and Windows lists its maker as GenUju.

The desktop connection: GenUju's app listens on this computer only (127.0.0.1) and writes the port and a random key to
`GenUju/editors.json` in the person's settings folder. A program without that key is refused.

Build with ArtCraft's UI fonts (`CRAFT_FONTS_DIR`, see `packaging/env.sh`), or the text falls back to another font.
