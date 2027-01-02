//! What the map shows of each column, and the images made from it: map colours as `MapItem.update`
//! picks them, with the map item's height and water shading. Nothing here calls the game.
use std::collections::HashMap;

/// The visible map's side in image pixels, however large it is drawn.
pub const VIEW: usize = 128;
/// The terrain texture's side: wide enough for the view turned to any angle, with room to move
/// before it is composed again.
pub const TEXTURE: usize = 200;
/// Image pixels the player may move from the texture's centre before it is composed again.
pub const SLACK: f64 = 8.0;
/// Marks a column the map cuts through (a wall at the player's height).
pub const WALL: u8 = 0x80;
/// Water's and lava's map colours (`MapColor.WATER`, `FIRE`).
pub const WATER: u8 = 12;
pub const LAVA: u8 = 4;
/// A column of a chunk the client does not hold.
pub const UNKNOWN: [u8; 4] = [20, 20, 20, 200];
/// The Black outline.
pub const BORDER: [u8; 4] = [10, 10, 10, 230];
/// Round maps leave this many image pixels as the rim.
pub const BORDER_INSET: f64 = 1.5;

/// One chunk's columns (`z * 16 + x`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tile {
    /// Map colour id, `| WALL` for cut walls, 0 for none.
    pub color: [u8; 256],
    pub height: [i16; 256],
    /// Water depth below the surface.
    pub depth: [u8; 256],
}

impl Default for Tile {
    fn default() -> Self {
        Self {
            color: [0; 256],
            height: [0; 256],
            depth: [0; 256],
        }
    }
}

pub type Tiles = HashMap<(i32, i32), Tile>;

/// The map item's shading at scale 1: brighter facing a lower north neighbour, darker facing a
/// higher one, dithered; water by depth. The answer is `MapColor.Brightness`'s id.
pub fn brightness(color: u8, height: i16, north: Option<i16>, depth: u8, parity: i32) -> u8 {
    if color & WALL != 0 {
        return 3;
    }
    let parity = f64::from(parity & 1);
    if color == WATER {
        let diff = f64::from(depth) * 0.1 + parity * 0.2;
        return if diff < 0.5 {
            2
        } else if diff > 0.9 {
            0
        } else {
            1
        };
    }
    let north = north.unwrap_or(height);
    let diff = f64::from(height - north) * 4.0 / 5.0 + (parity - 0.5) * 0.4;
    if diff > 0.6 {
        2
    } else if diff < -0.6 {
        0
    } else {
        1
    }
}

/// The terrain texture, north up: texel `(i, j)` shows the block at image pixel
/// `origin + (i, j)`, each image pixel `blocks_per_pixel` blocks wide. `rgba` gives a packed
/// map colour (`id << 2 | brightness`) its colour.
pub fn compose(
    tiles: &Tiles,
    origin: [i64; 2],
    blocks_per_pixel: f64,
    mut rgba: impl FnMut(u8) -> [u8; 4],
) -> Vec<u8> {
    let mut image = vec![0; TEXTURE * TEXTURE * 4];
    let mut cached: Option<((i32, i32), Option<&Tile>)> = None;
    let mut column = |x: i32, z: i32| -> Option<(u8, i16, u8)> {
        let key = (x >> 4, z >> 4);
        let tile = match cached {
            Some((k, tile)) if k == key => tile,
            _ => {
                let tile = tiles.get(&key);
                cached = Some((key, tile));
                tile
            }
        }?;
        let i = ((z & 15) * 16 + (x & 15)) as usize;
        Some((tile.color[i], tile.height[i], tile.depth[i]))
    };
    let block = |pixel: i64| ((pixel as f64 + 0.5) * blocks_per_pixel).floor() as i32;
    for (at, texel) in image.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let x = block(origin[0] + (at % TEXTURE) as i64);
        let z = block(origin[1] + (at / TEXTURE) as i64);
        let color = match column(x, z) {
            Some((color, height, depth)) if color & !WALL != 0 => {
                let north = column(x, z - 1).filter(|c| c.0 & !WALL != 0).map(|c| c.1);
                let shade = brightness(color, height, north, depth, x.wrapping_add(z));
                rgba((color & !WALL) << 2 | shade)
            }
            _ => UNKNOWN,
        };
        *texel = color;
    }
    image
}

/// The world's right and forward directions as the map's x and up, for a map turned to `yaw`
/// (0 faces south), or north up.
pub fn axes(turn: Option<f32>) -> ([f64; 2], [f64; 2]) {
    let Some(yaw) = turn else {
        return ([1.0, 0.0], [0.0, -1.0]);
    };
    let (s, c) = f64::from(yaw).to_radians().sin_cos();
    ([-c, -s], [-s, c])
}

/// Where the texture is read for the point `(u, v)` image pixels from the map's centre (x right,
/// y down), the player standing at texel `centre`.
pub fn texel(centre: [f64; 2], turn: Option<f32>, u: f64, v: f64) -> [f32; 2] {
    let (r, f) = axes(turn);
    [
        (centre[0] + u * r[0] - v * f[0]) as f32,
        (centre[1] + u * r[1] - v * f[1]) as f32,
    ]
}

/// Where north is on a turned map's rim, as a unit direction (x right, y down).
pub fn north(yaw: f32) -> [f32; 2] {
    let (r, f) = axes(Some(yaw));
    [-r[1] as f32, f[1] as f32]
}

/// The frame drawn over the map: its side in texels and its pixels. `style` is 0 Black, 1 Stone,
/// 2 Bamboo, for a map `size` GUI pixels square.
pub fn frame(style: u32, round: bool, size: f32) -> (usize, Vec<u8>) {
    if style == 0 {
        let half = VIEW as f64 / 2.0;
        let mut image = vec![0; VIEW * VIEW * 4];
        for j in 0..VIEW {
            for i in 0..VIEW {
                let edge = if round {
                    let d = (i as f64 + 0.5 - half).hypot(j as f64 + 0.5 - half);
                    d <= half && d > half - BORDER_INSET
                } else {
                    i == 0 || j == 0 || i == VIEW - 1 || j == VIEW - 1
                };
                if edge {
                    image[(j * VIEW + i) * 4..][..4].copy_from_slice(&BORDER);
                }
            }
        }
        return (VIEW, image);
    }
    // Four layers, each half a GUI pixel wide.
    let side = (size * 2.0).round() as i32;
    let radius = side as f32 / 2.0;
    let mut image = vec![0; (side * side) as usize * 4];
    for py in 0..side {
        for px in 0..side {
            let dx = px as f32 + 0.5 - radius;
            let dy = py as f32 + 0.5 - radius;
            let edge = if round {
                radius - dx.hypot(dy)
            } else {
                px.min(py).min(side - 1 - px).min(side - 1 - py) as f32
            };
            if !(0.0..4.0).contains(&edge) {
                continue;
            }
            let color = if style == 1 {
                stone(px, py, side, round, edge)
            } else if !(1.0..3.0).contains(&edge) {
                [8, 8, 8]
            } else {
                let grain = ((px * 17 + py * 31 + (px / 3) * (py / 3) * 7) & 15) - 8;
                let light = if dx + dy < 0.0 { 24 } else { -20 };
                [192, 171, 119].map(|v| (v + grain + light).clamp(0, 255) as u8)
            };
            let at = (py * side + px) as usize * 4;
            image[at..at + 4].copy_from_slice(&[color[0], color[1], color[2], 255]);
        }
    }
    (side as usize, image)
}

/// From content outward: dark grey, two textured greys, pure black.
fn stone(px: i32, py: i32, side: i32, round: bool, edge: f32) -> [u8; 3] {
    if edge < 1.0 {
        return [0; 3];
    }
    if edge >= 3.0 {
        return [72; 3];
    }
    let hash = |x: i32, y: i32| {
        let n = (x as u32)
            .wrapping_mul(374_761_393)
            .wrapping_add((y as u32).wrapping_mul(668_265_263));
        let n = (n ^ (n >> 13)).wrapping_mul(1_274_126_177);
        n ^ (n >> 16)
    };
    let radius = side as f32 / 2.0;
    let dx = px as f32 + 0.5 - radius;
    let dy = py as f32 + 0.5 - radius;
    let fine = hash(px, py);
    // Small mineral flecks over broader patches avoid uniform noise.
    let grain = (fine % 9) as i32 - 4 + (hash(px / 3, py / 2) % 13) as i32 - 6;
    let fleck = match fine & 31 {
        0 => -9,
        1 => 7,
        _ => 0,
    };
    let corner_distance = if round {
        (dx.abs() - dy.abs()).abs()
    } else {
        (px.min(side - 1 - px) as f32).hypot(py.min(side - 1 - py) as f32)
    };
    let highlight = (1.0 - corner_distance / 16.0).clamp(0.0, 1.0) * 12.0;
    let bevel = if dx + dy < 0.0 { 3 } else { -3 };
    let base = if edge < 2.0 { 186 } else { 134 };
    [(base + grain + fleck + bevel + highlight.round() as i32).clamp(0, 255) as u8; 3]
}

/// Chunks within `radius` of `centre`, nearest ring first.
pub fn nearest_first(centre: (i32, i32), radius: i32) -> impl Iterator<Item = (i32, i32)> {
    (0..=radius).flat_map(move |ring| {
        (-ring..=ring).flat_map(move |dz| {
            (-ring..=ring)
                .filter(move |dx: &i32| dx.abs() == ring || dz.abs() == ring)
                .map(move |dx| (centre.0 + dx, centre.1 + dz))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shading_follows_the_map_item() {
        // Higher than the north neighbour: bright; lower: dark; level: normal.
        assert_eq!(brightness(1, 65, Some(64), 0, 0), 2);
        assert_eq!(brightness(1, 63, Some(64), 0, 1), 0);
        assert_eq!(brightness(1, 64, Some(64), 0, 0), 1);
        assert_eq!(brightness(1, 64, Some(64), 0, 1), 1);
        // Shallow water is bright, deep water dark.
        assert_eq!(brightness(WATER, 62, None, 1, 0), 2);
        assert_eq!(brightness(WATER, 62, None, 10, 0), 0);
        assert_eq!(brightness(1 | WALL, 0, None, 0, 0), 3);
    }

    #[test]
    fn a_texel_shows_its_block_at_every_zoom() {
        let mut tile = Tile::default();
        // Block (5, 2) is colour 1.
        tile.color[2 * 16 + 5] = 1;
        let tiles = Tiles::from([((0, 0), tile)]);
        let at = |image: &[u8], i: usize, j: usize| image[(j * TEXTURE + i) * 4];
        let rgba = |packed: u8| [packed, 0, 0, 255];
        let one = compose(&tiles, [0, 0], 1.0, rgba);
        assert_eq!(at(&one, 5, 2), 1 << 2 | 1);
        assert_eq!(at(&one, 6, 2), UNKNOWN[0], "no colour");
        assert_eq!(at(&one, 40, 2), UNKNOWN[0], "no chunk");
        // Half a block per pixel: two texels each way.
        let half = compose(&tiles, [0, 0], 0.5, rgba);
        for (i, j) in [(10, 4), (11, 5)] {
            assert_eq!(at(&half, i, j), 1 << 2 | 1);
        }
        // The origin moves the texture, negative coordinates included.
        let moved = compose(&tiles, [-3, -2], 1.0, rgba);
        assert_eq!(at(&moved, 8, 4), 1 << 2 | 1);
    }

    #[test]
    fn turning_keeps_forward_up() {
        let centre = [100.0, 100.0];
        // North up: up the screen is north (-z), right is east (+x).
        assert_eq!(texel(centre, None, 0.0, -10.0), [100.0, 90.0]);
        assert_eq!(texel(centre, None, 10.0, 0.0), [110.0, 100.0]);
        // Facing west (yaw 90): up is west, right is north.
        let [x, z] = texel(centre, Some(90.0), 0.0, -10.0);
        assert!((x - 90.0).abs() < 1e-4 && (z - 100.0).abs() < 1e-4);
        let [x, z] = texel(centre, Some(90.0), 10.0, 0.0);
        assert!((x - 100.0).abs() < 1e-4 && (z - 90.0).abs() < 1e-4);
        // North is then on the right of the rim.
        let n = north(90.0);
        assert!((n[0] - 1.0).abs() < 1e-6 && n[1].abs() < 1e-6, "{n:?}");
    }

    #[test]
    fn nearest_chunks_come_first() {
        let order: Vec<_> = nearest_first((3, -4), 2).collect();
        assert_eq!(order[0], (3, -4));
        assert_eq!(order.len(), 25);
        assert!(
            order[1..9]
                .iter()
                .all(|c| (c.0 - 3).abs().max((c.1 + 4).abs()) == 1)
        );
    }

    #[test]
    fn frames_stay_on_the_rim() {
        for style in 0..3 {
            for round in [false, true] {
                let (side, image) = frame(style, round, 96.0);
                assert_eq!(image.len(), side * side * 4);
                let centre = (side / 2 * side + side / 2) * 4;
                assert_eq!(image[centre + 3], 0, "the map shows through");
                let left = (side / 2 * side) * 4;
                assert_ne!(image[left + 3], 0, "{style} {round}");
            }
        }
    }
}
