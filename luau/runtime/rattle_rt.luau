-- Rattle -> Luau runtime (rattle_rt)
--
-- Support library for code emitted by the Luau backend (see ../DESIGN.md).
-- Works on plain Luau and on Roblox. It uses only `buffer`, `bit32`, `math`
-- and `string`, and it avoids Luau-only syntax so the unit tests can also run
-- it on Lua 5.4 with a polyfill (tests/polyfill.lua).
--
-- Conventions
--   * Every Luau number is a double, so all integer arithmetic below keeps
--     its intermediate values exactly representable (< 2^53).
--   * i8/i16/i32 are signed Luau numbers; u8/u16/u32/usize/pointers are
--     unsigned Luau numbers. bool is 0/1 in memory.
--   * 64-bit integers are PAIRS of unsigned 32-bit numbers (lo, hi). The
--     backend keeps them in two locals and passes/returns them as two values.
--   * Memory is one fixed-size `buffer` (R.mem). A pointer is a byte offset
--     into it; 0 is null. The buffer never moves, so generated code may cache
--     `local mem = R.mem` once.
--   * Fatal errors raise Luau errors; a Rattle `panic!` raises a PanicError.

local band, bor, bxor, bnot = bit32.band, bit32.bor, bit32.bxor, bit32.bnot
local lshift, rshift, arshift = bit32.lshift, bit32.rshift, bit32.arshift
local floor = math.floor

local b_create, b_copy, b_fill, b_len =
  buffer.create, buffer.copy, buffer.fill, buffer.len
local rd_u8, wr_u8 = buffer.readu8, buffer.writeu8
local rd_u32, wr_u32 = buffer.readu32, buffer.writeu32
local rd_f32, wr_f32 = buffer.readf32, buffer.writef32

local TWO32 = 4294967296.0
local TWO31 = 2147483648.0
local MASK32 = 4294967295.0

local R = {}

----------------------------------------------------------------------------
-- 8/16/32-bit integers
----------------------------------------------------------------------------

function R.wrap_i8(x) return (x + 128) % 256 - 128 end
function R.wrap_u8(x) return x % 256 end
function R.wrap_i16(x) return (x + 32768) % 65536 - 32768 end
function R.wrap_u16(x) return x % 65536 end
function R.wrap_i32(x) return (x + TWO31) % TWO32 - TWO31 end
function R.wrap_u32(x) return x % TWO32 end

-- Full 32x32 -> 64 unsigned product as (lo, hi). Exact: every partial
-- product is below 2^32 and every sum below 2^34.
local function mul32_full(a, b)
  local a0, a1 = band(a, 0xFFFF), rshift(a, 16)
  local b0, b1 = band(b, 0xFFFF), rshift(b, 16)
  local mid = a1 * b0 + a0 * b1
  local t = a0 * b0 + (mid % 65536) * 65536
  local lo = t % TWO32
  return lo, a1 * b1 + floor(mid / 65536) + floor(t / TWO32)
end
R.mul32_full = mul32_full

-- Low 32 bits of a*b; the operands may be signed or unsigned. Result is u32.
local function mul_u32(a, b)
  a, b = a % TWO32, b % TWO32
  local a0, a1 = band(a, 0xFFFF), rshift(a, 16)
  local b0, b1 = band(b, 0xFFFF), rshift(b, 16)
  return (a0 * b0 + ((a1 * b0 + a0 * b1) % 65536) * 65536) % TWO32
end
R.mul_u32 = mul_u32
function R.mul_i32(a, b) return (mul_u32(a, b) + TWO31) % TWO32 - TWO31 end

local function trunc_div(a, b)
  local q = a / b
  if q >= 0 then return floor(q) end
  return -floor(-q)
end

-- Division and remainder trap like Rust does.
function R.div_i32(a, b)
  if b == 0 then error("attempt to divide by zero", 2) end
  if a == -TWO31 and b == -1 then error("attempt to divide with overflow", 2) end
  return trunc_div(a, b)
end
function R.rem_i32(a, b)
  if b == 0 then error("attempt to calculate the remainder with a divisor of zero", 2) end
  if b == -1 then return 0 end
  return a - trunc_div(a, b) * b
end
function R.div_u32(a, b)
  if b == 0 then error("attempt to divide by zero", 2) end
  return floor(a / b)
end
function R.rem_u32(a, b)
  if b == 0 then error("attempt to calculate the remainder with a divisor of zero", 2) end
  return a - floor(a / b) * b
end

-- Rust `as f32`: round a double to the nearest single.
local f32_scratch = b_create(4)
function R.f32_round(x)
  wr_f32(f32_scratch, 0, x)
  return rd_f32(f32_scratch, 0)
end

----------------------------------------------------------------------------
-- 64-bit integers as (lo, hi) pairs of u32
----------------------------------------------------------------------------

local function add64(al, ah, bl, bh)
  local lo = al + bl
  local carry = 0
  if lo >= TWO32 then lo = lo - TWO32; carry = 1 end
  return lo, (ah + bh + carry) % TWO32
end
R.add64 = add64

local function sub64(al, ah, bl, bh)
  local lo = al - bl
  local borrow = 0
  if lo < 0 then lo = lo + TWO32; borrow = 1 end
  return lo, (ah - bh - borrow) % TWO32
end
R.sub64 = sub64

local function neg64(l, h) return sub64(0, 0, l, h) end
R.neg64 = neg64

function R.mul64(al, ah, bl, bh)
  local lo, hi = mul32_full(al, bl)
  return lo, (hi + mul_u32(al, bh) + mul_u32(ah, bl)) % TWO32
end

function R.and64(al, ah, bl, bh) return band(al, bl), band(ah, bh) end
function R.or64(al, ah, bl, bh) return bor(al, bl), bor(ah, bh) end
function R.xor64(al, ah, bl, bh) return bxor(al, bl), bxor(ah, bh) end
function R.not64(l, h) return bnot(l), bnot(h) end

-- Shifts take n in 0..63; the backend masks the count first when it needs to.
function R.shl64(l, h, n)
  if n == 0 then return l, h end
  if n < 32 then return lshift(l, n), bor(lshift(h, n), rshift(l, 32 - n)) end
  return 0, lshift(l, n - 32)
end
function R.shr64(l, h, n)
  if n == 0 then return l, h end
  if n < 32 then return bor(rshift(l, n), lshift(h, 32 - n)), rshift(h, n) end
  return rshift(h, n - 32), 0
end
function R.sar64(l, h, n)
  if n == 0 then return l, h end
  local sign = (h >= TWO31) and MASK32 or 0
  if n < 32 then return bor(rshift(l, n), lshift(h, 32 - n)), arshift(h, n) end
  return arshift(h, n - 32), sign
end

function R.eq64(al, ah, bl, bh) return al == bl and ah == bh end
local function ult64(al, ah, bl, bh) return ah < bh or (ah == bh and al < bl) end
R.ult64 = ult64
function R.slt64(al, ah, bl, bh)
  return ult64(al, bxor(ah, 0x80000000), bl, bxor(bh, 0x80000000))
end

-- Unsigned division by a 32-bit divisor, one 16-bit limb at a time. Every
-- intermediate is below 2^48, so the double division floors correctly.
local function udivmod64_32(al, ah, d)
  local r = rshift(ah, 16)
  local q3 = floor(r / d); r = r - q3 * d
  local cur = r * 65536 + band(ah, 0xFFFF)
  local q2 = floor(cur / d); r = cur - q2 * d
  cur = r * 65536 + rshift(al, 16)
  local q1 = floor(cur / d); r = cur - q1 * d
  cur = r * 65536 + band(al, 0xFFFF)
  local q0 = floor(cur / d); r = cur - q0 * d
  return q1 * 65536 + q0, q3 * 65536 + q2, r, 0
end

-- Returns quotient lo, quotient hi, remainder lo, remainder hi.
local function udivmod64(al, ah, bl, bh)
  if bh == 0 then
    if bl == 0 then error("attempt to divide by zero", 2) end
    return udivmod64_32(al, ah, bl)
  end
  if ult64(al, ah, bl, bh) then return 0, 0, al, ah end
  -- Divisor >= 2^32: plain shift-and-subtract.
  local ql, qh, rl, rh = 0, 0, 0, 0
  for i = 63, 0, -1 do
    local bit
    if i >= 32 then bit = band(rshift(ah, i - 32), 1) else bit = band(rshift(al, i), 1) end
    local carry = rshift(rh, 31)
    rh = bor(lshift(rh, 1), rshift(rl, 31))
    rl = bor(lshift(rl, 1), bit)
    if carry == 1 or not ult64(rl, rh, bl, bh) then
      rl, rh = sub64(rl, rh, bl, bh)
      if i >= 32 then qh = bor(qh, lshift(1, i - 32)) else ql = bor(ql, lshift(1, i)) end
    end
  end
  return ql, qh, rl, rh
end
R.udivmod64 = udivmod64

function R.udiv64(al, ah, bl, bh)
  local ql, qh = udivmod64(al, ah, bl, bh)
  return ql, qh
end
function R.urem64(al, ah, bl, bh)
  local _, _, rl, rh = udivmod64(al, ah, bl, bh)
  return rl, rh
end

-- Signed division truncates toward zero; the remainder takes the sign of
-- the dividend. i64::MIN / -1 traps like Rust.
local function sdivmod64(al, ah, bl, bh)
  local an, bn = ah >= TWO31, bh >= TWO31
  if an then al, ah = neg64(al, ah) end
  if bn then bl, bh = neg64(bl, bh) end
  local ql, qh, rl, rh = udivmod64(al, ah, bl, bh)
  if an and bn and ql == 0 and qh == TWO31 then
    error("attempt to divide with overflow", 2)
  end
  if an ~= bn then ql, qh = neg64(ql, qh) end
  if an then rl, rh = neg64(rl, rh) end
  return ql, qh, rl, rh
end
R.sdivmod64 = sdivmod64

function R.sdiv64(al, ah, bl, bh)
  local ql, qh = sdivmod64(al, ah, bl, bh)
  return ql, qh
end
function R.srem64(al, ah, bl, bh)
  local _, _, rl, rh = sdivmod64(al, ah, bl, bh)
  return rl, rh
end

-- Conversions.
function R.i32_to_i64(x)
  if x < 0 then return x + TWO32, MASK32 end
  return x, 0
end
function R.u64_to_f64(l, h) return h * TWO32 + l end
function R.i64_to_f64(l, h)
  if h >= TWO31 then return (h - TWO32) * TWO32 + l end
  return h * TWO32 + l
end
-- Rust `as`: truncate toward zero, saturate, NaN -> 0.
local function f64_to_u64(x)
  if x ~= x or x <= 0 then return 0, 0 end
  if x >= 18446744073709551616.0 then return MASK32, MASK32 end
  x = floor(x)
  local hi = floor(x / TWO32)
  return x - hi * TWO32, hi
end
R.f64_to_u64 = f64_to_u64
function R.f64_to_i64(x)
  if x ~= x then return 0, 0 end
  if x >= 9223372036854775808.0 then return MASK32, 0x7FFFFFFF end
  if x <= -9223372036854775808.0 then return 0, 0x80000000 end
  if x >= 0 then return f64_to_u64(x) end
  return neg64(f64_to_u64(-x))
end

-- Decimal strings, for printing and for tests.
local function u64_tostring(l, h)
  if h == 0 then return string.format("%d", l) end
  local parts, n = {}, 0
  while l ~= 0 or h ~= 0 do
    local r
    l, h, r = udivmod64_32(l, h, 1000000000)
    n = n + 1
    parts[n] = r
  end
  local out = { string.format("%d", parts[n]) }
  for i = n - 1, 1, -1 do out[#out + 1] = string.format("%09d", parts[i]) end
  return table.concat(out)
end
R.u64_tostring = u64_tostring
function R.i64_tostring(l, h)
  if h >= TWO31 then
    local nl, nh = neg64(l, h)
    return "-" .. u64_tostring(nl, nh)
  end
  return u64_tostring(l, h)
end

----------------------------------------------------------------------------
-- Linear memory: [0,32) reserved | heap -> ... | <- stack
----------------------------------------------------------------------------

local HEAP_START = 32
local MAX_ALIGN = 16
local SMALL_MAX = 1024 -- exact 16-byte classes up to here, powers of two above

local mem, size, heap_top, heap_limit, sp
local free = {}
local live_bytes = 0

-- Initialise memory. Defaults: 16 MiB heap and 1 MiB stack. Luau limits a
-- buffer to 1 GiB. Calling it again starts over with a fresh buffer.
function R.init(heap_bytes, stack_bytes)
  heap_bytes = heap_bytes or 16 * 1024 * 1024
  stack_bytes = stack_bytes or 1024 * 1024
  heap_limit = HEAP_START + heap_bytes - heap_bytes % 16
  size = heap_limit + stack_bytes - stack_bytes % 16
  mem = b_create(size)
  R.mem = mem
  heap_top = HEAP_START
  sp = size
  free = {}
  live_bytes = 0
  return mem
end

local function classify(n)
  if n <= SMALL_MAX then
    local k = floor((n + 15) / 16)
    return k, k * 16
  end
  local k, s = 11, 2048
  while s < n do s = s * 2; k = k + 1 end
  return 1000 + k, s
end

-- Allocate `n` bytes, 16-byte aligned. A zero-size request returns a
-- dangling non-null pointer equal to the alignment, as Rust expects.
function R.alloc(n, align)
  align = align or 1
  if align > MAX_ALIGN then error("rattle: alignment above 16 is not supported", 2) end
  if n == 0 then return align end
  local key, rsize = classify(n)
  local p = free[key]
  if p then
    local nxt = rd_u32(mem, p)
    free[key] = (nxt ~= 0) and nxt or nil
  else
    p = heap_top
    if p + rsize > heap_limit then error("rattle: out of memory", 2) end
    heap_top = p + rsize
  end
  live_bytes = live_bytes + rsize
  return p
end

function R.alloc_zeroed(n, align)
  local p = R.alloc(n, align)
  if n > 0 then b_fill(mem, p, 0, n) end
  return p
end

function R.dealloc(p, n, align)
  if n == 0 then return end
  local key, rsize = classify(n)
  wr_u32(mem, p, free[key] or 0)
  free[key] = p
  live_bytes = live_bytes - rsize
end

function R.realloc(p, old_n, align, new_n)
  if old_n == 0 then return R.alloc(new_n, align) end
  if new_n == 0 then R.dealloc(p, old_n, align); return align or 1 end
  local ok, os = classify(old_n)
  local nk, ns = classify(new_n)
  if ok == nk then
    live_bytes = live_bytes - os + ns
    return p
  end
  local q = R.alloc(new_n, align)
  b_copy(mem, q, mem, p, old_n < new_n and old_n or new_n)
  R.dealloc(p, old_n, align)
  return q
end

function R.heap_used() return live_bytes end
function R.heap_high_water() return heap_top - HEAP_START end

-- Shadow stack for locals whose address is taken. A function that needs
-- one saves sp on entry and restores it on every exit.
function R.stack_enter() return sp end
function R.stack_alloc(n, align)
  align = align or 1
  local p = sp - n
  p = p - p % (align > 1 and align or 1)
  if p < heap_limit then error("rattle: stack overflow", 2) end
  sp = p
  return p
end
function R.stack_leave(saved) sp = saved end

-- Raw memory operations. copy has memmove semantics.
function R.memcpy(dst, src, n) if n > 0 then b_copy(mem, dst, mem, src, n) end end
R.memmove = R.memcpy
function R.memset(dst, byte, n) if n > 0 then b_fill(mem, dst, byte, n) end end
function R.memcmp(a, b, n)
  local i = 0
  while i + 4 <= n and rd_u32(mem, a + i) == rd_u32(mem, b + i) do i = i + 4 end
  while i < n do
    local x, y = rd_u8(mem, a + i), rd_u8(mem, b + i)
    if x ~= y then return x - y end
    i = i + 1
  end
  return 0
end

function R.load64(p) return rd_u32(mem, p), rd_u32(mem, p + 4) end
function R.store64(p, lo, hi) wr_u32(mem, p, lo); wr_u32(mem, p + 4, hi) end

function R.write_string(p, s) buffer.writestring(mem, p, s) end
function R.read_string(p, n) return buffer.readstring(mem, p, n) end
-- Copy a Luau string into freshly allocated memory; returns ptr, len.
function R.static_string(s)
  local n = #s
  local p = R.alloc(n, 1)
  if n > 0 then buffer.writestring(mem, p, s) end
  return p, n
end

----------------------------------------------------------------------------
-- Function pointers and host objects live outside the buffer, so Rattle
-- sees them as small integers: an index into a table. 0 is null.
----------------------------------------------------------------------------

local fns, nfns = {}, 0
function R.fn_register(f) nfns = nfns + 1; fns[nfns] = f; return nfns end
function R.fn_get(i) return fns[i] end

local handles, free_handles, nhandles = {}, {}, 0
function R.handle_new(obj)
  local id = table.remove(free_handles)
  if id == nil then nhandles = nhandles + 1; id = nhandles end
  handles[id] = obj
  return id
end
function R.handle_get(id) return handles[id] end
function R.handle_free(id)
  handles[id] = nil
  free_handles[#free_handles + 1] = id
end

----------------------------------------------------------------------------
-- Panics
----------------------------------------------------------------------------

local PanicError = {}
PanicError.__index = PanicError
PanicError.__tostring = function(self) return "rattle panic: " .. self.message end
R.PanicError = PanicError

function R.panic(message) error(setmetatable({ message = message }, PanicError), 0) end

-- catch_unwind: returns true, results... or false, message. Only Rattle
-- panics are caught; other errors are rethrown.
local function finish_catch(ok, ...)
  if ok then return true, ... end
  local e = ...
  if getmetatable(e) == PanicError then return false, e.message end
  error(e, 0)
end
function R.catch(f, ...) return finish_catch(pcall(f, ...)) end

R.init()
return R
