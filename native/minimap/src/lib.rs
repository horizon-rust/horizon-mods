//! Horizon's official Minimap: a map of the terrain around you in a corner, in map colours, square
//! or round, north up or turning with you. Its settings keep the files of earlier versions
//! (`horizon-mods/.horizon-mod-data/minimap/`: `corner`, `size`, `shape`, `zoom`, `rotate`,
//! `show_coordinates`, `outline`).
pub mod map;

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use mod_api::{
    BlockFace, BlockState, ChunkDeltaCursor, ClientHost, ClientTickPostEvent, Corner, DrawContext,
    GuiTexturedVertex, Heightmap, Hooks, HostBlockStates, Identifier, LevelRef, LightLayer,
    Registrar, RegistrationContext, RenderGuiPostEvent, SettingSpec, SupportType,
};

use map::{TEXTURE, Tile, Tiles, VIEW, WALL};

/// The mod's id: its settings folder.
pub const ID: &str = "minimap";
/// The corners, sizes and outlines, as the settings order them.
const CORNERS: [(&str, Corner); 4] = [
    ("top_left", Corner::TopLeft),
    ("top_right", Corner::TopRight),
    ("bottom_left", Corner::BottomLeft),
    ("bottom_right", Corner::BottomRight),
];
const SHAPES: [&str; 2] = ["square", "round"];
const OUTLINES: [&str; 3] = ["black", "stone", "bamboo"];
/// Chunks read each tick, on the surface and under a roof.
const SURFACE_BUDGET: usize = 4;
const COVERED_BUDGET: usize = 2;
/// The farthest a column is followed down past blocks without a map colour.
const DEEPEST: i32 = 48;
/// A changed chunk is read again at most this often, in ticks.
const RESCAN: u32 = 20;

/// The settings the player picks on Minimap's page in Options > Mods.
pub fn settings() -> [SettingSpec; 7] {
    let options = |key: &str, values: &[&str]| -> Vec<String> {
        values
            .iter()
            .map(|v| format!("minimap.setting.{key}.{v}"))
            .collect()
    };
    [
        SettingSpec::choice(
            "corner",
            "minimap.setting.corner",
            options("corner", &CORNERS.map(|c| c.0)),
            1,
        ),
        SettingSpec::range("size", "minimap.setting.size", 64.0, 128.0, 32.0, 96.0),
        SettingSpec::choice(
            "shape",
            "minimap.setting.shape",
            options("shape", &SHAPES),
            0,
        ),
        SettingSpec::range("zoom", "minimap.setting.zoom", 0.5, 4.0, 0.5, 1.0)
            .tooltip("minimap.setting.zoom.tooltip"),
        SettingSpec::toggle("rotate", "minimap.setting.rotate", false),
        SettingSpec::toggle(
            "show_coordinates",
            "minimap.setting.show_coordinates",
            false,
        ),
        SettingSpec::choice(
            "outline",
            "minimap.setting.outline",
            options("outline", &OUTLINES),
            0,
        ),
    ]
}

/// Earlier versions kept a choice by its name, the game keeps its index: the index of `stored`
/// when it is one of `key`'s old names.
pub fn migrated(key: &str, stored: &str) -> Option<usize> {
    let names: &[&str] = match key {
        "corner" => &["top_left", "top_right", "bottom_left", "bottom_right"],
        "shape" => &SHAPES,
        "outline" => &OUTLINES,
        _ => return None,
    };
    names.iter().position(|n| *n == stored.trim())
}

/// The settings in effect.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Settings {
    corner: Corner,
    size: f32,
    round: bool,
    blocks_per_pixel: f64,
    rotate: bool,
    coordinates: bool,
    outline: u32,
}

fn read_settings(host: &dyn ClientHost) -> Settings {
    let choice = |key, default| host.setting_choice(key).unwrap_or(default);
    Settings {
        corner: CORNERS[(choice("corner", 1) as usize).min(3)].1,
        size: host.setting_f64("size").unwrap_or(96.0) as f32,
        round: choice("shape", 0) == 1,
        blocks_per_pixel: host.setting_f64("zoom").unwrap_or(1.0),
        rotate: host.setting_bool("rotate").unwrap_or(false),
        coordinates: host.setting_bool("show_coordinates").unwrap_or(false),
        outline: choice("outline", 0),
    }
}

/// What a block state shows on the map.
#[derive(Clone, Copy, Default)]
struct Look {
    color: u8,
    water: bool,
    lava: bool,
    sturdy_top: bool,
    air: bool,
}

#[derive(Default)]
struct Scan {
    level: Option<LevelRef>,
    cursor: Option<ChunkDeltaCursor>,
    /// The chunks this client holds.
    loaded: HashSet<(i32, i32)>,
    /// Each tile, with the height it was cut at (none for the surface) and when it was read.
    read: HashMap<(i32, i32), (Option<i32>, u32)>,
    dirty: HashSet<(i32, i32)>,
    tiles: Tiles,
    looks: HashMap<BlockState, Look>,
    colors: HashMap<u8, [u8; 4]>,
    /// Tiles changed since the texture was composed.
    changed: bool,
    ticks: u32,
    migrated: bool,
    frame: Option<(u32, bool, u32)>,
}

/// The terrain texture as the game holds it.
#[derive(Clone, Copy)]
struct Terrain {
    origin: [i64; 2],
    blocks_per_pixel: f64,
}

#[derive(Default)]
struct Minimap {
    // Neither is held across a host call that can fire another of this mod's hooks.
    scan: Mutex<Scan>,
    shown: Mutex<Option<Terrain>>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn texture(name: &str) -> Option<Identifier> {
    Identifier::parse(&format!("{ID}:{name}")).ok()
}

/// Creates `id`, or replaces its pixels.
fn upload(host: &mut dyn ClientHost, id: &Identifier, side: usize, rgba: &[u8]) -> bool {
    let side = side as u32;
    host.update_dynamic_texture(id, side, side, rgba).is_ok()
        || host.create_dynamic_texture(id, side, side, rgba).is_ok()
}

/// The local player's position and yaw.
fn player(host: &dyn ClientHost) -> Option<([f64; 3], f32)> {
    let entity = host.local_player()?.entity();
    let pos = entity.position(host)?;
    let [yaw, _] = entity.rotation(host)?;
    Some((pos, yaw))
}

impl Scan {
    fn look(
        &mut self,
        host: &dyn ClientHost,
        level: LevelRef,
        pos: [i32; 3],
        state: BlockState,
    ) -> Look {
        if let Some(look) = self.looks.get(&state) {
            return *look;
        }
        let name = host.block_state_string(state).unwrap_or_default();
        let id = name.split('[').next().unwrap_or("");
        let lava = id == "minecraft:lava";
        let water = matches!(
            id,
            "minecraft:water"
                | "minecraft:bubble_column"
                | "minecraft:kelp"
                | "minecraft:kelp_plant"
                | "minecraft:seagrass"
                | "minecraft:tall_seagrass"
        ) || name.contains("waterlogged=true");
        let look = Look {
            color: host.block_states().map_color(state).unwrap_or(0),
            water,
            lava,
            sturdy_top: (water || lava)
                && level.block_face_sturdy(host, pos, BlockFace::Up, SupportType::Full)
                    == Some(true),
            air: host.block_states().is_air(state).unwrap_or(true),
        };
        self.looks.insert(state, look);
        look
    }

    fn state_at(&mut self, host: &dyn ClientHost, level: LevelRef, pos: [i32; 3]) -> Option<Look> {
        let state = level.block_state(host, pos)?;
        Some(self.look(host, level, pos, state))
    }

    /// The first block with a map colour going down from `y`: its look and height.
    fn down(
        &mut self,
        host: &dyn ClientHost,
        level: LevelRef,
        x: i32,
        mut y: i32,
        z: i32,
    ) -> Option<(Look, i32)> {
        for _ in 0..DEEPEST {
            let look = self.state_at(host, level, [x, y, z])?;
            if look.color != 0 || look.water || look.lava {
                return Some((look, y));
            }
            y -= 1;
        }
        None
    }

    /// One column into `tile`: the fluid's colour over a fluid unless the block is sturdy on top,
    /// and the water's depth over `floor`.
    fn put(
        &mut self,
        host: &dyn ClientHost,
        level: LevelRef,
        tile: &mut Tile,
        i: usize,
        found: (Look, [i32; 3]),
        floor: Option<i32>,
    ) {
        let (look, [x, y, z]) = found;
        let fluid = look.water || look.lava;
        tile.color[i] = match () {
            () if fluid && !look.sturdy_top && look.lava => map::LAVA,
            () if fluid && !look.sturdy_top => map::WATER,
            () => look.color,
        };
        tile.height[i] = y as i16;
        if look.water {
            let floor = floor.unwrap_or_else(|| {
                let mut below = y - 1;
                while below > y - DEEPEST
                    && self
                        .state_at(host, level, [x, below, z])
                        .is_some_and(|l| l.water)
                {
                    below -= 1;
                }
                below + 1
            });
            tile.depth[i] = (y + 1 - floor).clamp(1, 255) as u8;
        }
    }

    /// Reads one chunk's columns from the surface.
    fn surface_tile(
        &mut self,
        host: &dyn ClientHost,
        level: LevelRef,
        chunk: (i32, i32),
    ) -> Option<Tile> {
        let columns: Vec<(i32, i32)> = (0..256)
            .map(|i| (chunk.0 * 16 + i % 16, chunk.1 * 16 + i / 16))
            .collect();
        let surface = host
            .client_surface_columns(&columns, Heightmap::WorldSurface)
            .ok()?;
        let floors = host
            .client_surface_heights(&columns, Heightmap::OceanFloor)
            .ok()?;
        let mut tile = Tile::default();
        for (i, (column, floor)) in surface.into_iter().zip(floors).enumerate() {
            let column = column?;
            let (x, z) = columns[i];
            let y = column.height - 1;
            let look = self.look(host, level, [x, y, z], column.block);
            let found = if look.color != 0 || look.water || look.lava {
                Some((look, y))
            } else {
                self.down(host, level, x, y - 1, z)
            };
            if let Some((look, y)) = found {
                self.put(host, level, &mut tile, i, (look, [x, y, z]), floor);
            }
        }
        Some(tile)
    }

    /// Reads one chunk's columns under `head`: the floor, and walls cut at it.
    fn covered_tile(
        &mut self,
        host: &dyn ClientHost,
        level: LevelRef,
        chunk: (i32, i32),
        head: i32,
    ) -> Option<Tile> {
        let mut tile = Tile::default();
        for i in 0..256 {
            let (x, z) = (
                chunk.0 * 16 + (i % 16) as i32,
                chunk.1 * 16 + (i / 16) as i32,
            );
            let at = self.state_at(host, level, [x, head, z])?;
            if !at.air && at.color != 0 && !at.water && !at.lava {
                tile.color[i] = at.color | WALL;
                tile.height[i] = head as i16;
            } else if let Some((look, y)) = self.down(host, level, x, head, z) {
                self.put(host, level, &mut tile, i, (look, [x, y, z]), None);
            }
        }
        Some(tile)
    }

    /// Follows what the client holds; forgets everything with the level.
    fn follow(&mut self, host: &mut dyn ClientHost, level: LevelRef) {
        if self.level != Some(level) {
            self.forget();
            self.level = Some(level);
        }
        let Some(deltas) = host.level_chunk_deltas(level, self.cursor.take()) else {
            return;
        };
        if deltas.full {
            self.forget();
            self.level = Some(level);
        }
        self.cursor = Some(deltas.cursor);
        for change in deltas.changes {
            let chunk = (change.pos[0], change.pos[1]);
            if change.loaded {
                self.loaded.insert(chunk);
                self.dirty.insert(chunk);
            } else {
                self.loaded.remove(&chunk);
                self.read.remove(&chunk);
                self.changed |= self.tiles.remove(&chunk).is_some();
            }
        }
    }

    fn forget(&mut self) {
        self.level = None;
        self.cursor = None;
        self.loaded.clear();
        self.read.clear();
        self.dirty.clear();
        self.tiles.clear();
        self.changed = true;
    }

    /// Reads the nearest chunks that are new, changed or cut at another height.
    fn read_chunks(
        &mut self,
        host: &dyn ClientHost,
        level: LevelRef,
        centre: (i32, i32),
        radius: i32,
        head: Option<i32>,
    ) {
        let budget = if head.is_some() {
            COVERED_BUDGET
        } else {
            SURFACE_BUDGET
        };
        let ticks = self.ticks;
        let stale: Vec<(i32, i32)> = map::nearest_first(centre, radius)
            .filter(|c| self.loaded.contains(c))
            .filter(|c| match self.read.get(c) {
                None => true,
                Some((cut, when)) => {
                    *cut != head || (self.dirty.contains(c) && ticks.wrapping_sub(*when) >= RESCAN)
                }
            })
            .take(budget)
            .collect();
        for chunk in stale {
            let tile = match head {
                None => self.surface_tile(host, level, chunk),
                Some(head) => self.covered_tile(host, level, chunk, head),
            };
            self.read.insert(chunk, (head, ticks));
            self.dirty.remove(&chunk);
            if let Some(tile) = tile
                && self.tiles.get(&chunk) != Some(&tile)
            {
                self.tiles.insert(chunk, tile);
                self.changed = true;
            }
        }
    }
}

impl Minimap {
    fn tick(&self, host: &mut dyn ClientHost, scan: &mut Scan) {
        scan.ticks = scan.ticks.wrapping_add(1);
        if !scan.migrated {
            scan.migrated = true;
            for key in ["corner", "shape", "outline"] {
                if let Some(i) = host.setting(ID, key).and_then(|v| migrated(key, &v)) {
                    host.set_setting(ID, key, &i.to_string());
                }
            }
        }
        let level = host.client_session().client_level();
        let (Some(level), Some((pos, _)), true) = (level, player(host), host.on(ID)) else {
            scan.forget();
            *lock(&self.shown) = None;
            return;
        };
        let settings = read_settings(host);
        let frame = (settings.outline, settings.round, settings.size as u32);
        if scan.frame != Some(frame) {
            let (side, image) = map::frame(settings.outline, settings.round, settings.size);
            if let Some(id) = texture("frame")
                && upload(host, &id, side, &image)
            {
                scan.frame = Some(frame);
            }
        }
        scan.follow(host, level);
        let bpp = settings.blocks_per_pixel;
        let [bx, by, bz] = [pos[0], pos[1] + 1.62, pos[2]].map(|v| v.floor() as i32);
        // Underground, under a roof or in the Nether: the floor around the player.
        let covered = level.dimension_type(host).is_some_and(|d| d.has_ceiling)
            || level.brightness(host, LightLayer::Sky, [bx, by, bz]) == Some(0);
        // The chunks the view can reach (its corners when it turns).
        let reach = VIEW as f64 / 2.0 * bpp * std::f64::consts::SQRT_2;
        let radius = ((reach / 16.0).ceil() as i32 + 1).min(32);
        let centre = (bx >> 4, bz >> 4);
        let near = |k: &(i32, i32)| {
            (k.0 - centre.0).abs() <= radius + 2 && (k.1 - centre.1).abs() <= radius + 2
        };
        scan.tiles.retain(|k, _| near(k));
        scan.read.retain(|k, _| near(k));
        scan.read_chunks(host, level, centre, radius, covered.then_some(by));

        let at = [pos[0] / bpp, pos[2] / bpp];
        let shown = *lock(&self.shown);
        let moved = shown.is_none_or(|t| {
            t.blocks_per_pixel != bpp
                || (0..2).any(|i| {
                    (at[i] - (t.origin[i] as f64 + TEXTURE as f64 / 2.0)).abs() > map::SLACK
                })
        });
        if !moved && !(scan.changed && scan.ticks % 4 == 0) {
            return;
        }
        scan.changed = false;
        let origin = at.map(|v| v.floor() as i64 - TEXTURE as i64 / 2);
        let colors = &mut scan.colors;
        let image = map::compose(&scan.tiles, origin, bpp, |packed| {
            *colors.entry(packed).or_insert_with(|| {
                host.block_states()
                    .map_color_rgba(packed)
                    .unwrap_or_default()
            })
        });
        if let Some(id) = texture("map")
            && upload(host, &id, TEXTURE, &image)
        {
            *lock(&self.shown) = Some(Terrain {
                origin,
                blocks_per_pixel: bpp,
            });
        }
    }
}

/// The terrain, cut to the map's shape and turned.
fn draw_terrain(
    draw: &mut dyn DrawContext,
    rect: [f32; 4],
    round: bool,
    centre: [f64; 2],
    turn: Option<f32>,
) {
    let [x, y, size, _] = rect;
    let (cx, cy, half) = (x + size / 2.0, y + size / 2.0, size / 2.0);
    let scale = VIEW as f64 / f64::from(size);
    let vertex = |dx: f32, dy: f32| {
        let uv = map::texel(centre, turn, f64::from(dx) * scale, f64::from(dy) * scale);
        GuiTexturedVertex::new([cx + dx, cy + dy], uv, 0xFFFF_FFFF)
    };
    let triangles: Vec<[GuiTexturedVertex; 3]> = if round {
        const SEGMENTS: usize = 64;
        let rim = |i: usize| {
            let (s, c) = (i as f32 / SEGMENTS as f32 * std::f32::consts::TAU).sin_cos();
            vertex(c * half, s * half)
        };
        (0..SEGMENTS)
            .map(|i| [vertex(0.0, 0.0), rim(i), rim(i + 1)])
            .collect()
    } else {
        let [a, b, c, d] = [
            vertex(-half, -half),
            vertex(half, -half),
            vertex(half, half),
            vertex(-half, half),
        ];
        vec![[a, b, c], [a, c, d]]
    };
    draw.sprite_triangles("minimap:map", &triangles);
}

/// The map item's player arrow, `degrees` clockwise from up.
fn draw_arrow(draw: &mut dyn DrawContext, [cx, cy]: [f32; 2], degrees: f32) {
    // The decoration's arrow points down its texture, so up on screen is half a turn.
    let (s, c) = (degrees + 180.0).to_radians().sin_cos();
    let p = |dx: f32, dy: f32| [cx + dx * c - dy * s, cy + dx * s + dy * c];
    draw.sprite_quad(
        "map/decorations/player",
        [p(-4.0, 4.0), p(4.0, 4.0), p(4.0, -4.0), p(-4.0, -4.0)],
        [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
        None,
    );
}

#[mod_api::horizon_mod]
impl Hooks for Minimap {
    fn register(&self, r: &mut dyn Registrar, _: &RegistrationContext) {
        for setting in settings() {
            // Only a malformed spec is refused, and the tests check every spec.
            let _ = r.register_setting(setting);
        }
    }

    fn client_tick_post(&self, host: &mut dyn ClientHost, _: &mut ClientTickPostEvent) {
        // Taken out, so no lock is held while the game is called.
        let mut scan = std::mem::take(&mut *lock(&self.scan));
        self.tick(host, &mut scan);
        *lock(&self.scan) = scan;
    }

    fn render_gui_post(&self, host: &dyn ClientHost, event: &mut RenderGuiPostEvent<'_>) {
        let Some(terrain) = *lock(&self.shown) else {
            return;
        };
        if !host.on(ID) {
            return;
        }
        let settings = read_settings(host);
        if !host.native_corner_shown(settings.corner) {
            return;
        }
        let Some((pos, yaw)) = player(host) else {
            return;
        };
        let size = settings.size;
        let strip = if settings.coordinates { 9.0 } else { 0.0 };
        let (x, y) = event.corners.place(settings.corner, size, size + strip);
        let draw = &mut *event.draw;
        let turn = settings.rotate.then_some(yaw);
        let centre = [
            pos[0] / terrain.blocks_per_pixel - terrain.origin[0] as f64,
            pos[2] / terrain.blocks_per_pixel - terrain.origin[1] as f64,
        ];
        draw_terrain(draw, [x, y, size, size], settings.round, centre, turn);
        let frame = match settings.outline {
            0 => VIEW as f32,
            _ => (size * 2.0).round(),
        };
        draw.sprite(
            "minimap:frame",
            [0.0, 0.0, frame, frame],
            [x, y, size, size],
            None,
        );
        let middle = [x + size / 2.0, y + size / 2.0];
        draw_arrow(
            draw,
            middle,
            if settings.rotate { 0.0 } else { 180.0 + yaw },
        );
        if let Some(yaw) = turn {
            let [nx, ny] = map::north(yaw);
            let reach = size / 2.0 - 6.0;
            let width = draw.text_width("N");
            let at = [
                (middle[0] + nx * reach - width / 2.0).round(),
                (middle[1] + ny * reach - 4.0).round(),
            ];
            draw.text("N", at, 0xFFFF_FFFF, true);
        }
        if settings.coordinates {
            let text = coordinates(pos);
            let width = draw.text_width(&text) * 0.5;
            let at = [(x + (size - width) / 2.0).round(), y + size + 2.0];
            draw.text_scaled(&text, at, 0xFFFF_FFFF, true, 0.5);
        }
    }
}

/// The block the player stands in: `12 70 -4`.
fn coordinates(pos: [f64; 3]) -> String {
    let [x, y, z] = pos.map(|v| v.floor() as i64);
    format!("{x} {y} {z}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_setting_is_one_the_game_takes() {
        for setting in settings() {
            assert_eq!(setting.check(), Ok(()), "{}", setting.key);
        }
    }

    #[test]
    fn reads_the_files_earlier_versions_wrote() {
        use mod_api::SettingValue::{Choice, Range, Toggle};
        let [corner, size, shape, zoom, rotate, coordinates, outline] = settings();
        for (spec, key, old, index) in [
            (&corner, "corner", "top_left", 0),
            (&corner, "corner", "bottom_right\n", 3),
            (&shape, "shape", "round", 1),
            (&outline, "outline", "bamboo", 2),
        ] {
            let new = migrated(key, old).unwrap().to_string();
            assert_eq!(spec.read(Some(&new)), Choice(index));
            // Once rewritten, it stays.
            assert_eq!(migrated(key, &new), None);
        }
        assert_eq!(size.read(Some("64")), Range(64.0));
        assert_eq!(size.read(Some("128\n")), Range(128.0));
        for (text, blocks) in [("0.5", 0.5), ("1", 1.0), ("2", 2.0), ("4", 4.0)] {
            assert_eq!(zoom.read(Some(text)), Range(blocks));
        }
        assert_eq!(rotate.read(Some("true")), Toggle(true));
        assert_eq!(coordinates.read(None), Toggle(false));
        // The defaults of earlier versions.
        assert_eq!(corner.read(None), Choice(1));
        assert_eq!(size.read(None), Range(96.0));
        assert_eq!(zoom.read(None), Range(1.0));
    }

    #[test]
    fn coordinates_are_the_block_stood_in() {
        assert_eq!(coordinates([-0.5, 64.9, 12.0]), "-1 64 12");
    }
}
