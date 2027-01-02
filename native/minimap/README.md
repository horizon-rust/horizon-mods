# Minimap

Horizon's official Minimap: a map of the terrain around you in a corner, in map colours, square or round, north up or
turning with you. Underground, under a roof or in the Nether it shows the floor around you and cuts the walls.

## Install

In the Horizon launcher: **Mods**, find Minimap, **Install**. It is a WebAssembly mod, so nothing is built on your
computer.

## Settings

**Options > Mods > Minimap > Config:** corner, size (64, 96 or 128), shape, zoom (0.5 to 4 blocks per pixel), turn
with the player, coordinates under the map, and outline (Black, Stone or Bamboo). Kept in
`horizon-mods/.horizon-mod-data/minimap/`, in the files earlier versions used.

## Build

With [`cargo horizon-mod`](https://github.com/horizon-rust/horizon/tree/main/docs/modding):

```sh
cargo test
cargo horizon-mod build --wasm   # target/horizon-mod/minimap.hmod
cargo horizon-mod check
```

## Licence

MIT, see [LICENSE](LICENSE).
