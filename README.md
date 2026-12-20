# Starling Mods

Open-source `.smod` mods for **Starling 0.9.3** (Minecraft Java 26.3, Android ARM64).

Made by **youcef_dev** (`markosbin4u`). Free to use, MIT license.

**Download the ready `.smod` files:** https://github.com/markosbin4u/starling-mods/releases/latest

| Mod | Version | What it does | Files |
| --- | --- | --- | --- |
| **Idle Gardens** | 0.2.1 | Crops and furnaces keep working while you are away. Come back to grown crops and smelted items. | [idle-gardens/](idle-gardens/) |
| **Footprints** | 0.3.0 | Every step leaves a footprint that slowly fades. Boots or paws, natural, neon or rainbow, 3D dent. Client-side only. | [footprints/](footprints/) |

## Install on Android

1. Download `idle_gardens.smod` or `footprints.smod` from the release page and open it with **Starling**.
2. Go to **Options > Mods**, enable the mod, tap **Compile** and wait (Android ARM64 + internet required).
3. Restart the game. Run **Compile** again after every Starling update.

## Mods

### Idle Gardens v0.2.1

- Crops grow while you are away
- Furnaces keep smelting and use fuel
- No chunk loading, so FPS stays smooth
- Simple settings screen, English with Arabic option

Folder: [`idle-gardens/`](idle-gardens/) · Package: `idle_gardens.smod` · Guide: [English](idle-gardens/README.md) · [العربية](idle-gardens/README_AR.md)

### Footprints v0.3.0

- Prints appear on grass, sand, stone, wood and most solid blocks
- Print style: Boots or Paws
- Colors: Natural, Neon or Rainbow
- 3D dent shading, sneak to hide your tracks
- Client-side only, works on any server

Folder: [`footprints/`](footprints/) · Package: `footprints.smod` · Guide: [English](footprints/README.md)

## Build

Each mod folder holds its full source: `Cargo.toml`, `sunrise-mod.toml`, `src/`, `assets/`, `icon.png`, `README.md`.

Every push to `main` runs the `Build .smod` workflow, which packages the folders into `.smod` files and attaches them to the release. The `.smod` is installed and compiled on the phone by Starling's **Compile** button against the Starling APK.

## License

MIT
