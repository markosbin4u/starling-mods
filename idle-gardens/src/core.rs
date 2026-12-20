//! Pure logic for Idle Gardens. No game API types, so every rule is unit-tested.

/// Time away below this is treated as normal online play (vanilla already ticks it).
pub const IDLE_MIN_MS: i64 = 30_000;
/// Longest idle time that counts: 48 hours. A longer clock jump is capped here.
pub const CAP_MS: i64 = 48 * 3_600 * 1000;
/// Crop growth pace: 1 000 millistages per 600 000 ms (one stage per 10 minutes).
pub const CROP_STAGE_MS: i64 = 600;
/// Largest output stack a furnace slot can hold.
pub const MAX_STACK: u32 = 64;
/// Most tracked blocks kept in memory and on disk.
pub const MAX_TRACKED: usize = 4096;

/// Real millisecond clock as `i64` (never fails, never panics).
pub fn now_ms() -> i64 {
    match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => i64::try_from(d.as_millis()).unwrap_or(i64::MAX),
        Err(_) => 0,
    }
}

/// How many milliseconds count as idle time.
///
/// `None` below the idle threshold, including when the clock jumped backwards.
/// A huge forward jump is capped at [`CAP_MS`], so nothing explodes.
pub fn idle_elapsed(last_ms: i64, now_ms: i64) -> Option<i64> {
    let delta = now_ms.checked_sub(last_ms)?;
    if delta < IDLE_MIN_MS {
        return None;
    }
    Some(delta.min(CAP_MS))
}

/// Block id without its state properties: `"minecraft:wheat[age=3]"` -> `"minecraft:wheat"`.
pub fn block_id(state: &str) -> &str {
    state.split('[').next().unwrap_or(state).trim()
}

/// Reads `age=N` out of a block state string.
pub fn state_age(state: &str) -> Option<u8> {
    let props = state.split_once('[')?.1.strip_suffix(']')?;
    for part in props.split(',') {
        if let Some(value) = part.trim().strip_prefix("age=") {
            return value.trim().parse::<u8>().ok();
        }
    }
    None
}

/// Highest `age` a supported crop reaches (its mature stage).
pub fn crop_max_age(id: &str) -> Option<u8> {
    match id {
        "minecraft:wheat" | "minecraft:carrots" | "minecraft:potatoes" => Some(7),
        "minecraft:melon_stem" | "minecraft:pumpkin_stem" => Some(7),
        "minecraft:beetroots" | "minecraft:nether_wart" | "minecraft:sweet_berry_bush" => Some(3),
        "minecraft:torchflower_crop" => Some(2),
        "minecraft:pitcher_crop" => Some(4),
        _ => None,
    }
}

/// Recipe type for a supported furnace block, or `None` for anything else.
pub fn furnace_recipe_type(id: &str) -> Option<&'static str> {
    match id {
        "minecraft:furnace" => Some("minecraft:smelting"),
        "minecraft:blast_furnace" => Some("minecraft:blasting"),
        "minecraft:smoker" => Some("minecraft:smoking"),
        _ => None,
    }
}

/// Advances a crop by the elapsed idle time.
///
/// `frac` is the leftover progress in milliseconds (0..600000, one full stage).
/// Returns the new age and the leftover progress in milliseconds, so no time is
/// dropped between updates. Mature crops stay mature. The result never passes `max`.
pub fn grow_crop(age: u8, max: u8, frac: u32, elapsed_ms: i64) -> (u8, u32) {
    if age >= max {
        return (max, 0);
    }
    let elapsed = elapsed_ms.max(0);
    // Carry the whole elapsed time (including the sub-600 ms part) forward by
    // working in milliseconds instead of truncating to whole millistages.
    let stage_ms = CROP_STAGE_MS * 1000;
    let units = i64::from(frac) + elapsed;
    let advanced = (units / stage_ms) as u32;
    let new_frac = (units % stage_ms).clamp(0, stage_ms - 1) as u32;
    let new_age = (u32::from(age) + advanced).min(u32::from(max)) as u8;
    if new_age >= max {
        (max, 0)
    } else {
        (new_age, new_frac)
    }
}

/// One item stack inside a furnace (only the fields the simulation needs).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FStack {
    pub id: String,
    pub count: u32,
}

/// The parts of a furnace's saved state that idle smelting changes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FurnaceData {
    pub input: Option<FStack>,
    pub fuel: Option<FStack>,
    pub output: Option<FStack>,
    pub lit: u32,
    pub lit_total: u32,
    pub spent: u32,
    pub total: u32,
}

/// What an input item smelts into, and how many ticks it takes at speed 1.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SmeltInfo {
    pub output_id: String,
    pub output_count: u32,
    pub time: u32,
    /// Recipe id, the key the game keeps furnace experience under (`RecipesUsed`).
    pub recipe_id: String,
}

/// How long one fuel item burns, and what it leaves behind (lava bucket -> bucket).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FuelInfo {
    pub burn: u32,
    pub remainder: Option<String>,
}

/// What one idle catch-up made: output items and the recipes used.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FurnaceResult {
    /// Output items made, merged by item id.
    pub produced: Vec<(String, u64)>,
    /// Smelts per recipe id, merged by recipe id (for the furnace's XP record).
    pub recipes: Vec<(String, u64)>,
}

fn output_fits(data: &FurnaceData, info: &SmeltInfo) -> bool {
    if info.output_count == 0 || info.output_count > MAX_STACK {
        return false;
    }
    match &data.output {
        None => true,
        Some(out) => {
            if out.id != info.output_id {
                return false;
            }
            // Guard against overflow on abnormal stored counts.
            if out.count > MAX_STACK {
                return false;
            }
            out.count
                .checked_add(info.output_count)
                .map_or(false, |sum| sum <= MAX_STACK)
        }
    }
}

fn burn_down(data: &mut FurnaceData, remaining: &mut u64) {
    let burn = u64::from(data.lit).min(*remaining);
    data.lit -= burn as u32;
    *remaining -= burn;
    data.spent = 0;
    data.total = 0;
    if data.lit == 0 {
        data.lit_total = 0;
    }
}

fn push_count(list: &mut Vec<(String, u64)>, id: &str, count: u64) {
    if count == 0 || id.is_empty() {
        return;
    }
    if let Some(entry) = list.iter_mut().find(|(existing, _)| existing == id) {
        entry.1 += count;
    } else {
        list.push((id.to_string(), count));
    }
}

/// Simulates `elapsed_ticks` of furnace work in one step.
///
/// Uses the game's one-tick loop in bulk: while time is left, the furnace burns
/// its lit fuel, lights the next fuel item when the burn runs out (even in the
/// middle of a smelt), and finishes each item when its cooking time is done.
/// It never loses or duplicates items and stops at a full output stack.
pub fn simulate_furnace(
    data: &mut FurnaceData,
    elapsed_ticks: u64,
    smelt: &mut dyn FnMut(&str) -> Option<SmeltInfo>,
    fuel: &mut dyn FnMut(&str) -> Option<FuelInfo>,
) -> FurnaceResult {
    let mut result = FurnaceResult::default();
    let mut remaining = elapsed_ticks;
    // One loop pass either lights a fuel item, finishes a smelt or burns out a
    // fuel item. The output slot holds at most 64 items, so a few hundred passes
    // is the most any single catch-up can take.
    let mut guard: u32 = 0;

    while remaining > 0 && guard < 100_000 {
        guard += 1;

        if data.lit == 0 {
            // A furnace only lights when it can actually smelt something.
            let Some(input) = data.input.clone() else { break };
            let Some(info) = smelt(&input.id) else { break };
            if !output_fits(data, &info) {
                break;
            }
            let Some(fuel_stack) = data.fuel.clone() else { break };
            let Some(fi) = fuel(&fuel_stack.id) else { break };
            if fi.burn == 0 {
                break;
            }
            data.lit = fi.burn;
            data.lit_total = fi.burn;
            let f = data.fuel.as_mut().expect("fuel checked above");
            if f.count > 1 {
                f.count -= 1;
            } else if let Some(remainder) = fi.remainder {
                f.id = remainder;
                f.count = 1;
            } else {
                data.fuel = None;
            }
        }

        let Some(input) = data.input.clone() else {
            burn_down(data, &mut remaining);
            break;
        };
        let Some(info) = smelt(&input.id) else {
            burn_down(data, &mut remaining);
            break;
        };
        if !output_fits(data, &info) {
            burn_down(data, &mut remaining);
            break;
        }

        let time = info.time.max(1);
        data.total = time;
        if data.spent >= time {
            data.spent = 0;
        }
        let need = time - data.spent;
        let step = (remaining.min(u64::from(data.lit)) as u32).min(need);
        data.spent += step;
        data.lit -= step;
        remaining -= u64::from(step);

        if data.spent >= time {
            if let Some(input) = data.input.as_mut() {
                input.count -= 1;
                if input.count == 0 {
                    data.input = None;
                }
            }
            let out = data
                .output
                .get_or_insert_with(|| FStack { id: info.output_id.clone(), count: 0 });
            out.count += info.output_count;
            push_count(&mut result.produced, &info.output_id, u64::from(info.output_count));
            push_count(&mut result.recipes, &info.recipe_id, 1);
            data.spent = 0;
        } else if remaining == 0 {
            // Time ran out in the middle of a smelt: keep the progress.
            break;
        }
        // Otherwise the burning fuel ran out in the middle of a smelt. The loop
        // goes on: the next pass lights the next fuel item and finishes it.
    }

    if data.lit == 0 {
        data.lit_total = 0;
    }
    result
}

/// One tracked crop or furnace position.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrackedEntry {
    pub dim: String,
    pub pos: [i32; 3],
    /// 0 = crop, 1 = furnace.
    pub kind: u8,
    pub last_ms: i64,
    /// Crop growth progress, in milliseconds within the current stage (0..600000).
    pub frac: u32,
}

/// Serializes the tracked positions to a small text file.
pub fn format_state(entries: &[TrackedEntry]) -> String {
    let mut out = String::from("v1\n");
    for e in entries {
        let kind = if e.kind == 0 { "C" } else { "F" };
        out.push_str(&format!(
            "{}|{}|{}|{}|{}|{}|{}\n",
            kind, e.dim, e.pos[0], e.pos[1], e.pos[2], e.last_ms, e.frac
        ));
    }
    out
}

/// Parses [`format_state`] output, skipping bad lines.
pub fn parse_state(text: &str) -> Vec<TrackedEntry> {
    let mut out = Vec::new();
    for line in text.lines().skip(1) {
        let parts: Vec<&str> = line.split('|').collect();
        if parts.len() != 7 {
            continue;
        }
        let kind = match parts[0] {
            "C" => 0u8,
            "F" => 1u8,
            _ => continue,
        };
        let (Ok(x), Ok(y), Ok(z), Ok(last), Ok(frac)) = (
            parts[2].parse::<i32>(),
            parts[3].parse::<i32>(),
            parts[4].parse::<i32>(),
            parts[5].parse::<i64>(),
            parts[6].parse::<u32>(),
        ) else {
            continue;
        };
        if parts[1].is_empty() {
            continue;
        }
        out.push(TrackedEntry {
            dim: parts[1].to_string(),
            pos: [x, y, z],
            kind,
            last_ms: last,
            frac: frac.min(599_999),
        });
        if out.len() >= MAX_TRACKED {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_absence_is_not_idle_time() {
        assert_eq!(idle_elapsed(1_000_000, 1_029_999), None);
    }

    #[test]
    fn clock_going_backwards_does_nothing() {
        assert_eq!(idle_elapsed(1_000_000, 500_000), None);
        assert_eq!(idle_elapsed(1_000_000, 1_000_000), None);
    }

    #[test]
    fn idle_time_counts_from_thirty_seconds() {
        assert_eq!(idle_elapsed(1_000_000, 1_030_000), Some(30_000));
    }

    #[test]
    fn huge_forward_jump_is_capped_at_48_hours() {
        let ten_years = 10 * 365 * 24 * 3_600 * 1000i64;
        assert_eq!(idle_elapsed(0, ten_years), Some(CAP_MS));
        assert_eq!(idle_elapsed(0, CAP_MS + 1), Some(CAP_MS));
    }

    #[test]
    fn block_id_and_age_parse() {
        assert_eq!(block_id("minecraft:wheat[age=3]"), "minecraft:wheat");
        assert_eq!(state_age("minecraft:wheat[age=3]"), Some(3));
        assert_eq!(state_age("minecraft:beetroots[age=0]"), Some(0));
        assert_eq!(state_age("minecraft:furnace[facing=north,lit=true]"), None);
    }

    #[test]
    fn crops_mature_but_never_pass_their_stage() {
        // 10 minutes exactly: one stage.
        assert_eq!(grow_crop(0, 7, 0, 600_000), (1, 0));
        // Less than one stage keeps the progress in milliseconds.
        assert_eq!(grow_crop(0, 7, 0, 300_000), (0, 300_000));
        // Wheat fully matures from any age and stops at 7.
        assert_eq!(grow_crop(2, 7, 0, CAP_MS), (7, 0));
        assert_eq!(grow_crop(7, 7, 0, CAP_MS), (7, 0));
        // Beetroot matures at age 3.
        assert_eq!(grow_crop(0, 3, 0, CAP_MS), (3, 0));
        // Never below the starting age.
        assert_eq!(grow_crop(4, 7, 0, -500), (4, 0));
    }

    fn coal(_id: &str) -> Option<FuelInfo> {
        Some(FuelInfo {
            burn: 1600,
            remainder: None,
        })
    }

    fn iron(id: &str) -> Option<SmeltInfo> {
        match id {
            "minecraft:raw_iron" => Some(SmeltInfo {
                output_id: "minecraft:iron_ingot".into(),
                output_count: 1,
                time: 200,
                recipe_id: "minecraft:iron_ingot_from_smelting_raw_iron".into(),
            }),
            _ => None,
        }
    }

    fn stack(id: &str, count: u32) -> Option<FStack> {
        Some(FStack {
            id: id.into(),
            count,
        })
    }

    fn iron_ingots(n: u64) -> Vec<(String, u64)> {
        vec![("minecraft:iron_ingot".to_string(), n)]
    }

    const IRON_RECIPE: &str = "minecraft:iron_ingot_from_smelting_raw_iron";

    #[test]
    fn furnace_smelts_iron_with_coal_and_uses_fuel() {
        let mut data = FurnaceData {
            input: stack("minecraft:raw_iron", 10),
            fuel: stack("minecraft:coal", 1),
            ..Default::default()
        };
        let made = simulate_furnace(&mut data, 200 * 8, &mut iron, &mut coal);
        // One coal burns 1600 ticks = 8 items.
        assert_eq!(made.produced, iron_ingots(8));
        assert_eq!(made.recipes, vec![(IRON_RECIPE.to_string(), 8)]);
        assert_eq!(data.output, stack("minecraft:iron_ingot", 8));
        assert_eq!(data.input, stack("minecraft:raw_iron", 2));
        assert_eq!(data.fuel, None);
        assert_eq!(data.lit, 0);
    }

    #[test]
    fn furnace_keeps_progress_when_time_runs_out_mid_smelt() {
        let mut data = FurnaceData {
            input: stack("minecraft:raw_iron", 4),
            fuel: stack("minecraft:coal", 2),
            ..Default::default()
        };
        let made = simulate_furnace(&mut data, 250, &mut iron, &mut coal);
        // One item finishes at 200 ticks; the next has 50 ticks of progress.
        assert_eq!(made.produced, iron_ingots(1));
        assert_eq!(data.spent, 50);
        assert_eq!(data.total, 200);
        assert_eq!(data.lit, 1350);
        assert_eq!(data.input, stack("minecraft:raw_iron", 3));
        assert_eq!(data.output, stack("minecraft:iron_ingot", 1));
    }

    #[test]
    fn furnace_continues_past_a_partly_burnt_fuel_item() {
        // The fuel that was burning had 137 ticks left and the smelt in progress
        // needed 100. It finishes one item, the burn runs out 37 ticks into the
        // next one, and the next coal must carry on. This is the v0.1.0 bug.
        for (lit, spent) in [(137u32, 100u32), (137, 0), (50, 0), (1, 0), (151, 149)] {
            let mut data = FurnaceData {
                input: stack("minecraft:raw_iron", 64),
                fuel: stack("minecraft:coal", 64),
                lit,
                lit_total: 1600,
                spent,
                total: 200,
                ..Default::default()
            };
            let ticks = u64::try_from(CAP_MS / 50).unwrap();
            let made = simulate_furnace(&mut data, ticks, &mut iron, &mut coal);
            assert_eq!(
                made.produced,
                iron_ingots(64),
                "lit={lit} spent={spent}: the full 48 hours must be used"
            );
            assert_eq!(data.output, stack("minecraft:iron_ingot", 64));
            assert_eq!(data.input, None);
            assert_eq!(data.spent, 0);
        }
    }

    #[test]
    fn furnace_uses_every_furnace_stack_over_a_long_absence() {
        let mut data = FurnaceData {
            input: stack("minecraft:raw_iron", 64),
            fuel: stack("minecraft:coal", 3),
            ..Default::default()
        };
        // Three coal smelt 24 items; the rest of the 48 hours has no fuel left.
        let ticks = u64::try_from(CAP_MS / 50).unwrap();
        let made = simulate_furnace(&mut data, ticks, &mut iron, &mut coal);
        assert_eq!(made.produced, iron_ingots(24));
        assert_eq!(made.recipes, vec![(IRON_RECIPE.to_string(), 24)]);
        assert_eq!(data.output, stack("minecraft:iron_ingot", 24));
        assert_eq!(data.input, stack("minecraft:raw_iron", 40));
        assert_eq!(data.fuel, None);
        assert_eq!(data.lit, 0);
    }

    #[test]
    fn furnace_does_nothing_without_a_recipe_or_fuel() {
        let mut data = FurnaceData {
            input: stack("minecraft:dirt", 4),
            fuel: stack("minecraft:coal", 4),
            ..Default::default()
        };
        let made = simulate_furnace(&mut data, 20_000, &mut iron, &mut coal);
        assert!(made.produced.is_empty());
        assert!(made.recipes.is_empty());
        assert_eq!(data.fuel, stack("minecraft:coal", 4));
        assert_eq!(data.lit, 0);

        let mut data = FurnaceData {
            input: stack("minecraft:raw_iron", 4),
            ..Default::default()
        };
        let made = simulate_furnace(&mut data, 20_000, &mut iron, &mut coal);
        assert!(made.produced.is_empty());
        assert_eq!(data.input, stack("minecraft:raw_iron", 4));
    }

    #[test]
    fn furnace_output_is_capped_at_a_full_stack() {
        let mut data = FurnaceData {
            input: stack("minecraft:raw_iron", 500),
            fuel: stack("minecraft:coal", 64),
            output: stack("minecraft:iron_ingot", 60),
            ..Default::default()
        };
        let made = simulate_furnace(&mut data, 200 * 500, &mut iron, &mut coal);
        assert_eq!(made.produced, iron_ingots(4));
        assert_eq!(made.recipes, vec![(IRON_RECIPE.to_string(), 4)]);
        assert_eq!(data.output, stack("minecraft:iron_ingot", 64));
        // The rest of the input is untouched; one coal was lit and burned out.
        assert_eq!(data.input, stack("minecraft:raw_iron", 496));
        assert_eq!(data.fuel.as_ref().unwrap().count, 63);
        assert_eq!(data.lit, 0);
    }

    #[test]
    fn furnace_stops_when_output_holds_another_item() {
        let mut data = FurnaceData {
            input: stack("minecraft:raw_iron", 10),
            fuel: stack("minecraft:coal", 4),
            output: stack("minecraft:glass", 1),
            ..Default::default()
        };
        let made = simulate_furnace(&mut data, 20_000, &mut iron, &mut coal);
        assert!(made.produced.is_empty());
        assert_eq!(data.input, stack("minecraft:raw_iron", 10));
        assert_eq!(data.fuel, stack("minecraft:coal", 4));
        assert_eq!(data.output, stack("minecraft:glass", 1));
    }

    #[test]
    fn lava_bucket_fuel_leaves_the_bucket_behind() {
        let mut lava = |id: &str| match id {
            "minecraft:lava_bucket" => Some(FuelInfo {
                burn: 20_000,
                remainder: Some("minecraft:bucket".into()),
            }),
            _ => None,
        };
        let mut data = FurnaceData {
            input: stack("minecraft:raw_iron", 64),
            fuel: stack("minecraft:lava_bucket", 1),
            ..Default::default()
        };
        let made = simulate_furnace(&mut data, 200 * 100, &mut iron, &mut lava);
        assert_eq!(made.produced, iron_ingots(64));
        assert_eq!(
            data.fuel,
            stack("minecraft:bucket", 1),
            "the empty bucket is not lost"
        );
        assert_eq!(data.input, None);
    }

    #[test]
    fn furnace_items_are_conserved() {
        let mut data = FurnaceData {
            input: stack("minecraft:raw_iron", 37),
            fuel: stack("minecraft:coal", 3),
            ..Default::default()
        };
        let made = simulate_furnace(&mut data, u64::from(CAP_MS as u32) / 50, &mut iron, &mut coal);
        let left = data.input.as_ref().map_or(0, |s| s.count);
        let made_n: u64 = made.produced.iter().map(|(_, n)| n).sum();
        assert_eq!(u64::from(left) + made_n, 37);
        assert!(made_n <= 24, "3 coal smelts at most 24 items");
        assert_eq!(data.output.as_ref().map_or(0, |s| s.count) as u64, made_n);
        let recipe_n: u64 = made.recipes.iter().map(|(_, n)| n).sum();
        assert_eq!(recipe_n, made_n, "one RecipesUsed count per smelted item");
    }

    #[test]
    fn two_furnaces_add_up_their_output() {
        let ticks = u64::try_from(CAP_MS / 50).unwrap();
        let mut a = FurnaceData {
            input: stack("minecraft:raw_iron", 64),
            fuel: stack("minecraft:coal", 64),
            ..Default::default()
        };
        let mut b = FurnaceData {
            input: stack("minecraft:raw_iron", 20),
            fuel: stack("minecraft:coal", 2),
            ..Default::default()
        };
        let ra = simulate_furnace(&mut a, ticks, &mut iron, &mut coal);
        let rb = simulate_furnace(&mut b, ticks, &mut iron, &mut coal);
        let total: u64 = ra.produced.iter().chain(rb.produced.iter()).map(|(_, n)| n).sum();
        assert_eq!(total, 64 + 16);
    }

    #[test]
    fn state_file_round_trips() {
        let entries = vec![
            TrackedEntry {
                dim: "minecraft:overworld".into(),
                pos: [10, 64, -3],
                kind: 0,
                last_ms: 1_700_000_000_000,
                frac: 321,
            },
            TrackedEntry {
                dim: "minecraft:the_nether".into(),
                pos: [0, 70, 0],
                kind: 1,
                last_ms: 1_700_000_100_000,
                frac: 0,
            },
        ];
        let text = format_state(&entries);
        assert_eq!(parse_state(&text), entries);
    }

    #[test]
    fn state_parser_skips_bad_lines() {
        let text = "v1\nC|minecraft:overworld|1|2|3|100|0\nbroken\nF|minecraft:overworld|x|2|3|100|0\n";
        let entries = parse_state(text);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].pos, [1, 2, 3]);
    }
}
