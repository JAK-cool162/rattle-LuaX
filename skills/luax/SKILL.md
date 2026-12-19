---
name: luax
description: Write Luau or Lua code by writing LuaX (.lx), a Rust-like language that compiles to Luau with a type checker. Use for any Luau/Lua/Roblox scripting task in this repo where correctness matters. LuaX catches nil errors, typos, missing cases, bad indexing and mutation mistakes at compile time.
---

# Writing Luau through LuaX

LuaX is in `luax/`. You write Rust-style code; `luax` type-checks it and emits
readable Luau. Prefer it over hand-written Lua: the checker catches the mistakes
Lua lets through. Read `luax/README.md` for the full language and its limits.

## Workflow

1. Build once: `cd luax && cargo build --release` (binary: `luax/target/release/luax`).
2. Write `thing.lx`. Check it: `luax check thing.lx` (add `lib/roblox.lx` first for Roblox code).
3. Fix every error. The messages name the problem and often a fix.
4. Compile: `luax build thing.lx -o thing.luau` (`--lib` for a module of `pub fn`s).
5. Run or test the result. Plain Lua 5.4 can run `--target lua54` output; Luau and Roblox output has not been run by the tests, so say so when you can't run it.

## Write it like Rust, with these differences

- Types: `int`, `float`, `bool`, `str`, `Vec<T>`, `HashMap<K, V>` (keys `int`/`str`/`bool`), `Option<T>`, `Result<T, E>`, tuples, `fn(A) -> B`. Rust names such as `i32`, `f64`, `String`, `&str` are accepted aliases.
- No `nil`: use `Option`. Handle it with `match`, `if let`, `?`, `unwrap_or`, `map`.
- No traits, no `use`/`mod`, no lifetimes, no `impl Display`. No trait bounds on generics.
- `&`/`&mut` are accepted, but `&mut` to `int`/`float`/`bool`/`str` is an error: return the new value or hold it in a struct.
- No move/borrow checking: `let b = a;` aliases a struct or `Vec`. Use `.clone()` for a copy.
- Iterator adapters are eager and give a `Vec`: `v.iter().map(|x| x * 2).collect()`, `.filter`, `.fold`, `.enumerate()`, `.zip`, `.rev()`. Sort with `v.sort()` (`int`/`float`/`str`) or `v.sort_by(|a, b| a.k < b.k)`.
- Strings: `s.len()`, `.contains`, `.split`, `.trim`, `.replace`, `.parse_int()`, `.parse_float()`, `format!("{} {:?} {:.2}", a, b, c)`, `push_str` on a `let mut` variable.
- `println!` prints with a newline. Panics are Luau errors.

## Common compile errors and what they mean

| Error | Fix |
|---|---|
| `expected int, found Option<int>` | You forgot to handle the `None` case: `match`, `.unwrap_or(d)`, or `?` |
| `non-exhaustive match: X not covered` | Add that arm or `_ =>` |
| `cannot assign to x, as it is not declared as mutable` | `let mut x` |
| `cannot apply * to int and float` | `x as float` |
| `expected bool, found int` | Write the comparison: `n != 0` |
| `type annotations needed` | `let v: Vec<int> = Vec::new();` |
| `&mut int is not supported` | Return the new value or wrap it in a struct |
| `no method named ... found for type` | Check the method name; check `luax/src/prelude.lx` for what exists |

## Calling host APIs (Roblox)

Declare opaque types and one-line templates (see `luax/README.md`, `luax/lib/roblox.lx`):

```rust
extern type Instance;
impl Instance {
    #[lua = "$0:Destroy()"] extern fn destroy(&self);
}
```

A wrong template is only caught at run time, so keep each one small and test it.
Add missing Roblox API bindings to a project file rather than editing `lib/roblox.lx`
unless asked.

## Adding to LuaX itself

Library methods live in `luax/src/prelude.lx` (write them in LuaX when possible; use
`extern fn` plus a function in `luax/src/runtime.lua` only for primitives). Add a test
to `luax/tests/` (`ok/` with an `.out` you verified by hand, `err/` for a new check,
`panic/` for a run-time failure) and run `luax/tests/run.sh`.
