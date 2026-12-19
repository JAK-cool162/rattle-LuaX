# Rattle-LuaX: a Luau backend for Rattle

Write Rust-style code with Rattle's contracts and proofs, and get Luau that runs on plain Luau and on Roblox.

**Status:** design plus a tested runtime library. No compiler code exists yet. The Rattle compiler can't be built in the container this was written in (it needs about 12 cores, 32 GiB and several hours), so nothing here has run against a real `rattle` binary or a real Luau VM. See [What is verified](#what-is-verified).

## 1. Where the fork goes

```
source → syntax → resolve → typeck → borrowck → MIR ─┬→ backend/codegen/{baseline,quick,optimizing} → x86-64
                                                     └→ backend/codegen/luau (new)           → .luau text
```

Everything up to and including MIR stays as it is, so the front end, borrow checker, contracts and proofs are shared. Only the code generator changes. In the existing layout (see `rattle/compiler/backend/README.md`) the new crate is a sibling of the three x86 generators.

- New crate `rattle/compiler/backend/codegen/luau/`, plus a `luau` preset in `backend/build/` that skips `x86/`, `link/`, `object/` and `runtime/`.
- A `--target luau` flag in `compiler/cli` and `compiler/driver`.
- A Luau flavour of `library/os`, since `std` currently expects Linux syscalls (§8).

The new code is written in Rattle, so read `skills/rattle/SKILL.md` before touching it.

## 2. Targets

| Target | Gets |
|---|---|
| `luau` | Plain Luau. Only `buffer`, `bit32`, `math`, `string`, `table`, `coroutine`. Runs in the standalone Luau CLI or any embedding. |
| `roblox` | Everything in `luau`, plus the `roblox` bindings crate (§7): `Instance`, services, events, `task`. Output is a `ModuleScript` that returns the entry table. |

The code generator doesn't know about Roblox. The difference between the two is which `extern` bindings resolve.

## 3. Value representation

Every Luau number is a double, so exactness decides the design.

| Rattle | Luau | Notes |
|---|---|---|
| `bool` | `boolean` in locals, `u8` 0/1 in memory | |
| `i8 i16 i32` | signed number | wrap with `R.wrap_i32` etc. only where the program asks for wrapping |
| `u8 u16 u32` | unsigned number | |
| `usize isize`, pointers | `u32` number | **32-bit on this target.** Pointers are offsets into one buffer, so a 4 GiB space is plenty. |
| `i64 u64 i128…` | pair of `u32` locals `(lo, hi)` | exact, no precision loss; helpers in the runtime; wider types use more limbs |
| `f64` | number | native |
| `f32` | number, rounded with `R.f32_round` after each operation | |
| `char` | `u32` | |
| `()`, ZSTs | no local | |
| scalar structs/tuples/enums | locals, one per field (scalar replacement) | when never address-taken |
| other aggregates | bytes in the buffer | layout from `abi/`, 32-bit pointer width |
| `fn` pointers | `u32` index into `R.fn_register` table | a Luau function can't live in a buffer |
| `&dyn Trait` | `(data ptr, vtable ptr)`; vtable is a buffer array of fn-table indices | |

Overflow behaviour follows MIR. Debug-style checks become an explicit compare-and-`R.panic`. `u32` multiply never uses `a*b` directly because the product can reach 2^64 and a double can't hold it, so it goes through `R.mul_u32`.

## 4. Memory

One fixed-size `buffer`, `R.mem`, created by `R.init(heap_bytes, stack_bytes)`:

```
0        32                        heap_limit                      size
| reserved | heap → (alloc/dealloc) | ← shadow stack (stack_alloc)  |
```

- **Fixed size, never moves.** Luau buffers can't grow in place. Fixing the size lets generated code cache `local mem = R.mem` once and emit direct `buffer.readi32(mem, p)`. Running out raises `rattle: out of memory`, which matches the README's note that a verified program can still abort on OOM. Pick the size per game or script.
- **Allocator:** 16-byte blocks, exact classes up to 1 KiB, power-of-two classes above, intrusive free lists, no headers (Rust always passes the layout on `dealloc`). Alignment above 16 isn't supported yet.
- **Locals** live in Luau locals. A local needs memory only if its address is taken (`&mut x` passed to a call, an aggregate with an interior pointer). Those go on the shadow stack, with `local saved = R.stack_enter()` on entry and `R.stack_leave(saved)` on every exit.
- **Loads and stores** map one-to-one: `i8..u32`, `f32`, `f64` use `buffer.read*`/`write*`; 64-bit values use two `u32` accesses (`R.load64`/`R.store64`); `memcpy`/`memmove`/`memset` use `buffer.copy`/`buffer.fill`.

This is the *buffer mode*. It runs all of Rattle, `unsafe` included, and it is the correctness baseline.

## 5. Control flow and calls

MIR is a graph of basic blocks. Luau has no `goto`, so:

1. **Structured recovery** (stackifier, as in WebAssembly toolchains): reducible CFGs become nested `while true do … break/continue … end` and `if`. This is the fast path, and Luau compiles it well.
2. **Fallback dispatch loop** for irreducible graphs: `local pc = 1; while true do if pc == 1 then … pc = 3 … end`. Correct for any CFG, slower, and only a fallback.
3. **Function size.** Luau has hard per-function limits on locals, registers and upvalues. The emitter counts them, and large MIR bodies are split into helper closures passing live values as arguments. These limits must be checked against the pinned Luau version (§10).

Calls are Luau calls. Multiple results (64-bit pairs, tuples of scalars) use Luau multiple returns, which are cheap. Panics are `error(PanicError)`, and `catch_unwind` is `R.catch` (a `pcall` that only catches Rattle panics). Deep recursion is limited by the Luau stack, and the README already allows a verified program to abort on stack overflow.

Coroutines and `async` map to Luau `coroutine.create`, `wrap`, `yield`, which is a natural fit. On Roblox, `await` on a host future yields to `task.spawn`/`task.defer` rather than blocking.

## 6. Native mode (the "more effective" part)

Buffer mode pays for every memory access. A second lowering handles *safe* code natively:

- Only for functions whose MIR has no raw-pointer operations, no `unsafe`, and no transmute.
- Structs become Luau tables (or scalar-replaced locals), `Vec<T>` becomes an array table, `String` a Luau string or table, `&T`/`&mut T` a reference to the table or a `(table, key)` pair.
- The borrow checker has already proved aliasing rules, so references need no run-time tracking.
- Calls between the two modes go through small marshalling thunks generated per signature.

Do this after buffer mode is correct, and measure on real programs before committing to details. Native mode is what makes ordinary game logic fast and readable, and buffer mode is what makes everything *work*.

## 7. Roblox bindings

Roblox objects can't be stored in a buffer, so they are `R.handle_new(obj)` handles (small integers), which Rattle sees as an opaque `Handle` type.

```rust
// roblox crate sketch
extern "luau" {
    #[luau(global = "game", method = "GetService")]
    fn get_service(game: Handle, name: &str) -> Handle;
    #[luau(property = "Position")]
    fn part_position(part: Handle) -> Vec3;
}
```

`extern "luau"` items map to a property get/set, a method call, or a global. The emitter converts strings and `Vec3`/`CFrame` between buffer form and Luau form. Event connections take `fn` pointers, and `R.fn_get` turns an index back into a Luau function. Handles are freed explicitly or by `Drop` on an owning wrapper, and handle ids are reused, so a generation counter is a planned addition before this is safe against use-after-free.

## 8. Standard library

- `core`: unchanged, except `usize` width is a per-target constant.
- `alloc`: uses `R.alloc` as its global allocator.
- `os`: Linux syscalls replaced with a Luau implementation: stdout/stderr through `print`/`warn` (and `output` on Roblox), time through `os.clock`, no filesystem or threads on `roblox`.
- Threads: not supported at first. Concurrency is coroutines.

## 9. Proofs

Contracts and proofs are about MIR and carry over unchanged. The backend theorem in `compiler/backend/refinement` is about MIR → x86-64 only, so **the Luau generator is trusted, not proved**, and `THREAT_MODEL.md` needs a Luau section. A refinement proof (MIR semantics → Luau semantics) is possible later, and the runtime is small and written to be specifiable, but that is future work and not promised. Host code (Roblox APIs) is foreign code and is outside the guarantee, the same as Rattle's existing FFI.

## 10. What is verified

| Claim | Status |
|---|---|
| Runtime 64-bit arithmetic (add, sub, mul, div/rem signed and unsigned, shifts, compare, string conversion) matches Python bigints | **Tested**: ~15,600 generated vectors, `tests/run.sh` |
| Allocator, shadow stack, memmove, function table, handles, panic/catch | **Tested** with unit tests |
| Running on real Luau | **Not tested.** Tests run on Lua 5.4 with `tests/polyfill.lua` emulating `buffer`/`bit32` and forcing doubles. A Luau binary couldn't be obtained in the authoring environment. |
| Everything about the code generator | **Not written** |

Facts to confirm against the pinned Luau version before relying on them:

- Per-function limits on locals, registers, upvalues and constants.
- Maximum `buffer` size (believed 1 GiB) and whether `buffer.copy` is memmove for overlapping ranges (the runtime assumes so).
- `bit32` results are unsigned in `[0, 2^32)` and shifts of 32 or more give 0 (the polyfill and runtime assume so).
- `--!native` performance on the emitted loops.

## 11. Plan

1. **Now:** runtime library and tests (done). Run `tests/run.sh` on real Luau too.
2. Build `rattle` on a big enough machine (`rattle/README.md`), and check that `rattle bodies` can dump MIR for a small crate.
3. Hand-write the target Luau for 5 tiny programs (arithmetic, loop, struct, `Vec`, trait object) from their MIR, as the codegen's golden tests.
4. Implement `codegen/luau` for scalar MIR: straight-line code, branches, loops, calls, 64-bit pairs.
5. Memory operations, `alloc`, the `os` shim, then `core`/`alloc` compile end to end.
6. Stackifier and the dispatch fallback; function splitting.
7. `roblox` bindings crate.
8. Native mode for safe code; benchmarks against buffer mode.

## 12. Open questions

- 32-bit `usize` changes `core` layouts. How many places in `library/` assume 64?
- Should `i64` also have a native-double fast path when ranges are proven small by contracts?
- How do Roblox bindings represent `Instance` lifetimes safely (generation-checked handles vs. a weak table)?
- The "other project" connection (to be discussed) may change which host APIs the backend needs.
