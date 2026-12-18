# strange-journey-recomp

Native Windows PC static recompilation of **Shin Megami Tensei: Strange Journey (USA)** (`BMTE`, Nintendo DS / NitroSDK 4.2) in Rust.

- **No CPU emulator, interpreter, or JIT**: Both ARM9 (Main RAM, ITCM autoload, and overlays `OV9[0]`/`OV9[1]`) and ARM7 are statically disassembled and recompiled ahead-of-time into native Rust -> native x86-64 machine code.
- **No copyrighted ROM data in this repository**: You must supply your own legally obtained `Shin Megami Tensei - Strange Journey (USA).nds` file to run the static recompiler and to mount NitroFS/Gamecard assets at launch.

## Architecture

- `crates/sj-nds`: NDS ROM header, FAT/FNT, NitroSDK `ModuleParams`, autoload (ITCM/DTCM/WRAM), overlay, and BLZ backwards-LZ77 decompressor.
- `crates/sj-recomp`: Static ARMv5TE (ARM32 + Thumb-16) and ARMv4T to Rust recompiler. Emits chunked native Rust modules and O(1) dispatch tables into `generated/`.
- `crates/sj-runtime`: Native PC hardware abstraction layer for Nintendo DS hardware — CPU context/CP15, memory bus & VRAM A–I banking, IPC_SYNC/IPC_FIFO, DMA, Timers, Math (DIV/SQRT), Gamecard ROM reader, AUXSPI Save persistence (`.sav`), ARM7 SPI (PMIC/Firmware/TSC2046 Touchscreen), RTC, BIOS HLE SWIs, 2D PPU (Engines A & B + Display Capture), 3D Geometry Engine (GX) + 256×192 software rasterizer (including 4×4 compressed textures), 16-channel SPU audio (`cpal`), and native Windows dual-screen frontend (`winit` + `softbuffer`).
- `crates/sj-game`: Native PC executable (`strange-journey.exe`) linking the statically recompiled `generated/` modules with `sj-runtime`.

## Building & Running

Place your `Shin Megami Tensei - Strange Journey (USA).nds` in the repository root (it is gitignored), then:

```powershell
# 1. Statically recompile ARM9, overlays, and ARM7 from your .nds ROM into generated/
cargo run --release -p sj-recomp -- --rom "Shin Megami Tensei - Strange Journey (USA).nds" --out generated

# 2. Compile the native Windows executable
cargo build --release -p sj-game

# 3. Launch natively!
.\target\release\strange-journey.exe --rom "Shin Megami Tensei - Strange Journey (USA).nds"
```

### Headless Verification Mode

```powershell
.\target\release\strange-journey.exe --rom "Shin Megami Tensei - Strange Journey (USA).nds" --headless --frames 600 --screenshot-dir screenshots
```

## Controls

| NDS Input | PC Control |
|---|---|
| D-Pad | Arrow Keys |
| A / B | `Z` / `X` |
| X / Y | `A` / `S` |
| L / R | `Q` / `W` |
| Start / Select | `Enter` / `Right Shift` |
| Touchscreen | Left Mouse Click / Drag on Bottom Screen |
| Toggle Stacked / Side-by-Side | `Tab` |
| Save Screenshot | `F12` |
