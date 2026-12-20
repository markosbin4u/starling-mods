# Idle Gardens

`idle_gardens` · `native` · v`0.2.1` · `side = "both"`

Offline progress for your farm and furnaces: crops and furnaces advance by real time while you are away, and furnace output includes every item it could smelt plus its XP.

| Field | Value |
| --- | --- |
| **Target** | Starling v0.9.3 (`v0.9.3`) · Minecraft Java `26.3` |
| **Status** | `experimental` |
| **Package** | [`dist/idle_gardens.smod`](../../dist/idle_gardens.smod) |
| **License** | [MIT](../../LICENSE) |

## What it does

1. **Tracks your work.** When a crop is planted on farmland, or a furnace, blast furnace or smoker is placed, Idle Gardens remembers its position in the world save (`world/sunrise-mod-data/idle_gardens/state.txt`).
2. **Uses the real clock.** Every sweep it compares the phone's real time with the last time it saw you. Online time is not counted twice — vanilla already ticks those blocks.
3. **Catches up on your return.** When you come back after 30 seconds or more, planted crops grow stage by stage up to their mature age, and furnaces smelt for the full time you were away using their own input, fuel and output slots.
4. **No chat message.** Nothing is printed in chat and there is no command. The grown crops and the smelted items are simply there when you open the world.

### Crops

Wheat, carrots, potatoes, melon stem and pumpkin stem (age 0–7), beetroot, nether wart and sweet berry bush (0–3), torchflower crop (0–2), pitcher crop (0–4). Growth pace is about one stage per 10 minutes, so wheat matures in roughly 70 minutes away.

### Furnaces

Furnace, blast furnace and smoker. Smelting uses the game's own recipes and fuel values (`cooking_fuel`) and replays every tick of the time away in bulk, so the whole absence counts:

- The furnace finishes the smelt in progress, burns the fuel that is lit, then lights the next fuel item and keeps going for as long as time, input, fuel and output room remain — even when a fuel item runs out in the middle of a smelt.
- Output stops at a full stack (64) or when the output slot holds another item. Every furnace is counted on its own.
- Experience is recorded for each smelted item in the furnace's `RecipesUsed` data, so the game pays the furnace XP when you take the output out.
- A lava bucket leaves its bucket behind in the fuel slot.
- Elapsed time is capped at **48 hours** of smelting work per return.

### Guardrails

- Clock moved backwards, or less than 30 seconds away: nothing changes and nothing is granted.
- Clock jumped far forward: the advance is capped at 48 hours.
- A furnace whose block entity cannot be read yet keeps its timestamp, so its idle time is not lost.
- Block state changes of an already tracked crop or furnace (a furnace's lit flag, for example) never reset its clock.
- At most 4096 tracked positions are kept.
- The sweep reads and writes at most 128 blocks per second, so a low-RAM phone is not hit by a spike.
- Offline progress is off when the **Idle progress** setting is off, and timestamps stay fresh while it is off.

## Settings and screen

**Options > Mods > Idle Gardens > Config** opens a warm cream-and-green screen with three tabs:

- **Home** — what happens while you are away and the four-step guide.
- **Settings** — *Mod on* and *Language* (English / Arabic; English is the default). The same two settings are saved as normal mod settings.
- **Help** — short notes on crops, furnaces, the 48-hour cap, item safety and XP.

No keybinds are added. Credit: **youcef_dev**. Mod by Markos.

## Install on Android

1. Download [`dist/idle_gardens.smod`](../../dist/idle_gardens.smod) or build it with the command below.
2. Open the file from Downloads / your file manager with **Starling**.
3. Open a world, go to **Options > Mods**, enable **Idle Gardens**, then tap **Compile** and wait for the build to finish (Android **ARM64** + internet required).
4. **Restart the game** to load `libidle_gardens.so`. Re-run **Compile** after every Starling update.

### Test it on the phone

1. In a single-player world, till soil, plant wheat, and place a furnace with raw iron in the top slot and coal in the bottom slot. Let the furnace run for a few seconds so it is lit, then leave it.
2. Save and quit to the title screen (or close the world).
3. Wait at least one minute (crops need about 10 minutes per stage), then reopen the world.
4. Check the crops: they are further along. Open the furnace: the output holds every item it could smelt (up to 64), the input and coal went down by the matching amount, and taking the output gives XP.
5. Tap **Options > Mods > Idle Gardens > Config** to see the warm Home / Settings / Help screen.

## Known limits in v0.2.0

- Crops and furnaces that already existed **before** the mod was installed are not tracked until they are replanted or replaced.
- Single-player worlds (and a world you host) run the hooks. On a remote server the server-side hooks do not run there, so nothing advances.
- Furnace output stops at one full stack (64) per return, as a single output slot cannot hold more.
- Modded processing blocks are not simulated generically; only vanilla furnaces, blast furnaces and smokers.
- Saplings, sugar cane, hoppers and brewing stands are not advanced yet.

## Changes

- **v0.2.0** — Furnaces now smelt for the whole time away, including across a fuel item that runs out mid-smelt, and furnace XP is recorded for the output. The welcome-back chat message is removed (no chat output, no command, no switch). The language setting now only changes the screen and defaults to English.
- **v0.1.0** — First release: crops and furnaces advance by real time while away.

## Check, test & package

From the repository root (Python 3.11+, no third-party packages):

```bash
python3 tools/smod.py check idle_gardens --strict-pin
python3 tools/smod.py build idle_gardens
python3 tools/smod.py catalog
```

PC-side Rust checks against the pinned Starling v0.9.3 `mod_api` crate:

```bash
cargo test --manifest-path mods/idle_gardens/Cargo.toml   # after pointing the dependency at the v0.9.3 SDK
```

See [Adding a mod](../../docs/ADD_MOD.md) for phone testing and `cargo sunrise-mod` details.
