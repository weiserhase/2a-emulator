# arith — testbenches for the arithmetic routines

Verification for [`harness-lsl16-n.asm`](harness-lsl16-n.asm), which shifts a 16-bit value left
by `N`:

| Port | Meaning |
|---|---|
| `FE` / `FF` in | the value, low byte / high byte |
| `FC` in | `N`, the shift amount |
| `FE` / `FF` out | the value shifted left by `N` |

This is a **standalone crate**, deliberately not a member of the emulator's workspace. It depends
on `emulator-2a-lib` by path and nothing else, so it is exactly what a project of your own looks
like — copy the directory, point it at your own `.asm`, and go.

## Running

```sh
cd extension/arith

cargo test                          # everything except the exhaustive sweep, ~4 s
cargo test --release -- --ignored   # every input: 16 777 216 runs, ~2 min
```

Both are ordinary `cargo test` runs. The exhaustive sweep is `#[ignore]`d only because a debug
build is about thirty times slower, which turns two minutes into an hour — hence `--release`.

## The two kinds of test

### `tests/lsl16_n.rs` — the cases worth naming

Runs in CI-speed time and covers the boundaries rather than the volume:

- `N = 0`, which the routine handles by copying input to output *before* the loop
- the carry crossing the byte boundary (`0x00FF << 1`), which is why `LSL16` pairs `LSL` with `ADC`
- bits falling off the top (`0x8000 << 1`)
- `N = 15` and `N = 16`, either side of the only interesting boundary
- **`N >= 16` clears the value and stays cleared to `N = 255`** — no wraparound
- degenerate inputs: `0x0000`, `0xFFFF`, and a walking single bit
- a dozen ordinary values
- properties that hold for every input: the machine reaches its `STOP`, the stack balances, and
  the cost is exactly `141 + 105·N` cycles regardless of the value

### `tests/sweep.rs` — the whole input space

Two tests over one nine-line helper:

- `every_value_at_the_shifts_that_say_the_most` — all 65 536 values at `N = 1` and `N = 16`, about
  4 seconds, so the sweep runs on every `cargo test`.
- `every_input` — 65 536 values × 256 shift amounts = **16 777 216 runs**, genuinely exhaustive:
  there is no input this program can be given that is not checked. `#[ignore]`d; run it with
  `cargo test --release -- --ignored`.

The helper sweeps one shift amount at a time — 65 536 cases built, run with `run_parallel`,
counted, dropped — so memory stays flat instead of needing gigabytes for all 16.7 million at
once.

## The reference model

Both files check the program against `expected()` in [`src/lib.rs`](src/lib.rs), stated once:

```rust
pub fn expected(value: u16, n: u8) -> u16 {
    if n >= 16 { 0 } else { value << n }
}
```

The `n >= 16` branch is the part to get right. Rust's `<<` is **not** a drop-in substitute: it
panics in debug and masks the shift to 4 bits in release, so `1u16 << 16` is `1`. The routine
shifts one bit at a time, so by `N = 16` everything is gone. Writing the model as a bare `<<`
would report tens of thousands of false failures.

## Trusting the result

A testbench that never reports anything is indistinguishable from one that checks nothing, so
both files are built to fail when they should:

`the_testbench_catches_a_wrong_answer` feeds deliberately wrong expectations and asserts they are
caught, including the `N >= 16` mistake a bare Rust `<<` would make.

Both files were also checked against a deliberately broken program. Three mutations to the assembly —
dropping the pre-loop copy, replacing `ADC R2,R2` with `LSL R2` so the carry never crosses the
byte boundary, and running the loop one iteration short — are each caught by both the fixed cases
and the sweep.
