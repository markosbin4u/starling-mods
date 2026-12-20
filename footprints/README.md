# Footprints

`footprints` · `native` · v`0.3.0` · `side = "both"` (client-only, visual)

Your steps leave footprints on snow, sand, grass, stone and every other ground. They fade away slowly. Choose boots or paws, natural, neon or rainbow colors, and sneak to hide your tracks.

| Field | Value |
| --- | --- |
| **Target** | Starling v0.9.3 · Minecraft Java `26.3` |
| **Status** | `experimental` |
| **License** | MIT |

## What it does

- Prints appear every ~0.85 blocks while you walk, one foot on each side of your path.
- With **Print on all blocks** on (default) they appear on any solid ground: grass, dirt, stone, wood, gravel, deepslate and more. Slabs, stairs, carpets, fences, water and similar blocks are skipped. With it off, only snow, sand, red sand, soul sand, mud and clay take prints.
- Dark blocks (deepslate, blackstone, netherrack) get light prints so they stay visible.
- Prints fade out on their own. Walking in the air (jumping, falling) leaves none.
- Nothing is written to the world. Other players do not see your prints.

## Settings

**Options > Mods > Footprints**

| Setting | Default | What it does |
| --- | --- | --- |
| Footprints | On | Turn the mod on or off |
| Fade time | Medium (20 s) | Short 8 s, Medium 20 s, Long 60 s |
| Print style | Boots | Boots or Paws |
| Colors | Natural | Natural (dark, soft), Neon (cyan and pink glow), Rainbow (cycles every step) |
| 3D dent | On | Shades every print like a dent pressed into the ground |
| Print on all blocks | On | Off = only snow, sand, mud and soul sand |
| Sneak hides tracks | On | No prints while you sneak |

## Install on Android

1. Open `footprints.smod` with **Starling**.
2. Go to **Options > Mods**, enable **Footprints**, then tap **Compile** and wait for the build (Android **ARM64** + internet required).
3. Restart the game. Re-run **Compile** after every Starling update.

## Test it

1. Walk across a beach or a snowy plain: prints appear behind you.
2. Jump: no print while in the air.
3. Sneak: no prints. Stop sneaking: they come back.
4. Change **Print style** to Paws, **Colors** to Rainbow and **Fade time** to Short in the settings.
5. Walk on grass, stone and wood: prints appear there too.

## Known limits in v0.3.0

- Only your own footprints are drawn, not other players'.
- Powder snow is skipped (you sink into it).
- Up to 48 prints are kept at once; the oldest disappears first.
- The game's API only draws flat quads, so the dent is a lighting illusion (dark rim towards the light, bright rim away from it), not a real hole in the block. It reads best at a normal viewing angle.
- Prints are flat, so they do not follow stairs or slabs.

## Check, test & package

```bash
cargo test            # unit tests of the pure logic in src/core.rs
cargo sunrise-mod check
cargo sunrise-mod build
```
