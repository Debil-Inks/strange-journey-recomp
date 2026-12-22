# strange-journey-recomp

Native PC static recompilation of **Shin Megami Tensei: Strange Journey (USA)** (`BMTE`, Nintendo DS / NitroSDK 4.2) in Rust.

- **No CPU emulator, interpreter, or JIT**: Both ARM9 (Main RAM, ITCM autoload, and overlays `OV9[0]`/`OV9[1]`, including static two-stage DS-Protect decryption) and ARM7 are statically disassembled and recompiled ahead-of-time into native Rust -> native machine code.
- **No copyrighted ROM data in this repository**: You must supply your own legally obtained `Shin Megami Tensei - Strange Journey (USA).nds` file to run the static recompiler and to mount NitroFS/Gamecard assets at launch.

## Architecture

- `crates/sj-nds`: NDS ROM header, FAT/FNT, NitroSDK `ModuleParams`, autoload (ITCM/DTCM/WRAM), overlay, and BLZ backwards-LZ77 decompressor.
- `crates/sj-recomp`: Static ARMv5TE (ARM32 + Thumb-16) and ARMv4T to Rust recompiler with two-stage DS-Protect overlay decryption. Emits chunked native Rust modules and dispatch tables into `generated/`.
- `crates/sj-runtime`: Native PC hardware abstraction layer for Nintendo DS hardware — CPU context/CP15, memory bus & VRAM A–I banking, IPC_SYNC/IPC_FIFO, DMA (Immediate/VBlank/HBlank/StartOfDisplay/MainMemDisplay/Gamecard/GXFIFO), Timers, Math (DIV/SQRT), Gamecard ROM reader, atomic AUXSPI Save persistence (`.sav`), Save States (`.state`), ARM7 SPI (PMIC/Firmware/TSC2046 Touchscreen), RTC, BIOS HLE SWIs (including LZ77/Huffman/RL/Diff8/Diff16), 2D PPU (Engines A & B + Display Capture + Mode 3 FIFO), 3D Geometry Engine (GX) + 2-pass software rasterizer with internal 1×–4× HD 3D rendering, 16-channel SPU audio (`cpal`) with linear interpolation, native Gamepad input (XInput / Linux joystick), DEMONICA Settings Overlay (`strange-journey.cfg`), and dual-screen frontend (`winit` + `softbuffer`).
- `crates/sj-game`: Native PC executable (`strange-journey.exe`) linking the statically recompiled `generated/` modules with `sj-runtime`.

## Building & Running

Place your `Shin Megami Tensei - Strange Journey (USA).nds` in the repository root (it is gitignored), then:

```powershell
# 1. Statically recompile ARM9, overlays, and ARM7 from your .nds ROM into generated/
cargo run --release -p sj-recomp -- --rom "Shin Megami Tensei - Strange Journey (USA).nds" --out generated

# 2. Compile the native executable
cargo build --release -p sj-game

# 3. Launch natively!
.\target\release\strange-journey.exe --rom "Shin Megami Tensei - Strange Journey (USA).nds"
```

### CLI Options

```text
strange-journey [--rom <path.nds>] [--headless] [--frames N] [--screenshot-dir <dir>] [--input-script <spec>] [--scale 1..5] [--3d-scale 1..4]
```

- `--scale 1..5`: Override window integer scale factor from `strange-journey.cfg`.
- `--3d-scale 1..4`: Override internal 3D rendering resolution (`1x` = 256×192 up to `4x` = 1024×768).
- Environment diagnostics: `SJ_TRACE=1` enables verbose IPC/Gamecard/uncompiled trace logging; `SJ_UNCOMPILED_LOG=<file>` appends detailed uncompiled-PC dumps to a log file.

### Headless Verification Mode

```powershell
.\target\release\strange-journey.exe --rom "Shin Megami Tensei - Strange Journey (USA).nds" --headless --frames 600 --screenshot-dir screenshots
```

## Controls & Settings Overlay

Press **`Esc`** or **`F1`** (or **`L3 + R3`** on a gamepad) at any time to open the in-window **Settings Overlay** (Video, Audio, Controls). All preferences and custom keybindings are saved automatically to `strange-journey.cfg` alongside your ROM.

| Action / NDS Input | Default PC Control | Gamepad |
|---|---|---|
| D-Pad | Arrow Keys | D-Pad / Left Stick |
| A / B | `Z` / `X` | A / B |
| X / Y | `A` / `S` | X / Y |
| L / R | `Q` / `W` | LB / RB (or LT / RT) |
| Start / Select | `Enter` / `Right Shift` | Start / Back |
| Touchscreen | Left Mouse Click / Drag on Bottom Screen | — |
| Settings Overlay | `Esc` or `F1` | `L3 + R3` |
| Quick Pause | `P` or `Pause` | — |
| Quick Save / Load State | `F5` / `F8` | — |
| Toggle Stacked / Side-by-Side | `Tab` | — |
| Save Screenshot | `F12` | — |
