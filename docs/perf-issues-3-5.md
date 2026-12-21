# Perf Report: Issues #3 & #5 (Per-Package Opt-Level & No-FPU Q16 Motion)

> Measured locally on `aarch64-apple-darwin` host with `rustc 1.89+`, `thumbv8m.main-none-eabi`, and `riscv32imc-unknown-none-elf`.
> Note: `qemu-system-riscv32` and physical STM32C532 hardware were not attached on this host; only verified ELF section sizes, ARM Thumb disassembly soft-float call counts, and host/unit precision tests are reported below. Historical QEMU `rdinstret` baselines remain in [G5-rv32.md](G5-rv32.md).

## 1. Issue #5: No-FPU Animation & Interpolation De-`f32` Optimization

### Changes Implemented
- **`motion::fixed`** (`crates/mio-embedded/src/motion/fixed.rs`):
  - Pure 32-bit `u32` Q16 cubic Bézier solver (`bezier_solve_s_q16`, 16-step deterministic bisection with zero division, zero `i64`, and zero `f32`), plus overshoot-capable `FixedEasing::CubicBezier(i32, i32, i32, i32)` and presets (`REVEAL`, `SPRING`, `GLIDE`).
  - Bit-level IEEE-754 conversions (`f32_to_q16_clamped`, `q16_to_f32`) with zero soft-float library calls.
  - Pure-integer `FixedScalarTransition`, `FixedGlide` (`1 - (1 - t)^5` via pure `u32` `quintic_ease_out_q16`), `q16_mul`, and `lerp_i32_q16`.
- **`motion` / `pixel` / `motion::raster`**:
  - Routed `Easing::at`, `Glide::position`, and `Color::lerp` through Q16 fixed-point paths on no-FPU MCU targets (`riscv32` without `f`, `arm` without `vfp2`).
  - Added `Easing::at_q16`, `Color::lerp_q8`, and switched `CircularTransition::step` to pure Q16 integer math on all targets.

### Precision Verification (Unit Tests)
- `FixedEasing::{Linear, EaseIn, EaseOut, EaseInOut}` vs `f32` reference across all `0..=65536`: max error `<= 1` Q16 unit (`<= 1.53e-5`).
- `FixedEasing::{REVEAL, SPRING, GLIDE}` and `CubicBezier(0.4, 0.0, 0.2, 1.0)` vs `f32` reference (1,025 samples per curve): max error `< 5e-4`, exact endpoints `0` and `65536`, spring overshoot preserved in `at_signed`.
- `FixedGlide` vs `Glide` over 1,000-unit span: max error `<= 1` unit.
- `Color::lerp_q8` / `Color::lerp_q16` vs `Color::lerp` across all 257 Q8 steps: `lerp_q8 == lerp_q16` exactly, and within `<= 1` LSB of `f32`.
- `q16_to_f32` is bit-exact (`to_bits()` identical) with `(v as f32) / 65536.0` across tested `i32` values including `i32::MIN`/`i32::MAX`.

### ELF Size & Soft-Float Disassembly Impact (Same Profiles as `main` Baseline)

| Target & Metric | Baseline (`main`) | After Issue #5 (Q16) | Delta |
|---|---:|---:|---:|
| `stm32c532-oled` (`global O3`) `.text` | 100,332 B | 98,636 B | **-1,696 B** |
| `stm32c532-oled` (`global O3`) Flash | 115,616 B | 113,984 B | **-1,632 B** |
| `riscv32-qemu` (`Oz + mio-embedded=3`) `.text` | 61,684 B | 61,664 B | **-20 B** |
| `riscv32-qemu` `Easing::at` `.text` | 1,212 B | 734 B (+352 B solver + 166 B conv) | **0 soft-float calls** |
| `riscv32-qemu` `Color::lerp` `.text` | 296 B | inlined (0 B standalone) | **0 soft-float calls** |
| `stm32c532-oled` `Easing::at` soft-float calls (`objdump -d`) | 50+ (`__aeabi_f*`) | **0** (191 insns) | **-100%** |
| `stm32c532-oled` `bezier_solve_s_q16` soft-float calls | N/A | **0** (111 insns) | **0 soft-float** |
| `stm32c532-oled` `f32_to_q16_clamped` soft-float calls | N/A | **0** (52 insns) | **0 soft-float** |

## 2. Issue #3: Firmware Per-Package Compile Optimization Matrix

All builds used `lto = true`, `codegen-units = 1`, `panic = "abort"`, `strip = false` on post-#5 code.

### `firmware/stm32c532-oled` (`thumbv8m.main-none-eabi`, 256 KB Flash)

| Profile | `.text` | `.rodata` | Total Flash (incl. `.vectors`) | RAM (`.data+.bss`) |
|---|---:|---:|---:|---:|
| `global Oz` | 57,992 B | 59,480 B | 117,536 B | 4 B |
| `global Os` | 67,428 B | 35,324 B | 102,816 B | 4 B |
| `Oz` + `mio-embedded=3`, `cpui-icons=3` | 59,612 B | 59,472 B | 119,148 B | 4 B |
| **`Os` + `mio-embedded=3`, `cpui-icons=3` (Selected)** | **67,472 B** | **35,324 B** | **102,860 B** | **4 B** |
| `global O3` (previous firmware config) | 98,636 B | 15,284 B | 113,984 B | 4 B |

**Takeaway (STM32C532)**: `Os` + core crates at `O3` saves **11,124 B (-9.8%)** Flash versus `global O3` (and **12,756 B / -11.0%** versus pre-#5 `main`), while adding only **+44 B** over pure `global Os` to keep graphics hot paths at `-O3`. Pure `Oz` regresses `.rodata` by +24 KB on ARM Thumb.

### `firmware/riscv32-qemu` (`riscv32imc-unknown-none-elf`, 1 MB Flash)

| Profile | `.text` | `.rodata` | Total Flash | RAM (`.data+.bss`) |
|---|---:|---:|---:|---:|
| `global Oz` | 60,230 B | 85,640 B | 145,870 B | 0 B |
| `global Os` | 65,214 B | 85,584 B | 150,798 B | 0 B |
| **`Oz` + `mio-embedded=3`, `cpui-icons=3` (Selected)** | **61,664 B** | **85,592 B** | **147,256 B** | **0 B** |
| `Os` + `mio-embedded=3`, `cpui-icons=3` | 64,900 B | 85,584 B | 150,484 B | 0 B |
| `global O3` | 87,852 B | 84,976 B | 172,828 B | 0 B |

**Takeaway (RISC-V32)**: `Oz` + core crates at `O3` saves **25,572 B (-14.8%)** Flash versus `global O3` at only **+1,386 B (+0.95%)** above pure `global Oz`, while keeping `mio-embedded` and `cpui-icons` at `-O3` (historically `-3.99%` `rdinstret` in [G5-rv32.md](G5-rv32.md)).

### Selected Configuration
- Root `Cargo.toml` `[profile.firmware]`: `opt-level = "s"` globally + `mio-embedded = 3`, `cpui-icons = 3`.
- `firmware/stm32c532-oled/Cargo.toml`: `opt-level = "s"` globally + `mio-embedded = 3`, `cpui-icons = 3`.
- `firmware/riscv32-qemu/Cargo.toml`: `opt-level = "z"` globally + `mio-embedded = 3`, `cpui-icons = 3`.

### Pending On-Target Verification
- Re-run `qemu-system-riscv32 -icount shift=0` on a QEMU-equipped host to record updated `rdinstret` counts after Issue #5.
- Re-run serial benchmark (`b`) on physical STM32C532 hardware to record on-silicon FPS under `Os + core O3`.
