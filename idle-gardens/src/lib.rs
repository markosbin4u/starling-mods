//! Idle Gardens for Starling (Sunrise, Minecraft Java 26.3).
//!
//! Crops, furnaces and smoker/blast furnaces advance by real elapsed time while
//! the player is away. No chat message is sent: the grown crops and the smelted
//! items are simply there when the player comes back. Client-side settings
//! screen (Home / Settings / Help).
//!
//! Credit: youcef_dev. Mod by Markos.

#![deny(unsafe_code)]

mod core;

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use mod_api::client::widgets::{Button, Checkbox, CycleButton, SolidColorWidget, StringWidget};
use mod_api::{
    self, BlockChangedEvent, BlockUpdateFlags, ClientHost, Compound, Hooks, Host, Identifier,
    ItemIdLookup, ItemStack, JavaString, LevelHost, LevelRef, RecipeInput, Registrar,
    RegistrationContext, ScreenInitPostEvent, ServerHost, ServerStartedEvent, ServerTickEvent,
    ServerTickPhase, SettingKey, SettingSpec, SettingValue, Tag, Text, WorldSaveStartEvent,
};

use crate::core::{
    CAP_MS, FStack, FuelInfo, FurnaceData, IDLE_MIN_MS, MAX_TRACKED, SmeltInfo, TrackedEntry,
    block_id, crop_max_age, format_state, furnace_recipe_type, grow_crop, idle_elapsed, now_ms,
    parse_state, simulate_furnace, state_age,
};

const MOD_ID: &str = "idle_gardens";
/// How often the server-side sweep runs (ticks): once a second.
const SWEEP_PERIOD_TICKS: u64 = 20;
/// Heavy block work (block reads and writes) allowed per sweep on a phone.
const SWEEP_BUDGET: usize = 128;

#[derive(Default, Clone, Copy)]
struct Keys {
    enabled: Option<SettingKey>,
    language: Option<SettingKey>,
}

#[derive(Default)]
struct State {
    world_file: Option<PathBuf>,
    entries: Vec<TrackedEntry>,
    index: HashMap<(String, [i32; 3]), usize>,
    cursor: usize,
    tick: u64,
    menu_tab: u8,
}

impl State {
    fn reset_for(&mut self, path: Option<PathBuf>) {
        self.entries.clear();
        self.index.clear();
        self.cursor = 0;
        self.world_file = path.clone();
        if let Some(p) = path
            && let Ok(text) = fs::read_to_string(&p)
        {
            for entry in parse_state(&text) {
                self.insert(entry);
            }
        }
    }

    fn insert(&mut self, entry: TrackedEntry) {
        let key = (entry.dim.clone(), entry.pos);
        if let Some(&slot) = self.index.get(&key) {
            self.entries[slot] = entry;
            return;
        }
        if self.entries.len() >= MAX_TRACKED {
            return;
        }
        self.index.insert(key, self.entries.len());
        self.entries.push(entry);
    }

    fn remove_at(&mut self, slot: usize) {
        let removed = self.entries.swap_remove(slot);
        self.index.remove(&(removed.dim, removed.pos));
        if slot < self.entries.len() {
            let moved = &self.entries[slot];
            self.index.insert((moved.dim.clone(), moved.pos), slot);
        }
    }

    fn upsert(&mut self, dim: &str, pos: [i32; 3], kind: u8, now: i64) {
        let key = (dim.to_string(), pos);
        if let Some(&slot) = self.index.get(&key) {
            self.entries[slot].last_ms = now;
            return;
        }
        self.insert(TrackedEntry {
            dim: dim.to_string(),
            pos,
            kind,
            last_ms: now,
            frac: 0,
        });
    }

    fn remove(&mut self, dim: &str, pos: [i32; 3]) {
        if let Some(&slot) = self.index.get(&(dim.to_string(), pos)) {
            self.remove_at(slot);
        }
    }

    fn save(&self) {
        let Some(path) = &self.world_file else { return };
        if let Some(dir) = path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let _ = fs::write(path, format_state(&self.entries));
    }
}

fn state_path(host: &dyn ServerHost) -> Option<PathBuf> {
    host.world_dir()
        .map(|world| world.join("sunrise-mod-data").join(MOD_ID).join("state.txt"))
}

fn lock<T>(value: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    value.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct IdleGardens {
    state: Arc<Mutex<State>>,
}

impl Default for IdleGardens {
    fn default() -> Self {
        Self {
            state: Arc::new(Mutex::new(State::default())),
        }
    }
}

impl IdleGardens {
    fn state_keys(&self) -> &'static Keys {
        KEYS.get_or_init(Keys::default)
    }

    fn is_on<H: Host + ?Sized>(&self, host: &H) -> bool {
        match self.state_keys().enabled {
            Some(key) => host.setting_bool(key).unwrap_or(true),
            None => true,
        }
    }

    /// Ensures the tracked list matches the open world and loads it once.
    fn ensure_world(&self, state: &mut State, host: &dyn ServerHost) {
        let path = state_path(host);
        if state.world_file != path {
            state.reset_for(path);
        }
    }

    /// One sweep: refresh timestamps while online, catch up on real idle time.
    fn sweep(&self, state: &mut State, host: &mut dyn ServerHost, now: i64) {
        let total = state.entries.len();
        if total == 0 {
            return;
        }
        let mut visited = 0usize;
        let mut heavy = 0usize;
        let mut i = state.cursor % total;

        while visited < total && heavy < SWEEP_BUDGET {
            if state.entries.is_empty() {
                break;
            }
            if i >= state.entries.len() {
                i = 0;
            }
            visited += 1;
            let entry = state.entries[i].clone();
            let elapsed = now.saturating_sub(entry.last_ms);
            if elapsed < IDLE_MIN_MS {
                // Online play (or a clock that went backwards): don't count it.
                if let Some(slot) = state.index.get(&(entry.dim.clone(), entry.pos)).copied() {
                    state.entries[slot].last_ms = now;
                }
                i = (i + 1) % state.entries.len();
                continue;
            }
            heavy += 1;
            let Some(capped) = idle_elapsed(entry.last_ms, now) else {
                if let Some(slot) = state.index.get(&(entry.dim.clone(), entry.pos)).copied() {
                    state.entries[slot].last_ms = now;
                }
                i = (i + 1) % state.entries.len();
                continue;
            };
            let Some(level) = host.level(&entry.dim) else {
                // Dimension not open now: leave the timestamp alone.
                i = (i + 1) % state.entries.len();
                continue;
            };
            let Some(slot) = state.index.get(&(entry.dim.clone(), entry.pos)).copied() else {
                i = (i + 1) % state.entries.len();
                continue;
            };
            if !level.is_loaded(host, entry.pos) {
                // Chunk not resident: keep the old timestamp so it catches up later.
                i = (i + 1) % state.entries.len();
                continue;
            }
            let Some(state_id_raw) = level.block_state(host, entry.pos) else {
                i = (i + 1) % state.entries.len();
                continue;
            };
            let Some(state_str) = host.block_state_string(state_id_raw) else {
                i = (i + 1) % state.entries.len();
                continue;
            };
            let id = block_id(&state_str).to_string();

            if entry.kind == 0 {
                let Some(max) = crop_max_age(&id) else {
                    state.remove_at(slot);
                    i = (i + 1) % state.entries.len();
                    continue;
                };
                let age = state_age(&state_str).unwrap_or(max);
                let (new_age, new_frac) = grow_crop(age, max, state.entries[slot].frac, capped);
                state.entries[slot].last_ms = now;
                state.entries[slot].frac = new_frac;
                if new_age > age {
                    let flags = BlockUpdateFlags::CLIENTS | BlockUpdateFlags::NEIGHBORS;
                    let _ = level.set_block_property(
                        host,
                        entry.pos,
                        "age",
                        &new_age.to_string(),
                        flags,
                    );
                }
            } else {
                let Some(recipe_type) = furnace_recipe_type(&id) else {
                    state.remove_at(slot);
                    i = (i + 1) % state.entries.len();
                    continue;
                };
                let ticks = (capped / 50).max(0) as u64;
                // Only a furnace that was read and handled uses up its idle
                // time; otherwise the next sweep tries again.
                if process_furnace(host, level, entry.pos, recipe_type, ticks)
                    && let Some(slot) = state.index.get(&(entry.dim.clone(), entry.pos)).copied()
                {
                    state.entries[slot].last_ms = now;
                }
            }
            i = (i + 1) % state.entries.len().max(1);
        }
        state.cursor = i;
    }
}

static KEYS: OnceLock<Keys> = OnceLock::new();

#[mod_api::sunrise_mod]
impl Hooks for IdleGardens {
    fn register(&self, registrar: &mut dyn Registrar, _cx: &RegistrationContext) {
        let mut keys = Keys::default();
        if let Ok(key) = registrar.register_setting(
            SettingSpec::toggle("enabled", "idle_gardens.settings.enabled", true)
                .tooltip("idle_gardens.settings.enabled.tooltip"),
        ) {
            keys.enabled = Some(key);
            let _ = registrar.categorize_setting("enabled", "idle_gardens.settings.category");
        }
        if let Ok(key) = registrar.register_setting(
            SettingSpec::choice(
                "language",
                "idle_gardens.settings.language",
                ["idle_gardens.lang.en", "idle_gardens.lang.ar"],
                0,
            )
            .tooltip("idle_gardens.settings.language.tooltip"),
        ) {
            keys.language = Some(key);
            let _ = registrar.categorize_setting("language", "idle_gardens.settings.category");
        }
        let _ = KEYS.set(keys);
        let _ = registrar
            .register_config_screen(Arc::new(|_host: &dyn ClientHost| true));
    }

    fn server_started(&self, host: &mut dyn ServerHost, _event: &mut ServerStartedEvent) {
        if !host.on(MOD_ID) {
            return;
        }
        let mut state = lock(&self.state);
        self.ensure_world(&mut state, host);
    }

    fn server_tick(&self, host: &mut dyn ServerHost, event: &mut ServerTickEvent<'_>) {
        if !host.on(MOD_ID) {
            return;
        }
        // The hook fires at the start and at the end of each server tick. Work
        // once, at the start, and only while the world really runs.
        let ServerTickPhase::ServerTickStart { world_running } = event.phase else {
            return;
        };
        if !world_running {
            return;
        }
        let now = now_ms();
        let mut state = lock(&self.state);
        self.ensure_world(&mut state, host);
        state.tick = state.tick.wrapping_add(1);

        if state.tick % SWEEP_PERIOD_TICKS == 0 {
            if self.is_on(host) {
                self.sweep(&mut state, host, now);
            } else {
                // Idle progress is off: keep timestamps fresh so turning it on
                // later does not grant old time.
                for entry in &mut state.entries {
                    entry.last_ms = now;
                }
            }
        }

    }

    fn world_save_start(&self, host: &mut dyn ServerHost, _event: &mut WorldSaveStartEvent) {
        if !host.on(MOD_ID) {
            return;
        }
        let mut state = lock(&self.state);
        self.ensure_world(&mut state, host);
        state.save();
    }

    fn block_changed(&self, host: &dyn LevelHost, event: &mut BlockChangedEvent) {
        let Ok(mut state) = self.state.try_lock() else {
            return;
        };
        let old_id = host
            .state_string(event.old)
            .map(|s| block_id(&s).to_string())
            .unwrap_or_default();
        let new_id = host
            .state_string(event.new)
            .map(|s| block_id(&s).to_string())
            .unwrap_or_default();
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        let dim = dimension_str(event.dimension);
        let now = now_ms();

        let old_crop = crop_max_age(&old_id).is_some();
        let new_crop = crop_max_age(&new_id).is_some();
        if old_crop && !new_crop {
            state.remove(&dim, pos);
        }
        // A state change of the same block (a crop's age, a furnace's lit flag)
        // must not reset the timestamp: only a new block starts a new clock.
        if new_crop && !(old_crop && old_id == new_id) {
            state.upsert(&dim, pos, 0, now);
        }

        let old_furnace = furnace_recipe_type(&old_id).is_some();
        let new_furnace = furnace_recipe_type(&new_id).is_some();
        if old_furnace && !new_furnace {
            state.remove(&dim, pos);
        }
        if new_furnace && !(old_furnace && old_id == new_id) {
            state.upsert(&dim, pos, 1, now);
        }
    }

    fn screen_init_post(&self, host: &dyn ClientHost, event: &mut ScreenInitPostEvent<'_>) {
        if host.mod_screen() != Some(MOD_ID) {
            return;
        }
        let keys = self.state_keys().to_owned();
        let on = keys
            .enabled
            .and_then(|k| host.setting_bool(k).ok())
            .unwrap_or(true);
        let ar = keys
            .language
            .and_then(|k| host.setting_choice(k).ok())
            .unwrap_or(0)
            != 0;
        let tab = lock(&self.state).menu_tab;
        let state = Arc::clone(&self.state);

        let l = |en: &str, arabic: &str| -> String {
            if ar {
                arabic.to_string()
            } else {
                en.to_string()
            }
        };

        let rect = event.screen.rect;
        let width = rect[2];
        let height = rect[3];
        let panel_w = 288.0f32;
        let x = ((width - panel_w) / 2.0).floor().max(8.0);
        let mut y = 18.0f32;

        // Warm cream panel, soft green header tile.
        event.widgets.add_widget(Box::new(SolidColorWidget::new(
            [x - 8.0, 12.0, panel_w + 16.0, (height - 24.0).max(120.0)],
            0xFFF6EFE3,
        )));
        event.widgets.add_widget(Box::new(SolidColorWidget::new(
            [x, y, 30.0, 30.0],
            0xFFE3EFD8,
        )));
        let mut mono = Text::literal("IG");
        mono.style.color = Some("#3A5A2C".to_string());
        mono.style.bold = Some(true);
        event.widgets.add_widget(Box::new(
            StringWidget::new([x + 4.0, y + 7.0, 22.0, 16.0], mono)
                .color(0xFF3A5A2C)
                .centered(true),
        ));
        let mut title = Text::literal(l("Idle Gardens", "حدائق الخمول"));
        title.style.color = Some("#3A2F24".to_string());
        title.style.bold = Some(true);
        event.widgets.add_widget(Box::new(
            StringWidget::new([x + 38.0, y + 2.0, panel_w - 38.0, 18.0], title).color(0xFF3A2F24),
        ));
        event.widgets.add_widget(Box::new(
            StringWidget::new(
                [x + 38.0, y + 19.0, panel_w - 38.0, 12.0],
                Text::literal(l("by youcef_dev · Markos", "من youcef_dev · Markos")),
            )
            .color(0xFF7A6A58),
        ));
        y += 40.0;

        let tab_w = (panel_w / 3.0).floor();
        let tabs = [
            (0u8, l("Home", "الرئيسية")),
            (1u8, l("Settings", "الإعدادات")),
            (2u8, l("Help", "المساعدة")),
        ];
        for (i, (ti, label)) in tabs.iter().enumerate() {
            let state2 = Arc::clone(&state);
            let lbl = label.clone();
            let ti = *ti;
            event.widgets.add_button(
                Button::new(
                    [x + i as f32 * tab_w, y, tab_w - 4.0, 22.0],
                    Text::literal(lbl),
                    move |_state, host| {
                        {
                            let mut st = lock(&state2);
                            st.menu_tab = ti;
                        }
                        host.close_screen();
                        let _ = host.mod_screen_open(MOD_ID);
                    },
                )
                .label_text_color(0xFF3A2F24),
            );
        }
        y += 28.0;

        let status = l(
            &format!("Idle progress: {}", if on { "ON" } else { "OFF" }),
            &format!("تقدّم الغياب: {}", if on { "مفعّل" } else { "متوقف" }),
        );
        let mut status_text = Text::literal(status);
        status_text.style.bold = Some(true);
        event.widgets.add_widget(Box::new(
            StringWidget::new([x, y, panel_w, 14.0], status_text)
                .color(0xFF3A5A2C)
                .centered(true),
        ));
        y += 20.0;

        match tab {
            0 => {
                event.widgets.add_widget(Box::new(
                    StringWidget::new(
                        [x, y, panel_w, 12.0],
                        Text::literal(l("While you are away", "أثناء غيابك")),
                    )
                    .color(0xFF7A6A58),
                ));
                y += 16.0;
                let away = [
                    l(
                        "Crops grow and furnaces smelt for the real time",
                        "المحاصيل تنمو والأفران تصهر خلال الوقت الحقيقي",
                    ),
                    l(
                        "you were gone, up to 48 hours.",
                        "الذي غبتَ فيه، حتى 48 ساعة.",
                    ),
                ];
                for line in away {
                    event.widgets.add_widget(Box::new(
                        StringWidget::new([x + 6.0, y, panel_w - 12.0, 14.0], Text::literal(line))
                            .color(0xFF3A2F24),
                    ));
                    y += 15.0;
                }
                y += 6.0;
                event.widgets.add_widget(Box::new(SolidColorWidget::new(
                    [x, y, panel_w, 1.0],
                    0xFFE6DAC8,
                )));
                y += 8.0;
                event.widgets.add_widget(Box::new(
                    StringWidget::new(
                        [x, y, panel_w, 12.0],
                        Text::literal(l("How to use", "طريقة الاستخدام")),
                    )
                    .color(0xFF7A6A58),
                ));
                y += 15.0;
                let steps = [
                    l(
                        "1. Plant crops on farmland, or load a furnace",
                        "1. ازرع المحاصيل على أرض محروثة، أو جهّز فرنًا",
                    ),
                    l(
                        "   with items and fuel.",
                        "   بمواد ووقود.",
                    ),
                    l(
                        "2. Save and close the world.",
                        "2. احفظ العالم واخرج منه.",
                    ),
                    l(
                        "3. Come back later: crops are grown and",
                        "3. ارجع لاحقًا: المحاصيل ناضجة والأفران",
                    ),
                    l(
                        "   furnaces have finished smelting.",
                        "   أكملت الصهر.",
                    ),
                    l(
                        "4. Open a furnace to take items and XP.",
                        "4. افتح الفرن لتأخذ المواد والخبرة.",
                    ),
                ];
                for step in steps {
                    event.widgets.add_widget(Box::new(
                        StringWidget::new([x, y, panel_w, 13.0], Text::literal(step))
                            .color(0xFF3A2F24),
                    ));
                    y += 14.0;
                }
            }
            1 => {
                event.widgets.add_widget(Box::new(
                    StringWidget::new(
                        [x, y, panel_w, 12.0],
                        Text::literal(l("Settings", "الإعدادات")),
                    )
                    .color(0xFF7A6A58),
                ));
                y += 16.0;

                {
                    event.widgets.add_widget(Box::new(
                        Checkbox::new(
                            [x, y, panel_w, 20.0],
                            Text::literal(l("Mod on", "تفعيل المود")),
                            on,
                        )
                        .on_change(move |checked, host| {
                            if let Some(key) = KEYS.get_or_init(Keys::default).enabled {
                                let _ = host.set_setting(key, SettingValue::Toggle(checked));
                            }
                            let _ = host.close_screen();
                            let _ = host.mod_screen_open(MOD_ID);
                        }),
                    ));
                }
                y += 28.0;

                event.widgets.add_widget(Box::new(
                    StringWidget::new(
                        [x, y, panel_w, 12.0],
                        Text::literal(l("Language", "اللغة")),
                    )
                    .color(0xFF7A6A58),
                ));
                y += 15.0;
                {
                    let values = vec![Text::literal("English"), Text::literal("العربية")];
                    let mut cycle = CycleButton::new([x, y, panel_w, 26.0], values);
                    cycle.set_index(if ar { 1 } else { 0 });
                    let cycle = cycle.on_change(move |i, host| {
                        if let Some(key) = KEYS.get_or_init(Keys::default).language {
                            let _ = host.set_setting(key, SettingValue::Choice(i));
                        }
                        let _ = host.close_screen();
                        let _ = host.mod_screen_open(MOD_ID);
                    });
                    event.widgets.add_widget(Box::new(cycle));
                }
                y += 34.0;

                event.widgets.add_widget(Box::new(
                    StringWidget::new(
                        [x + 4.0, y, panel_w - 8.0, 12.0],
                        Text::literal(l(
                            "Settings also appear in Options > Mods.",
                            "تظهر الإعدادات أيضًا في الخيارات > المودات.",
                        )),
                    )
                    .color(0xFF7A6A58),
                ));
            }
            _ => {
                event.widgets.add_widget(Box::new(
                    StringWidget::new(
                        [x, y, panel_w, 12.0],
                        Text::literal(l("Help", "المساعدة")),
                    )
                    .color(0xFF7A6A58),
                ));
                y += 16.0;
                let lines = [
                    l(
                        "- Crops on farmland grow up to full age.",
                        "- المحاصيل على الأرض المحروثة تنمو حتى آخر مرحلة.",
                    ),
                    l(
                        "- Furnaces, blast furnaces and smokers keep",
                        "- الأفران وأفران الصهر والمداخن تكمل",
                    ),
                    l(
                        "  smelting with their own items and fuel.",
                        "  الصهر بموادها ووقودها نفسها.",
                    ),
                    l(
                        "- Items are never lost or duplicated.",
                        "- لا تُفقد المواد ولا تتكرر أبدًا.",
                    ),
                    l(
                        "- Output stops at a full stack.",
                        "- يتوقف الإنتاج عند امتلاء خانة الناتج.",
                    ),
                    l(
                        "- Away time counts up to 48 hours.",
                        "- مدة الغياب تُحسب حتى 48 ساعة.",
                    ),
                    l(
                        "- A clock set backwards changes nothing.",
                        "- رجوع ساعة الهاتف للخلف لا يغيّر شيئًا.",
                    ),
                    l(
                        "- Furnace XP comes with the output.",
                        "- خبرة الأفران تأتي مع الناتج.",
                    ),
                ];
                for line in lines {
                    event.widgets.add_widget(Box::new(
                        StringWidget::new([x, y, panel_w, 13.0], Text::literal(line))
                            .color(0xFF3A2F24),
                    ));
                    y += 14.0;
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Furnace glue: NBT <-> pure simulation
// ---------------------------------------------------------------------------

struct NbtStack {
    id: String,
    count: u32,
    raw: Compound,
}

fn tag_str(tag: &Tag) -> Option<String> {
    match tag {
        Tag::String(s) => Some(s.to_string_lossy()),
        _ => None,
    }
}

fn tag_i64(tag: &Tag) -> Option<i64> {
    match tag {
        Tag::Byte(v) => Some(i64::from(*v)),
        Tag::Short(v) => Some(i64::from(*v)),
        Tag::Int(v) => Some(i64::from(*v)),
        Tag::Long(v) => Some(*v),
        _ => None,
    }
}

fn get_int(nbt: &Compound, key: &str) -> Option<i64> {
    nbt.get(&JavaString::from(key)).and_then(tag_i64)
}

fn get_f32(nbt: &Compound, key: &str) -> Option<f32> {
    match nbt.get(&JavaString::from(key)) {
        Some(Tag::Float(bits)) => Some(f32::from_bits(*bits)),
        Some(Tag::Double(bits)) => Some(f64::from_bits(*bits) as f32),
        _ => None,
    }
}

fn to_u32(value: Option<i64>) -> u32 {
    value.unwrap_or(0).clamp(0, i64::from(u32::MAX)) as u32
}

fn read_items(
    nbt: &Compound,
) -> (
    Vec<Compound>,
    Option<NbtStack>,
    Option<NbtStack>,
    Option<NbtStack>,
) {
    let mut extra = Vec::new();
    let (mut input, mut fuel, mut output) = (None, None, None);
    if let Some(Tag::List(items)) = nbt.get(&JavaString::from("Items")) {
        for tag in items {
            let Tag::Compound(item) = tag else { continue };
            let Some(slot) = get_int(item, "Slot").or_else(|| get_int(item, "slot")) else {
                continue;
            };
            let Some(id) = item.get(&JavaString::from("id")).and_then(tag_str) else {
                continue;
            };
            if id.is_empty() {
                continue;
            }
            let count = get_int(item, "count")
                .or_else(|| get_int(item, "Count"))
                .unwrap_or(1);
            if count <= 0 {
                continue;
            }
            let stack = NbtStack {
                id,
                count: count.min(i64::from(u32::MAX)) as u32,
                raw: item.clone(),
            };
            match slot {
                0 => input = Some(stack),
                1 => fuel = Some(stack),
                2 => output = Some(stack),
                _ => extra.push(item.clone()),
            }
        }
    }
    (extra, input, fuel, output)
}

fn fuel_lookup(host: &dyn Host, id: &str) -> Option<FuelInfo> {
    let identifier = Identifier::parse(id).ok()?;
    let item = host.item_key_of(&identifier)?;
    let burn = host.item_burn_time(item)?;
    if burn <= 0 {
        return None;
    }
    let burn = burn.min(i32::MAX);
    let remainder = match id {
        "minecraft:lava_bucket" => Some("minecraft:bucket".to_string()),
        _ => None,
    };
    Some(FuelInfo {
        burn: burn as u32,
        remainder,
    })
}

fn smelt_lookup(
    host: &dyn Host,
    level: LevelRef,
    recipe_type: &str,
    input_raw: &Compound,
    speed: f32,
) -> Option<(SmeltInfo, Compound)> {
    let input = ItemStack::from_nbt(host, input_raw)?;
    let recipe_type = Identifier::parse(recipe_type).ok()?;
    let matched = level
        .recipe_for(host, &recipe_type, &RecipeInput::Single(input))
        .ok()??;
    let out_nbt = matched.output.to_nbt(host)?;
    let out_id = out_nbt.get(&JavaString::from("id")).and_then(tag_str)?;
    let out_count = matched.output.count();
    let time = (f64::from(matched.processing_time.max(1)) / f64::from(speed.max(0.25)))
        .ceil()
        .clamp(1.0, f64::from(u32::MAX)) as u32;
    Some((
        SmeltInfo {
            output_id: out_id,
            output_count: out_count,
            time,
            recipe_id: matched.recipe.to_string(),
        },
        out_nbt,
    ))
}

fn build_items_list(
    host: &dyn Host,
    extra: &[Compound],
    data: &FurnaceData,
    orig: [Option<&Compound>; 3],
    out_raw: &HashMap<String, Compound>,
) -> Vec<Tag> {
    let mut list: Vec<Tag> = extra.iter().cloned().map(Tag::Compound).collect();
    let stacks = [data.input.as_ref(), data.fuel.as_ref(), data.output.as_ref()];
    for (slot, stack) in stacks.iter().enumerate() {
        let Some(stack) = stack else { continue };
        let orig_raw = orig[slot].filter(|raw| {
            raw.get(&JavaString::from("id"))
                .and_then(tag_str)
                .as_deref()
                == Some(stack.id.as_str())
        });
        let mut raw = if let Some(raw) = orig_raw {
            raw.clone()
        } else if let Some(raw) = out_raw.get(&stack.id) {
            raw.clone()
        } else {
            let built = Identifier::parse(&stack.id)
                .ok()
                .and_then(|id| host.item_key_of(&id))
                .and_then(|key| ItemStack::new(key, stack.count))
                .and_then(|built| built.to_nbt(host));
            let Some(raw) = built else { continue };
            raw
        };
        raw.insert(
            JavaString::from("count"),
            Tag::Int(stack.count.min(i32::MAX as u32) as i32),
        );
        raw.insert(JavaString::from("Slot"), Tag::Byte(slot as i8));
        list.push(Tag::Compound(raw));
    }
    list
}

/// Reads the `RecipesUsed` counts already saved on a furnace (recipe id -> smelts).
fn read_recipes_used(nbt: &Compound) -> Vec<(String, u64)> {
    let mut out = Vec::new();
    if let Some(Tag::Compound(used)) = nbt.get(&JavaString::from("RecipesUsed")) {
        for (id, tag) in used {
            if let Some(count) = tag_i64(tag).filter(|n| *n > 0) {
                // Clamp abnormal stored values to the game's i32 range.
                let count = count.min(i64::from(i32::MAX)) as u64;
                out.push((id.to_string_lossy().to_string(), count));
            }
        }
    }
    out
}

/// Advances one furnace, blast furnace or smoker by `elapsed_ticks`.
///
/// Returns `true` when the furnace was read and handled, so its idle time is
/// used up. Returns `false` when the block entity is not readable right now;
/// the caller then keeps the timestamp and tries again on the next sweep.
fn process_furnace(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    recipe_type: &str,
    elapsed_ticks: u64,
) -> bool {
    let Some(entity) = host.block_entity(level, pos) else {
        return false;
    };
    let Some(nbt) = entity.data(host) else {
        return false;
    };
    let (extra, in_stack, fuel_stack, out_stack) = read_items(&nbt);
    let initial = FurnaceData {
        input: in_stack.as_ref().map(|s| FStack {
            id: s.id.clone(),
            count: s.count,
        }),
        fuel: fuel_stack.as_ref().map(|s| FStack {
            id: s.id.clone(),
            count: s.count,
        }),
        output: out_stack.as_ref().map(|s| FStack {
            id: s.id.clone(),
            count: s.count,
        }),
        lit: to_u32(get_int(&nbt, "lit_time_remaining")),
        lit_total: to_u32(get_int(&nbt, "lit_total_time")),
        spent: to_u32(get_int(&nbt, "cooking_time_spent")),
        total: to_u32(get_int(&nbt, "cooking_total_time")),
    };
    if elapsed_ticks == 0 || (initial.input.is_none() && initial.lit == 0) {
        return true;
    }
    let speed = get_f32(&nbt, "speed_multiplier").unwrap_or(1.0);
    let mut data = initial.clone();
    let mut recipes_used = read_recipes_used(&nbt);
    let mut items_list: Option<Vec<Tag>> = None;

    {
        let host_ref: &dyn Host = &*host;
        let input_smelt = match &in_stack {
            Some(stack) => smelt_lookup(host_ref, level, recipe_type, &stack.raw, speed),
            None => None,
        };
        let input_id = data.input.as_ref().map(|s| s.id.clone());
        let mut smelt = |id: &str| -> Option<SmeltInfo> {
            if Some(id) == input_id.as_deref() {
                input_smelt.as_ref().map(|(info, _)| info.clone())
            } else {
                None
            }
        };
        let mut fuel_cache: HashMap<String, Option<FuelInfo>> = HashMap::new();
        let mut fuel = |id: &str| -> Option<FuelInfo> {
            fuel_cache
                .entry(id.to_string())
                .or_insert_with(|| fuel_lookup(host_ref, id))
                .clone()
        };
        let made = simulate_furnace(&mut data, elapsed_ticks, &mut smelt, &mut fuel);
        if data != initial {
            let items_changed = data.input != initial.input
                || data.fuel != initial.fuel
                || data.output != initial.output;
            if items_changed {
                let orig = [
                    in_stack.as_ref().map(|s| &s.raw),
                    fuel_stack.as_ref().map(|s| &s.raw),
                    out_stack.as_ref().map(|s| &s.raw),
                ];
                let mut out_raw: HashMap<String, Compound> = HashMap::new();
                if let Some((info, raw)) = &input_smelt {
                    out_raw.insert(info.output_id.clone(), raw.clone());
                }
                items_list = Some(build_items_list(host_ref, &extra, &data, orig, &out_raw));
            }
            // One RecipesUsed count per smelted item: the game pays that
            // recipe's experience when the player takes the output out.
            for (recipe, count) in &made.recipes {
                if let Some(entry) = recipes_used.iter_mut().find(|(id, _)| id == recipe) {
                    entry.1 = entry.1.saturating_add(*count);
                } else {
                    recipes_used.push((recipe.clone(), *count));
                }
            }
        }
    }

    if data == initial {
        return true;
    }

    let mut patch = Compound::new();
    if let Some(list) = items_list {
        patch.insert(JavaString::from("Items"), Tag::List(list));
    }
    if !recipes_used.is_empty() {
        let used: Compound = recipes_used
            .iter()
            .map(|(id, count)| {
                (
                    id.as_str().into(),
                    Tag::Int((*count).min(i32::MAX as u64) as i32),
                )
            })
            .collect();
        patch.insert(JavaString::from("RecipesUsed"), Tag::Compound(used));
    }
    patch.insert(
        JavaString::from("cooking_time_spent"),
        Tag::Int(data.spent.min(i32::MAX as u32) as i32),
    );
    patch.insert(
        JavaString::from("cooking_total_time"),
        Tag::Int(data.total.min(i32::MAX as u32) as i32),
    );
    patch.insert(
        JavaString::from("lit_time_remaining"),
        Tag::Int(data.lit.min(i32::MAX as u32) as i32),
    );
    patch.insert(
        JavaString::from("lit_total_time"),
        Tag::Int(data.lit_total.min(i32::MAX as u32) as i32),
    );
    let _ = entity.merge_data(host, patch);

    // Keep the block's lit state in step with the burn that is left.
    let lit = if data.lit > 0 { "true" } else { "false" };
    let _ = level.set_block_property(
        host,
        pos,
        "lit",
        lit,
        BlockUpdateFlags::CLIENTS | BlockUpdateFlags::NEIGHBORS,
    );
    true
}

/// Keeps the cap visible to tests that only read this module.
#[allow(dead_code)]
const _CAP_MS: i64 = CAP_MS;

/// Dimension id of a block-change event (`minecraft:overworld`, ...).
fn dimension_str(dim: mod_api::LevelDimension) -> String {
    dim.key().id().to_string()
}
