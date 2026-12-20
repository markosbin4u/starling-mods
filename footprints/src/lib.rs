//! Footprints for Starling (Sunrise, Minecraft Java 26.3).
//!
//! Walk anywhere and your steps leave prints that slowly fade away: soft dark prints on snow, sand,
//! mud and ground, or glowing neon and rainbow ones. Client-only and visual: it never writes to the world.
#![deny(unsafe_code)]

mod core;

use std::sync::{Mutex, MutexGuard, OnceLock};

use mod_api::{
    ClientHost, ClientPlayerLoggingInEvent, ClientPlayerLoggingOutEvent, ClientTickPreEvent, Hooks, Registrar,
    RegistrationContext, SettingKey, SettingSpec, SubmitCustomGeometryEvent, WorldDepth, WorldQuad,
};

use crate::core::{DRAW_RANGE, LIFETIMES, MAX_PRINTS, Palette, Style, Trail, Walker};

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(|error| error.into_inner())
}

struct State {
    enabled: bool,
    life: u64,
    style: Style,
    palette: Palette,
    everywhere: bool,
    dented: bool,
    sneak_hides: bool,
    tick: u64,
    dimension: String,
    walker: Walker,
    trail: Trail,
}

impl Default for State {
    fn default() -> Self {
        Self {
            enabled: true,
            life: LIFETIMES[1],
            style: Style::Boots,
            palette: Palette::Natural,
            everywhere: true,
            dented: true,
            sneak_hides: true,
            tick: 0,
            dimension: String::new(),
            walker: Walker::default(),
            trail: Trail::default(),
        }
    }
}

impl State {
    fn clear(&mut self) {
        self.walker.reset();
        self.trail.prints.clear();
    }
}

#[derive(Default)]
pub struct Footprints {
    state: Mutex<State>,
    enabled: OnceLock<SettingKey>,
    duration: OnceLock<SettingKey>,
    style: OnceLock<SettingKey>,
    palette: OnceLock<SettingKey>,
    everywhere: OnceLock<SettingKey>,
    dented: OnceLock<SettingKey>,
    sneak: OnceLock<SettingKey>,
}

#[mod_api::sunrise_mod]
impl Hooks for Footprints {
    fn register(&self, r: &mut dyn Registrar, _: &RegistrationContext) {
        if let Ok(key) = r.register_setting(
            SettingSpec::toggle("enabled", "footprints.settings.enabled", true).tooltip("footprints.settings.enabled.tip"),
        ) {
            let _ = self.enabled.set(key);
        }
        let durations = [
            "footprints.settings.duration.short",
            "footprints.settings.duration.medium",
            "footprints.settings.duration.long",
        ];
        if let Ok(key) = r.register_setting(
            SettingSpec::choice("duration", "footprints.settings.duration", durations, 1)
                .tooltip("footprints.settings.duration.tip"),
        ) {
            let _ = self.duration.set(key);
        }
        let styles = ["footprints.settings.style.boots", "footprints.settings.style.paws"];
        if let Ok(key) = r.register_setting(
            SettingSpec::choice("style", "footprints.settings.style", styles, 0).tooltip("footprints.settings.style.tip"),
        ) {
            let _ = self.style.set(key);
        }
        let palettes = [
            "footprints.settings.palette.natural",
            "footprints.settings.palette.neon",
            "footprints.settings.palette.rainbow",
        ];
        if let Ok(key) = r.register_setting(
            SettingSpec::choice("palette", "footprints.settings.palette", palettes, 0)
                .tooltip("footprints.settings.palette.tip"),
        ) {
            let _ = self.palette.set(key);
        }
        if let Ok(key) = r.register_setting(
            SettingSpec::toggle("everywhere", "footprints.settings.everywhere", true)
                .tooltip("footprints.settings.everywhere.tip"),
        ) {
            let _ = self.everywhere.set(key);
        }
        if let Ok(key) = r.register_setting(
            SettingSpec::toggle("dented", "footprints.settings.dented", true).tooltip("footprints.settings.dented.tip"),
        ) {
            let _ = self.dented.set(key);
        }
        if let Ok(key) = r.register_setting(
            SettingSpec::toggle("sneak_hides", "footprints.settings.sneak", true).tooltip("footprints.settings.sneak.tip"),
        ) {
            let _ = self.sneak.set(key);
        }
    }

    fn client_player_logging_in(&self, _: &mut dyn ClientHost, _: &mut ClientPlayerLoggingInEvent) {
        lock(&self.state).clear();
    }

    fn client_player_logging_out(&self, _: &mut dyn ClientHost, _: &mut ClientPlayerLoggingOutEvent) {
        lock(&self.state).clear();
    }

    fn client_tick_pre(&self, host: &mut dyn ClientHost, _: &mut ClientTickPreEvent) {
        let mut state = lock(&self.state);
        state.enabled = self.enabled.get().and_then(|&key| host.setting_bool(key).ok()).unwrap_or(true);
        state.everywhere = self.everywhere.get().and_then(|&key| host.setting_bool(key).ok()).unwrap_or(true);
        state.palette = match self.palette.get().and_then(|&key| host.setting_choice(key).ok()) {
            Some(1) => Palette::Neon,
            Some(2) => Palette::Rainbow,
            _ => Palette::Natural,
        };
        state.dented = self.dented.get().and_then(|&key| host.setting_bool(key).ok()).unwrap_or(true);
        state.sneak_hides = self.sneak.get().and_then(|&key| host.setting_bool(key).ok()).unwrap_or(true);
        state.life = match self.duration.get().and_then(|&key| host.setting_choice(key).ok()) {
            Some(0) => LIFETIMES[0],
            Some(2) => LIFETIMES[2],
            _ => LIFETIMES[1],
        };
        state.style = match self.style.get().and_then(|&key| host.setting_choice(key).ok()) {
            Some(1) => Style::Paws,
            _ => Style::Boots,
        };

        let Some(player) = host.local_player() else {
            state.clear();
            return;
        };
        state.tick += 1;
        let (tick, life) = (state.tick, state.life);
        state.trail.prune(tick, life);
        if !state.enabled {
            state.walker.reset();
            return;
        }

        let dimension = host.dimension().to_string();
        if state.dimension != dimension {
            state.dimension = dimension;
            state.clear();
        }

        let entity = player.entity();
        let Some(pos) = entity
            .position(host)
            .filter(|p| p.iter().all(|v| v.is_finite() && v.abs() < 30_000_000.0))
        else {
            return;
        };
        if state.sneak_hides && entity.is_shift_key_down(host).unwrap_or(false) {
            state.walker.reset();
            return;
        }
        let Some(step) = state.walker.advance(pos[0], pos[2]) else { return };

        let host: &dyn ClientHost = &*host;
        let Some(level) = host.level(host.dimension()) else { return };
        let (everywhere, palette) = (state.everywhere, state.palette);
        let surface = core::find_surface(pos, everywhere, |cell| {
            if !level.is_loaded(host, cell) {
                return None;
            }
            level.block_state(host, cell).and_then(|id| host.block_state_string(id))
        });
        if let Some(surface) = surface {
            state.trail.push(core::new_print(step, pos, surface, tick, palette));
        }
    }

    fn submit_custom_geometry(&self, host: &dyn ClientHost, ev: &mut SubmitCustomGeometryEvent<'_>) {
        let state = lock(&self.state);
        if !state.enabled || state.trail.prints.is_empty() || state.dimension != host.dimension().to_string() {
            return;
        }
        let camera = ev.view.camera_position();
        let mut pieces: Vec<core::Piece> = Vec::with_capacity(MAX_PRINTS * 25);
        let mut quads: Vec<WorldQuad> = Vec::with_capacity(MAX_PRINTS * 25);
        for print in &state.trail.prints {
            let fade = core::fade(state.tick.saturating_sub(print.born), state.life);
            if fade <= 0.01 {
                continue;
            }
            let (dx, dz) = (print.at[0] - camera[0], print.at[2] - camera[2]);
            if dx * dx + dz * dz > DRAW_RANGE * DRAW_RANGE {
                continue;
            }
            pieces.clear();
            for rect in core::rects(state.style) {
                core::pieces(print, *rect, state.dented, &mut pieces);
            }
            for piece in &pieces {
                let color = core::argb(piece.rgb, fade, print.alpha * piece.alpha);
                quads.push(WorldQuad::new(piece.corners, color, WorldDepth::Tested));
            }
        }
        for batch in quads.chunks(256) {
            let _ = ev.draw.quads(batch);
        }
    }
}
