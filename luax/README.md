# LuaX

A small Rust-like language that compiles to readable Luau (and plain Lua), with a
type checker. You write Rust-style code; the compiler rejects the mistakes that
Lua and Luau let through silently.

```rust
enum Shape { Circle(float), Rect { w: float, h: float }, Empty }

fn area(s: &Shape) -> float {
    match s {
        Shape::Circle(r) => 3.14 * r * r,
        Shape::Rect { w, h } => w * h,
        // forgetting `Empty` is a compile error: `Shape::Empty` not covered
    }
}
```

## Why

These are the Lua/Luau mistakes it turns into compile errors (each has a test in
`tests/err/`):

| In Lua | In LuaX |
|---|---|
| `nil` where a value was expected | `Option<T>`; using it as `T` is a type error |
| Typo in a variable name creates a global | `cannot find value `totl`... did you mean `total`` |
| `if n then` is true for `0` | conditions must be `bool` |
| `1 + "2"`, int/float mixing | type errors, with a hint to use `as float` |
| Missing case in an `if`/`elseif` chain | `match` must be exhaustive, and names the missing case |
| Out-of-range `t[i]` quietly gives `nil` | bounds-checked: panics with `index out of bounds: the len is 3 but the index is 5` |
| `x / 0` gives `inf`/`nan` | panics: `attempt to divide by zero` |
| Unexpected mutation | bindings are immutable unless `let mut`; `&self` methods can't mutate |
| Wrong argument count/type, unknown field or method | compile errors, with "did you mean" hints |
| 0- vs 1-based indexing | `Vec` is 0-based like Rust; the compiler handles the offset |

## Use

```sh
cargo build --release              # needs only a Rust toolchain; no dependencies
luax build game.lx -o game.luau    # Luau output (default)
luax build a.lx b.lx -o out.luau   # several files = one program
luax build game.lx --lib           # export `pub fn`s as a module (`return { ... }`)
luax check game.lx                 # type-check only
luax build game.lx --target lua54  # plain Lua 5.4, used by the tests
```

Programs run `main()`. With `--lib`, `pub fn` and `pub` methods are returned in a
table instead. Unused functions are not emitted.

## The language

LuaX is a Rust dialect, not Rust. What exists:

- Types: `int` (also `i32`, `i64`, `u8`, `usize`, ... all the same), `float` (`f32`, `f64`), `bool`, `str` (`String`, `&str`, `char`), `()`, tuples, `Vec<T>`, `HashMap<K, V>` (keys `int`/`str`/`bool`), `Option<T>`, `Result<T, E>`, `fn(A) -> B`, your own `struct`/`enum` (generic too).
- `let` / `let mut`, shadowing, `const`, `if`/`else` and `match` as expressions, `while`, `loop`, `for` over ranges / `Vec` / `HashMap`, `break`, `continue`, `return`, `?`, closures, `as` casts between `int`/`float`/`bool`.
- Patterns: literals, ranges (`1..=5`), tuples, enum variants, struct patterns, `|` alternatives, guards, `if let`, `while let`.
- `impl` blocks with `&self` / `&mut self` / `self` methods and associated functions; generics with type inference.
- Macros: `println!`, `print!`, `eprintln!`, `format!`, `panic!`, `assert!`, `assert_eq!`, `assert_ne!`, `vec![..]`, `vec![x; n]`, `unreachable!`, `todo!`. Format specs: `{}`, `{:?}`, `{:.N}`, `{name}`.
- `&` and `&mut` are accepted and mostly transparent (see below).

### How values map to Lua

| LuaX | Lua |
|---|---|
| `int`, `float` | number (doubles: `int` is exact up to 2^53, no overflow wrapping) |
| `str` | string (byte length, like Rust; `to_upper`/`to_lower` are ASCII-only) |
| `struct` | table `{x = 1, y = 2}` |
| `enum` variant | `{tag = "Circle", 2.0}` / `{tag = "Rect", w = 1, h = 2}`; unit variants are shared constants |
| tuple | `{a, b}` |
| `Vec<T>` | `{n = 3, a, b, c}` (explicit length, so holes are safe) |
| `HashMap` | `{n = 0, d = {}}` |
| `Option<T>` | `Some(x)` = `{tag = "Some", x}`, `None` = shared `{tag = "None"}` (never `nil`) |
| `()` | `nil` |

So Luau code can read LuaX data directly. Exported functions take and return these shapes.

### Not supported (yet)

Be aware of these before relying on it:

- **No traits**, no `impl Trait for T`, no generic bounds (`T: Display`), no trait objects. Generic values only support `clone`, `==`, and being passed around.
- **No borrow checker and no moves.** Structs, `Vec`s and `HashMap`s are shared references in Lua, so `let b = a;` aliases. Rust would forbid using `a` afterwards; LuaX does not check this. Use `.clone()` when you need a copy.
- `&mut` to a number, bool or string (`fn f(n: &mut int)`) is rejected, because Lua passes them by value. Return the new value, or put it in a struct. String mutators like `s.push_str(..)` work on a variable or field (they compile to `s = s .. x`).
- No modules or `use` (use several files), no items inside function bodies, no lifetimes, no `let ... else`, no labeled breaks, no `break` with a value, no struct update `..base`, no turbofish `::<T>`, no tuple structs, no `impl Display`, no bit operators.
- Iterator adapters (`map`, `filter`, `enumerate`, `zip`, `rev`, ...) are **eager** and return a `Vec`. `iter()`/`collect()` are no-ops. There is no `iter_mut` and no `HashMap::entry`.
- Float math: `sqrt`, `powf`, `sin`, `cos`, `tan`, `atan2` (call as `y.atan2(x)`), `asin`, `acos`, `ln`, `exp`, `floor`, `ceil`, `round`, `abs`, `min`, `max`, `clamp`.
- `Vec::sort`/`max`/`min`/`sum` exist for `int`, `float` (and `sort` for `str`); use `sort_by(|a, b| a < b)` for anything else.
- Integer overflow is not modeled; floats print like Rust (`{}` / `{:?}`) but very large/small values may differ in edge cases.
- Top level is limited to ~190 definitions (Lua's 200-locals limit), checked at compile time.

## Calling Luau / Roblox APIs

Host values are declared as opaque types, and each host call is a one-line
template on an `extern fn` (`$0` is the receiver or first argument):

```rust
extern type Instance;
impl Instance {
    #[lua = "Instance.new($0)"]            extern fn new(class_name: str) -> Instance;
    #[lua = "$0:Destroy()"]                extern fn destroy(&self);
    #[lua = "$0.Name"]                     extern fn name(&self) -> str;
    #[lua = "$0:FindFirstChild($1)"] #[nilable]
                                           extern fn find_first_child(&self, n: str) -> Option<Instance>;
}
```

`#[nilable]` converts a Lua `nil` result into `Option`. An `extern fn` without a
template calls a Lua global of the same name. `lib/roblox.lx` is a starter set of
bindings; compile it together with your program: `luax build lib/roblox.lx game.lx`.

## Tests

```sh
tests/run.sh          # 47 tests; needs Rust, gcc and liblua5.4 (apt install liblua5.4-0)
tests/run.sh --bless  # rewrite expected outputs (review the diff!)
```

- `tests/ok/` programs whose output was checked by hand against Rust's semantics.
- `tests/err/` programs that must be rejected, with the expected first error line.
- `tests/panic/` programs that must fail at run time with a given message.
- `tests/host/` host-binding tests against a fake Roblox API.

## Status and honesty

- Everything is tested on **Lua 5.4**. The `--target luau` output differs only in using `continue` instead of `goto` (and is otherwise the same code), but **it has not been run on a real Luau VM or in Roblox Studio**, and `lib/roblox.lx` has only been exercised against the fake host in `tests/host/`.
- The type checker is new. A program it accepts is not guaranteed correct, and it can reject valid Rust-like code that uses the unsupported features above. If the generated Lua ever behaves differently from the LuaX source, that is a compiler bug; please add a test to `tests/ok/`.

## Layout

| File | Role |
|---|---|
| `src/lexer.rs`, `parser.rs`, `ast.rs` | Source to syntax tree (`if let`/`while let` are desugared to `match`) |
| `src/check.rs`, `types.rs`, `exhaust.rs` | Name resolution, inference (unification), mutability, exhaustiveness (Maranget) |
| `src/codegen.rs` | Typed tree to Lua; lifts `match`/`?`/blocks out of expressions while keeping evaluation order |
| `src/prelude.lx` | `Option`, `Result`, `Range` and the `Vec`/`HashMap`/`str`/number methods, written in LuaX |
| `src/runtime.lua` | The Lua helpers the prelude's `extern fn`s need; only the ones used are emitted |
