# Conchy UI gallery

[Conchy Shell](../../README.md) · [Gallery](src/story.rs) · [Showcase](src/showcase.rs)

Open a regular GPUI window to check the desktop components without starting a shell daemon. Run either command from the workspace root.

```sh
cargo run -p story --bin story     # gallery: one component per page
cargo run -p story --bin showcase  # showcase: everything on one page
```

**`story`** isolates one component at a time with every variant laid out, and
a sidebar to move between them. Use it when working *on* a component.

**`showcase`** puts them all on one page, wired to real state — you can click
the checkboxes, drag the sliders, open the modal. Use it when judging a
palette: contrast collisions between neighbouring components only show up
when they're actually neighbours.

Both carry the same Base16 scheme picker (`crates/story/src/schemes.rs`),
deliberately including a light and a low-contrast palette. Deriving ~50 theme
tokens from 16 colors is only worth anything if the derivation holds on
palettes it wasn't tuned against.

Not part of the shell binary — the workspace sets
`default-members = ["crates/app"]`, so a plain `cargo build` skips it.
