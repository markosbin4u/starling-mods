//! Pure Footprints logic. Nothing in here touches the game API, so it is unit-tested on its own.

/// Blocks walked between two footprints.
pub const STRIDE: f64 = 0.85;
/// Footprints kept at once. Five quads each at most, far below the 4,096 quads per view the game allows.
pub const MAX_PRINTS: usize = 48;
/// A move longer than this in one tick is a teleport: restart the trail instead of drawing a line of prints.
pub const MAX_JUMP: f64 = 8.0;
/// Prints farther than this from the camera are skipped.
pub const DRAW_RANGE: f64 = 40.0;
/// Fade time in ticks for the Short, Medium and Long settings (8 s, 20 s, 60 s).
pub const LIFETIMES: [u64; 3] = [160, 400, 1200];

/// How far a foot may be from the surface and still count as standing on it.
const GROUND_TOLERANCE: f64 = 0.16;
/// Prints float this far above the surface so they do not flicker against it.
const LIFT: f64 = 0.012;
/// Sideways distance of each foot from the line of travel.
const FOOT_GAP: f64 = 0.13;
/// Strongest opacity of a fresh print (0..1): natural prints are soft, neon and rainbow ones pop.
const ALPHA_NATURAL: f32 = 0.65;
const ALPHA_BRIGHT: f32 = 0.9;

/// A surface that takes footprints: its top height in world space and the colour of the print.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Surface {
    pub top: f64,
    pub rgb: u32,
}

fn block_id(state: &str) -> &str {
    state.split('[').next().unwrap_or(state)
}

fn layers(state: &str) -> Option<u32> {
    let inner = state.split('[').nth(1)?.trim_end_matches(']');
    inner.split(',').find_map(|kv| kv.strip_prefix("layers=")?.parse().ok())
}

/// Blocks that never take a print: air, liquids, plants-in-pots, partial blocks and furniture.
const SKIP: [&str; 29] = [
    "water", "lava", "bubble", "stairs", "slab", "carpet", "fence", "wall", "door", "pane", "chest", "rail", "button",
    "sign", "banner", "torch", "lantern", "candle", "plate", "cauldron", "flower", "pot", "lever", "head", "skull",
    "anvil", "ladder", "scaffolding", "vine",
];
/// Dark blocks get light prints, otherwise the prints would vanish into them.
const DARK: [&str; 6] = ["deepslate", "blackstone", "obsidian", "basalt", "coal_block", "netherrack"];

fn generic_color(id: &str) -> Option<u32> {
    let name = id.strip_prefix("minecraft:")?;
    if name == "air" || name.ends_with("_air") || name.ends_with("_bed") || SKIP.iter().any(|s| name.contains(s)) {
        return None;
    }
    let has = |parts: &[&str]| parts.iter().any(|p| name.contains(p));
    Some(if has(&DARK) {
        0xb5b5b5
    } else if name == "grass_block" || name == "moss_block" {
        0x24401a
    } else if has(&["dirt", "podzol", "mycelium", "farmland", "path"]) {
        0x35261a
    } else if has(&["planks", "log", "wood"]) {
        0x2e1f0f
    } else if name.contains("ice") {
        0x3f6f94
    } else if name.contains("terracotta") {
        0x3a2519
    } else {
        0x3a3a3a
    })
}

/// Footprints go on snow, sand, mud and soul sand, and with `everywhere` on any other solid ground.
/// `state` is a block state string such as `minecraft:snow[layers=3]`; `cell_y` is the block's own y.
pub fn classify(state: &str, cell_y: i32, everywhere: bool) -> Option<Surface> {
    let y = f64::from(cell_y);
    let id = block_id(state);
    let (top, rgb) = match id {
        "minecraft:snow" => {
            let n = layers(state).unwrap_or(1).clamp(1, 8);
            (y + f64::from(n) * 0.125, 0x6d7b93)
        }
        "minecraft:snow_block" => (y + 1.0, 0x7f8da6),
        "minecraft:sand" | "minecraft:suspicious_sand" => (y + 1.0, 0x6f5f33),
        "minecraft:red_sand" => (y + 1.0, 0x6e3412),
        "minecraft:soul_sand" | "minecraft:soul_soil" => (y + 1.0, 0x1c1410),
        "minecraft:mud" => (y + 1.0, 0x1f160e),
        "minecraft:clay" => (y + 1.0, 0x535b6b),
        _ if everywhere => (y + 1.0, generic_color(id)?),
        _ => return None,
    };
    Some(Surface { top, rgb })
}

/// The printable surface under a standing player, if any. `read` returns the block state string of a cell.
/// The player's own cell is checked first (snow layers are thinner than a block), then the cell below.
pub fn find_surface(pos: [f64; 3], everywhere: bool, mut read: impl FnMut([i32; 3]) -> Option<String>) -> Option<Surface> {
    let cell = [pos[0].floor() as i32, pos[1].floor() as i32, pos[2].floor() as i32];
    for dy in [0, -1] {
        let at = [cell[0], cell[1] + dy, cell[2]];
        let found = read(at)
            .and_then(|state| classify(&state, at[1], everywhere))
            .filter(|surface| (pos[1] - surface.top).abs() <= GROUND_TOLERANCE);
        if found.is_some() {
            return found;
        }
    }
    None
}

/// One step of a walk: the direction of travel and which foot lands.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Step {
    pub forward: [f64; 2],
    pub left: bool,
    pub index: u64,
}

/// Turns the player's position, tick by tick, into steps every `STRIDE` blocks.
#[derive(Default)]
pub struct Walker {
    anchor: Option<[f64; 2]>,
    left: bool,
    steps: u64,
}

impl Walker {
    pub fn reset(&mut self) {
        self.anchor = None;
    }

    pub fn advance(&mut self, x: f64, z: f64) -> Option<Step> {
        let Some(from) = self.anchor else {
            self.anchor = Some([x, z]);
            return None;
        };
        let delta = [x - from[0], z - from[1]];
        let len = delta[0].hypot(delta[1]);
        if !len.is_finite() || len > MAX_JUMP {
            self.anchor = Some([x, z]);
            return None;
        }
        if len < STRIDE {
            return None;
        }
        self.anchor = Some([x, z]);
        self.left = !self.left;
        self.steps += 1;
        Some(Step { forward: [delta[0] / len, delta[1] / len], left: self.left, index: self.steps })
    }
}

/// A footprint on the ground.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Print {
    pub at: [f64; 3],
    pub forward: [f64; 2],
    pub born: u64,
    pub rgb: u32,
    pub alpha: f32,
}

/// How prints are coloured: dark on the ground, glowing neon, or cycling through the rainbow.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Palette {
    Natural,
    Neon,
    Rainbow,
}

/// A saturated colour that moves round the colour wheel with `index`.
pub fn rainbow(index: u64) -> u32 {
    let h = (index as f64 * 0.09).fract() * 6.0;
    let x = 1.0 - ((h % 2.0) - 1.0).abs();
    let (r, g, b) = match h as u32 {
        0 => (1.0, x, 0.0),
        1 => (x, 1.0, 0.0),
        2 => (0.0, 1.0, x),
        3 => (0.0, x, 1.0),
        4 => (x, 0.0, 1.0),
        _ => (1.0, 0.0, x),
    };
    (((r * 255.0) as u32) << 16) | (((g * 255.0) as u32) << 8) | ((b * 255.0) as u32)
}

/// The print for a step taken at `pos` on `surface`, the foot set a little to the side of the path.
pub fn new_print(step: Step, pos: [f64; 3], surface: Surface, tick: u64, palette: Palette) -> Print {
    let (rgb, alpha) = match palette {
        Palette::Natural => (surface.rgb, ALPHA_NATURAL),
        Palette::Neon => (if step.left { 0x00e5ff } else { 0xff2bd6 }, ALPHA_BRIGHT),
        Palette::Rainbow => (rainbow(step.index), ALPHA_BRIGHT),
    };
    let side = if step.left { 1.0 } else { -1.0 };
    let across = [-step.forward[1], step.forward[0]];
    Print {
        at: [pos[0] + across[0] * side * FOOT_GAP, surface.top + LIFT, pos[2] + across[1] * side * FOOT_GAP],
        forward: step.forward,
        born: tick,
        rgb,
        alpha,
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Style {
    Boots,
    Paws,
}

/// Rectangles of a print as `[u0, u1, v0, v1]` in blocks: `u` along the walk, `v` across it.
const BOOT: [[f64; 4]; 2] = [[-0.02, 0.15, -0.065, 0.065], [-0.17, -0.07, -0.05, 0.05]];
const PAW: [[f64; 4]; 5] = [
    [-0.07, 0.03, -0.07, 0.07],
    [0.04, 0.085, -0.10, -0.06],
    [0.06, 0.105, -0.045, -0.005],
    [0.06, 0.105, 0.005, 0.045],
    [0.04, 0.085, 0.06, 0.10],
];

pub fn rects(style: Style) -> &'static [[f64; 4]] {
    match style {
        Style::Boots => &BOOT[..],
        Style::Paws => &PAW[..],
    }
}

/// The four corners of one rectangle of a print, lying flat `lift` blocks above the print's height.
/// The game draws quads two-sided, so the order of the corners does not matter.
pub fn corners_at(print: &Print, rect: [f64; 4], lift: f64) -> [[f64; 3]; 4] {
    let f = print.forward;
    let s = [-f[1], f[0]];
    let at = |u: f64, v: f64| [print.at[0] + f[0] * u + s[0] * v, print.at[1] + lift, print.at[2] + f[1] * u + s[1] * v];
    [at(rect[0], rect[2]), at(rect[0], rect[3]), at(rect[1], rect[3]), at(rect[1], rect[2])]
}

pub fn corners(print: &Print, rect: [f64; 4]) -> [[f64; 3]; 4] {
    corners_at(print, rect, 0.0)
}

/// One flat quad of a print: where it is, its colour and how strong it is compared to the print.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Piece {
    pub corners: [[f64; 3]; 4],
    pub rgb: u32,
    pub alpha: f32,
}

/// Width of the shaded rim that makes a print look carved into the ground.
const RIM: f64 = 0.02;
/// The rim sits a hair above the floor of the print so the two never fight for the same depth.
const RIM_LIFT: f64 = 0.004;
/// Horizontal direction towards the light (from the north-west), as x and z.
const LIGHT: [f64; 2] = [-0.7071, -0.7071];

/// The quads of one rectangle of a print. A game quad cannot cut into a block, so a dented print is
/// shaded like a real dent: each rim facing the light is dark (it is in shadow), each rim on the far
/// side is bright (it catches the light).
pub fn pieces(print: &Print, rect: [f64; 4], dented: bool, out: &mut Vec<Piece>) {
    out.push(Piece { corners: corners_at(print, rect, 0.0), rgb: print.rgb, alpha: 1.0 });
    if !dented {
        return;
    }
    let [u0, u1, v0, v1] = rect;
    let w = RIM.min((u1 - u0) / 3.0).min((v1 - v0) / 3.0);
    let f = print.forward;
    let s = [-f[1], f[0]];
    let edges = [
        ([1.0, 0.0], [u1 - w, u1, v0, v1]),
        ([-1.0, 0.0], [u0, u0 + w, v0, v1]),
        ([0.0, 1.0], [u0, u1, v1 - w, v1]),
        ([0.0, -1.0], [u0, u1, v0, v0 + w]),
    ];
    for (local, strip) in edges {
        let n = [f[0] * local[0] + s[0] * local[1], f[1] * local[0] + s[1] * local[1]];
        let facing = n[0] * LIGHT[0] + n[1] * LIGHT[1];
        if facing.abs() < 0.15 {
            continue;
        }
        let (rgb, alpha) = if facing > 0.0 { (0x000000, 0.6 * facing as f32) } else { (0xffffff, 0.5 * -facing as f32) };
        out.push(Piece { corners: corners_at(print, strip, RIM_LIFT), rgb, alpha });
    }
}

/// Opacity factor of a print `age` ticks old: solid for the first 60% of its life, then fading out.
pub fn fade(age: u64, life: u64) -> f32 {
    if age >= life {
        return 0.0;
    }
    let solid = life * 6 / 10;
    if age <= solid {
        1.0
    } else {
        (life - age) as f32 / (life - solid) as f32
    }
}

/// ARGB colour of a print at a given fade.
pub fn argb(rgb: u32, fade: f32, base_alpha: f32) -> u32 {
    let alpha = (fade.clamp(0.0, 1.0) * base_alpha.clamp(0.0, 1.0) * 255.0) as u32;
    (alpha << 24) | (rgb & 0x00ff_ffff)
}

/// The prints on screen, oldest first.
#[derive(Default)]
pub struct Trail {
    pub prints: Vec<Print>,
}

impl Trail {
    pub fn push(&mut self, print: Print) {
        if self.prints.len() >= MAX_PRINTS {
            self.prints.remove(0);
        }
        self.prints.push(print);
    }

    pub fn prune(&mut self, tick: u64, life: u64) {
        self.prints.retain(|p| tick.saturating_sub(p.born) < life);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(left: bool) -> Step {
        Step { forward: [1.0, 0.0], left, index: 1 }
    }

    #[test]
    fn snow_layers_set_the_height() {
        let s = classify("minecraft:snow[layers=3]", 64, false).unwrap();
        assert!((s.top - 64.375).abs() < 1e-9);
        assert!((classify("minecraft:snow[layers=8]", 10, false).unwrap().top - 11.0).abs() < 1e-9);
        assert!((classify("minecraft:snow", 10, false).unwrap().top - 10.125).abs() < 1e-9);
    }

    #[test]
    fn natural_mode_only_takes_the_soft_blocks() {
        assert!(classify("minecraft:sand", 0, false).is_some());
        assert!(classify("minecraft:mud", 0, false).is_some());
        assert!(classify("minecraft:stone", 0, false).is_none());
        assert!(classify("minecraft:grass_block[snowy=false]", 0, false).is_none());
    }

    #[test]
    fn everywhere_takes_normal_ground_but_not_partial_blocks() {
        for ground in ["minecraft:grass_block[snowy=false]", "minecraft:dirt", "minecraft:stone", "minecraft:oak_planks",
            "minecraft:gravel", "minecraft:deepslate", "minecraft:netherrack", "minecraft:bedrock", "minecraft:packed_ice"] {
            assert!(classify(ground, 0, true).is_some(), "{ground}");
        }
        for other in ["minecraft:air", "minecraft:cave_air", "minecraft:water[level=0]", "minecraft:oak_stairs[facing=north]",
            "minecraft:stone_slab[type=bottom]", "minecraft:white_carpet", "minecraft:red_bed[part=foot]",
            "minecraft:oak_fence", "othermod:stone"] {
            assert!(classify(other, 0, true).is_none(), "{other}");
        }
    }

    #[test]
    fn dark_blocks_get_light_prints() {
        assert_eq!(classify("minecraft:deepslate", 0, true).unwrap().rgb, 0xb5b5b5);
        assert_ne!(classify("minecraft:stone", 0, true).unwrap().rgb, 0xb5b5b5);
    }

    #[test]
    fn standing_on_sand_is_found_from_the_cell_below() {
        let read = |c: [i32; 3]| (c == [3, 63, 5]).then(|| "minecraft:sand".to_string());
        let s = find_surface([3.4, 64.0, 5.6], false, read).unwrap();
        assert!((s.top - 64.0).abs() < 1e-9);
    }

    #[test]
    fn standing_on_a_snow_layer_is_found_in_the_own_cell() {
        let read = |c: [i32; 3]| (c == [0, 64, 0]).then(|| "minecraft:snow[layers=2]".to_string());
        assert!(find_surface([0.5, 64.125, 0.5], false, read).is_some());
    }

    #[test]
    fn grass_in_the_feet_cell_does_not_hide_the_ground_below() {
        let read = |c: [i32; 3]| match c[1] {
            64 => Some("minecraft:short_grass".to_string()),
            63 => Some("minecraft:grass_block[snowy=false]".to_string()),
            _ => None,
        };
        let s = find_surface([0.5, 64.0, 0.5], true, read).unwrap();
        assert!((s.top - 64.0).abs() < 1e-9);
    }

    #[test]
    fn jumping_leaves_no_prints() {
        let read = |c: [i32; 3]| (c[1] == 63).then(|| "minecraft:sand".to_string());
        assert!(find_surface([0.5, 64.6, 0.5], true, read).is_none());
    }

    #[test]
    fn walker_steps_every_stride_and_alternates_feet() {
        let mut w = Walker::default();
        assert!(w.advance(0.0, 0.0).is_none());
        assert!(w.advance(0.4, 0.0).is_none());
        let a = w.advance(0.9, 0.0).unwrap();
        assert!((a.forward[0] - 1.0).abs() < 1e-9 && a.forward[1].abs() < 1e-9);
        let b = w.advance(1.8, 0.0).unwrap();
        assert_ne!(a.left, b.left);
        assert_eq!(b.index, a.index + 1);
    }

    #[test]
    fn walker_restarts_after_a_teleport() {
        let mut w = Walker::default();
        w.advance(0.0, 0.0);
        assert!(w.advance(500.0, 0.0).is_none());
        assert!(w.advance(500.3, 0.0).is_none());
        assert!(w.advance(501.3, 0.0).is_some());
    }

    #[test]
    fn walker_reset_forgets_the_anchor() {
        let mut w = Walker::default();
        w.advance(0.0, 0.0);
        w.reset();
        assert!(w.advance(5.0, 0.0).is_none());
    }

    #[test]
    fn feet_sit_on_opposite_sides_of_the_path() {
        let surface = Surface { top: 64.0, rgb: 0 };
        let l = new_print(step(true), [0.0, 64.0, 0.0], surface, 0, Palette::Natural);
        let r = new_print(step(false), [0.0, 64.0, 0.0], surface, 0, Palette::Natural);
        assert!(l.at[2] * r.at[2] < 0.0);
        assert!(l.at[1] > 64.0);
    }

    #[test]
    fn palettes_colour_the_prints() {
        let surface = Surface { top: 64.0, rgb: 0x123456 };
        let natural = new_print(step(true), [0.0; 3], surface, 0, Palette::Natural);
        assert_eq!(natural.rgb, 0x123456);
        let neon_l = new_print(step(true), [0.0; 3], surface, 0, Palette::Neon);
        let neon_r = new_print(step(false), [0.0; 3], surface, 0, Palette::Neon);
        assert_ne!(neon_l.rgb, neon_r.rgb);
        assert!(neon_l.alpha > natural.alpha);
        let rb = new_print(step(true), [0.0; 3], surface, 0, Palette::Rainbow);
        assert_eq!(rb.rgb, rainbow(1));
    }

    #[test]
    fn rainbow_starts_red_and_keeps_moving() {
        assert_eq!(rainbow(0), 0xff0000);
        assert_ne!(rainbow(1), rainbow(2));
        assert!((0..200).all(|i| rainbow(i) <= 0xffffff));
    }

    #[test]
    fn fade_is_solid_then_drops_to_zero() {
        assert_eq!(fade(0, 400), 1.0);
        assert_eq!(fade(240, 400), 1.0);
        assert!(fade(320, 400) < 1.0 && fade(320, 400) > 0.0);
        assert_eq!(fade(400, 400), 0.0);
    }

    #[test]
    fn argb_keeps_colour_and_scales_alpha() {
        assert_eq!(argb(0x123456, 1.0, 0.65) & 0x00ff_ffff, 0x123456);
        assert_eq!(argb(0x123456, 0.0, 0.65) >> 24, 0);
        assert!(argb(0x123456, 1.0, 0.9) >> 24 > argb(0x123456, 1.0, 0.65) >> 24);
    }

    #[test]
    fn trail_is_capped_and_pruned() {
        let mut t = Trail::default();
        let p = |born| Print { at: [0.0; 3], forward: [1.0, 0.0], born, rgb: 0, alpha: 0.65 };
        for i in 0..(MAX_PRINTS as u64 + 10) {
            t.push(p(i));
        }
        assert_eq!(t.prints.len(), MAX_PRINTS);
        t.prune(1000, 160);
        assert!(t.prints.is_empty());
    }

    #[test]
    fn a_flat_print_is_one_quad_per_rectangle() {
        let p = Print { at: [0.0, 65.0, 0.0], forward: [1.0, 0.0], born: 0, rgb: 0x123456, alpha: 0.65 };
        let mut out = Vec::new();
        pieces(&p, [-0.02, 0.15, -0.065, 0.065], false, &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].rgb, 0x123456);
    }

    #[test]
    fn a_dented_print_has_a_dark_rim_towards_the_light_and_a_bright_one_away_from_it() {
        let p = Print { at: [0.0, 65.0, 0.0], forward: [1.0, 0.0], born: 0, rgb: 0x123456, alpha: 0.65 };
        let mut out = Vec::new();
        pieces(&p, [-0.02, 0.15, -0.065, 0.065], true, &mut out);
        assert_eq!(out.len(), 5);
        assert_eq!(out.iter().filter(|q| q.rgb == 0x000000).count(), 2);
        assert_eq!(out.iter().filter(|q| q.rgb == 0xffffff).count(), 2);
        assert!(out[1..].iter().all(|q| q.corners.iter().all(|c| c[1] > 65.0)));
        assert!(out.iter().all(|q| q.alpha > 0.0 && q.alpha <= 1.0));
    }

    #[test]
    fn rims_stay_inside_their_rectangle() {
        let p = Print { at: [10.0, 65.0, 10.0], forward: [0.6, 0.8], born: 0, rgb: 0, alpha: 0.65 };
        let rect = [0.04, 0.085, -0.10, -0.06];
        let mut out = Vec::new();
        pieces(&p, rect, true, &mut out);
        let whole = corners(&p, rect);
        let (min_x, max_x) = whole.iter().fold((f64::MAX, f64::MIN), |a, c| (a.0.min(c[0]), a.1.max(c[0])));
        let (min_z, max_z) = whole.iter().fold((f64::MAX, f64::MIN), |a, c| (a.0.min(c[2]), a.1.max(c[2])));
        for q in &out {
            for c in q.corners {
                assert!(c[0] >= min_x - 1e-9 && c[0] <= max_x + 1e-9);
                assert!(c[2] >= min_z - 1e-9 && c[2] <= max_z + 1e-9);
            }
        }
    }

    #[test]
    fn corners_are_flat_and_sized() {
        let p = Print { at: [10.0, 65.0, 10.0], forward: [0.0, 1.0], born: 0, rgb: 0, alpha: 0.65 };
        let c = corners(&p, [-0.02, 0.15, -0.065, 0.065]);
        assert!(c.iter().all(|v| v[1] == 65.0));
        let xs: Vec<f64> = c.iter().map(|v| v[0]).collect();
        let zs: Vec<f64> = c.iter().map(|v| v[2]).collect();
        let span = |v: &[f64]| v.iter().cloned().fold(f64::MIN, f64::max) - v.iter().cloned().fold(f64::MAX, f64::min);
        assert!((span(&xs) - 0.13).abs() < 1e-9);
        assert!((span(&zs) - 0.17).abs() < 1e-9);
    }
}
