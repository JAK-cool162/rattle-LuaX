-- Minimal Lua 5.4 stand-ins for Luau's `buffer` and `bit32` libraries, so the
-- runtime can be unit-tested without a Luau binary. Numbers are forced to
-- floats to mimic Luau, where every number is a double. This checks the
-- runtime's logic. It does not replace running it on real Luau.

local M = 0xFFFFFFFF

-- math.floor returns an integer subtype in Lua 5.4. Luau has only doubles.
local floor = math.floor
math.floor = function(x) return floor(x) + 0.0 end

bit32 = {}
local function u(x) return math.tointeger(x) or error("bit32: non-integer " .. tostring(x)) end
function bit32.band(a, ...) a = u(a) & M; for _, b in ipairs({ ... }) do a = a & u(b) end; return (a & M) + 0.0 end
function bit32.bor(a, ...) a = u(a) & M; for _, b in ipairs({ ... }) do a = a | u(b) end; return (a & M) + 0.0 end
function bit32.bxor(a, ...) a = u(a) & M; for _, b in ipairs({ ... }) do a = a ~ u(b) end; return (a & M) + 0.0 end
function bit32.bnot(a) return (~u(a) & M) + 0.0 end
local function rshift(x, n)
  x = u(x) & M; n = u(n)
  if n < 0 then return bit32.lshift(x, -n) end
  if n >= 32 then return 0.0 end
  return (x >> n) + 0.0
end
function bit32.rshift(x, n) return rshift(x, n) end
function bit32.lshift(x, n)
  x = u(x) & M; n = u(n)
  if n < 0 then return rshift(x, -n) end
  if n >= 32 then return 0.0 end
  return ((x << n) & M) + 0.0
end
function bit32.arshift(x, n)
  x = u(x) & M; n = u(n)
  if n < 0 then return bit32.lshift(x, -n) end
  if x >= 0x80000000 then
    if n >= 32 then return M + 0.0 end
    return (((x - 0x100000000) // (1 << n)) & M) + 0.0
  end
  if n >= 32 then return 0.0 end
  return (x >> n) + 0.0
end

-- buffer: sparse little-endian byte store; out-of-range access errors.
buffer = {}
local function check(b, off, n)
  off = u(off)
  if off < 0 or off + n > b.n then error("buffer access out of bounds", 3) end
  return off
end
local function rd(b, off, n, fmt)
  off = check(b, off, n)
  local t, bytes = b.bytes, {}
  for i = 1, n do bytes[i] = t[off + i] or 0 end
  return (string.unpack(fmt, string.char(table.unpack(bytes)))) + 0.0
end
local function wr(b, off, n, fmt, v)
  off = check(b, off, n)
  local s, t = string.pack(fmt, v), b.bytes
  for i = 1, n do t[off + i] = s:byte(i) end
end
function buffer.create(n) return { n = u(n), bytes = {} } end
function buffer.len(b) return b.n end
for name, spec in pairs({
  i8 = { 1, "<i1" }, u8 = { 1, "<I1" }, i16 = { 2, "<i2" }, u16 = { 2, "<I2" },
  i32 = { 4, "<i4" }, u32 = { 4, "<I4" }, f32 = { 4, "<f" }, f64 = { 8, "<d" },
}) do
  buffer["read" .. name] = function(b, off) return rd(b, off, spec[1], spec[2]) end
  buffer["write" .. name] = function(b, off, v) wr(b, off, spec[1], spec[2], v) end
end
function buffer.readstring(b, off, n)
  off = check(b, off, n)
  local out = {}
  for i = 1, n do out[i] = string.char(b.bytes[off + i] or 0) end
  return table.concat(out)
end
function buffer.writestring(b, off, s, n)
  n = n or #s
  off = check(b, off, n)
  for i = 1, n do b.bytes[off + i] = s:byte(i) end
end
function buffer.fill(b, off, value, n)
  n = n or (b.n - off)
  off = check(b, off, n)
  for i = 1, n do b.bytes[off + i] = value end
end
-- memmove semantics, as in Luau.
function buffer.copy(dst, doff, src, soff, n)
  soff = soff or 0
  n = n or (src.n - soff)
  soff = check(src, soff, n)
  doff = check(dst, doff, n)
  local tmp = {}
  for i = 1, n do tmp[i] = src.bytes[soff + i] or 0 end
  for i = 1, n do dst.bytes[doff + i] = tmp[i] end
end
