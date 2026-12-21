# TESS-SCAD OS

A bare-metal **aarch64 UEFI** operating system that works like **OpenSCAD**: a live dual-pane CAD script editor and Z-buffered 3D BSP-CSG renderer with keyboard and mouse controls to rotate, zoom, pan, and live-edit 3D models without an underlying OS.

## Features

- **Bare-Metal UEFI (`#![no_std]`, `#![no_main]`)**: Boots directly via UEFI (`BOOTAA64.EFI`) on `aarch64` hardware or QEMU using the Graphics Output Protocol (GOP), `SimpleTextInput` / `SimpleTextInputEx`, and `SimplePointer`.
- **Dual-Pane OpenSCAD IDE**:
  - **Left Pane — Live Code Editor**: Syntax-highlighted OpenSCAD editor with line numbers, error line indicator, cursor scrolling, auto-indent, and `INS`/`OVR` modes.
  - **Right Pane — 3D CAD Viewport**: Double-buffered software 3D rasterizer with per-pixel Z-buffer, near-plane clipping, two-sided directional + hemisphere lighting, boundary edge rendering, X/Y/Z axes, ground grid, corner orientation triad, and Dark Studio / OpenSCAD Cornfield themes.
- **Built-in OpenSCAD Language & BSP-CSG Engine**:
  - **Primitives**: `cube`, `sphere`, `cylinder`, `cone`, `torus`, and `tesseract` (4D hypercube projection).
  - **CSG Combinators**: `union()`, `difference()`, `intersection()` powered by an arena-backed BSP-tree CSG engine.
  - **Transforms**: `translate`, `rotate` (Euler `[rx, ry, rz]` or axis-angle), `scale`, `mirror`, `color` (named colors, `#rrggbb`, or `[r, g, b]`).
  - **Language Constructs**: Variables, `$fn`, `$t` (animation), `PI`, arithmetic/boolean/ternary expressions, `sin`/`cos`/`tan`/`atan2`/`sqrt`/`abs`/`min`/`max`/`pow`/`norm`/`cross` (trig in degrees), `for` loops (`[start : end]`, `[start : step : end]`, `[a, b, ...]`), `if`/`else`, user-defined `module`s with default arguments, and `*` / `#` modifiers.
- **4 Built-in Presets (`F2`)**:
  1. **CSG Bracket** — Boolean `difference()` + `union()` mounting bracket with `for`-loop bolt holes and torus collar.
  2. **Gear & Rotor** — Parametric `for`-loop gear teeth with animated `$t` rotation.
  3. **Tesseract 4D** — Animated 4D hypercube inside an OpenSCAD gimbal ring.
  4. **Spiral Tower** — Parametric `module` + `for`-loop helix.

---

## Keyboard & Mouse Controls

### Global Shortcuts
| Key | Action |
| --- | --- |
| `Tab` / `F6` | Switch focus between **3D Viewport** (default on boot) and **Code Editor** |
| `Esc` | Close help overlay or return focus to **3D Viewport** |
| `F5` | Recompile and refresh 3D preview |
| `F2` / `F9` | Cycle built-in OpenSCAD presets |
| `F1` | Toggle on-screen keyboard help overlay |

### 3D Viewport Controls (when `[TAB:VIEW]` is active)
| Key / Input | Action |
| --- | --- |
| `Arrow Keys` | **Rotate** (Yaw / Pitch) in Orbit mode, or **Move/Pan** in Move mode |
| `Shift + Arrow Keys` | **Move / Pan** camera target up/down/left/right |
| `W` / `A` / `S` / `D` | **Move / Pan** camera target up/left/down/right |
| `Q` / `E` | Move target along `Z` up/down |
| `M` | Toggle Arrow Keys between **Orbit (Rotate)** and **Move (Pan)** |
| `+` / `=` and `-` / `_` | **Zoom** in / out |
| `Page Up` / `Page Down` | **Zoom** in / out (larger step) |
| `Ctrl + Up / Down` | **Zoom** in / out |
| `Ctrl + Left / Right` | Roll camera |
| `I` / `J` / `K` / `L` | Alternate one-hand orbit controls |
| `1` – `7` | Standard camera views (Front, Back, Left, Right, Top, Bottom, Isometric) |
| `R` / `0` / `Home` | Reset camera pose |
| `P` | Toggle Perspective / Orthographic projection |
| `Z` | Cycle render mode (`Solid+Edges` → `Solid` → `Wireframe`) |
| `X` / `G` | Toggle X/Y/Z Axes / Ground Grid |
| `C` | Toggle Dark Studio / OpenSCAD Cornfield theme |
| `Space` / `T` | Toggle `$t` animation and turntable spin |
| `Enter` | Switch focus to **Code Editor** |
| Mouse | Left-drag: Rotate · Right-drag: Pan · Wheel: Zoom · Click pane/bar: Focus |

### Code Editor Controls (when `[TAB:EDIT]` is active)
| Key | Action |
| --- | --- |
| `Arrow Keys` | Move text cursor |
| `Alt + Arrows` / `Ctrl + Arrows` | Rotate 3D viewport without leaving the editor |
| `Ctrl + =` / `Ctrl + -` | Zoom 3D viewport without leaving the editor |
| `Home` / `End` | Jump to start / end of line |
| `Page Up` / `Page Down` | Jump 8 lines up / down |
| `Insert` | Toggle `INS` / `OVR` mode |
| `Backspace` / `Delete` | Delete character before / at cursor |
| `Enter` | Insert newline with auto-indentation |

---

## Project Structure

```text
.
├── .cargo/config.toml   # Sets default target = "aarch64-unknown-uefi"
├── Cargo.toml           # Crate manifest (r-efi = "4")
├── src/
│   ├── main.rs          # UEFI entry point, pool allocations, input & main loop
│   ├── scad.rs          # OpenSCAD lexer, recursive-descent evaluator & presets
│   ├── csg.rs           # Triangle/line mesh, BSP-tree CSG & coplanar edge cleanup
│   ├── render.rs        # Z-buffered 3D rasterizer, OpenSCAD viewport & editor UI
│   ├── math.rs          # no_std f64 trig/pow/sqrt, Vec3, Mat4 transforms
│   └── font.rs          # 8x16 printable ASCII bitmap font
├── tess-os.img          # Bootable 64 MB FAT32 EFI disk image (::/EFI/BOOT/BOOTAA64.EFI)
└── tesseract.html       # Companion standalone HTML/Canvas 4D tesseract prototype
```

---

## Building & Running in QEMU

### Prerequisites
- **Rust Nightly** (uses `#![feature(explicit_tail_calls)]`) with the `aarch64-unknown-uefi` target:
  ```bash
  rustup target add aarch64-unknown-uefi
  ```
- **mtools** (`mcopy`) to update the FAT32 disk image `tess-os.img`
- **QEMU** (`qemu-system-aarch64`) + EDK2 AArch64 UEFI firmware (e.g. via Homebrew on macOS: `brew install qemu mtools`)

### Build & Update Disk Image
```bash
cargo build --release
mcopy -o -i tess-os.img target/aarch64-unknown-uefi/release/tess-os-uefi.efi ::/EFI/BOOT/BOOTAA64.EFI
```

### Boot in QEMU (macOS Homebrew paths)
```bash
qemu-system-aarch64 \
  -M virt \
  -cpu cortex-a57 \
  -m 512M \
  -bios /opt/homebrew/share/qemu/edk2-aarch64-code.fd \
  -device ramfb \
  -device qemu-xhci \
  -device usb-kbd \
  -device usb-mouse \
  -drive if=none,file=tess-os.img,format=raw,id=hd0 \
  -device virtio-blk-device,drive=hd0
```

> Wait ~5 seconds for the EDK2 boot countdown to finish, or press `Enter` at the TianoCore prompt to boot directly into **TESS-SCAD OS**.
