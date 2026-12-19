-- Unit tests for runtime/rattle_rt.luau, run on Lua 5.4 via the polyfill.
local dir = os.getenv("LUAU_DIR") or ".."
dofile(dir .. "/tests/polyfill.lua")
local R = dofile(dir .. "/runtime/rattle_rt.luau")
local vectors = dofile(dir .. "/tests/vectors.lua")

local passed, failed = 0, 0
local function test(name, f)
  local ok, err = pcall(f)
  if ok then passed = passed + 1
  else failed = failed + 1; print("FAIL " .. name .. ": " .. tostring(err)) end
end
local function eq(got, want, what)
  if got ~= want then error(("%s: got %s, want %s"):format(what or "value", tostring(got), tostring(want)), 2) end
end
local function raises(f, pattern)
  local ok, err = pcall(f)
  if ok then error("expected an error matching " .. pattern, 2) end
  if not tostring(err):find(pattern, 1, true) then error("wrong error: " .. tostring(err), 2) end
end

-- 64-bit vectors generated from Python bigints.
local fns2 = {
  add = R.add64, sub = R.sub64, mul = R.mul64, ["and"] = R.and64, ["or"] = R.or64, xor = R.xor64,
  udiv = R.udiv64, urem = R.urem64, sdiv = R.sdiv64, srem = R.srem64,
}
local counts = {}
test("vectors", function()
  for i, v in ipairs(vectors) do
    local op = v.op
    counts[op] = (counts[op] or 0) + 1
    local ctx = ("%s #%d a=(%s,%s)"):format(op, i, tostring(v.al), tostring(v.ah))
    if fns2[op] then
      local lo, hi = fns2[op](v.al, v.ah, v.bl, v.bh)
      eq(lo, v.rl, ctx .. " lo b=" .. tostring(v.bl) .. "," .. tostring(v.bh))
      eq(hi, v.rh, ctx .. " hi b=" .. tostring(v.bl) .. "," .. tostring(v.bh))
    elseif op == "ult" then eq(R.ult64(v.al, v.ah, v.bl, v.bh), v.r, ctx)
    elseif op == "slt" then eq(R.slt64(v.al, v.ah, v.bl, v.bh), v.r, ctx)
    elseif op == "shl" or op == "shr" or op == "sar" then
      local lo, hi = R[op .. "64"](v.al, v.ah, v.n)
      eq(lo, v.rl, ctx .. " n=" .. v.n .. " lo"); eq(hi, v.rh, ctx .. " n=" .. v.n .. " hi")
    elseif op == "neg" then
      local lo, hi = R.neg64(v.al, v.ah); eq(lo, v.rl, ctx); eq(hi, v.rh, ctx)
    elseif op == "utostr" then eq(R.u64_tostring(v.al, v.ah), v.s, ctx)
    elseif op == "itostr" then eq(R.i64_tostring(v.al, v.ah), v.s, ctx)
    elseif op == "mul32" then
      local lo, hi = R.mul32_full(v.al, v.bl); eq(lo, v.rl, ctx .. " lo"); eq(hi, v.rh, ctx .. " hi")
      eq(R.mul_u32(v.al, v.bl), v.rl, ctx .. " mul_u32")
    else error("unknown op " .. op) end
  end
end)
local total = 0
for _, n in pairs(counts) do total = total + n end
print(("vectors checked: %d"):format(total))
assert(total > 10000, "vector file looks truncated")

test("i32 wrap", function()
  eq(R.wrap_i32(2147483648), -2147483648); eq(R.wrap_i32(-2147483649), 2147483647)
  eq(R.wrap_u32(-1), 4294967295); eq(R.wrap_u32(4294967296), 0)
  eq(R.wrap_i8(200), -56); eq(R.wrap_u8(-1), 255); eq(R.wrap_i16(40000), -25536); eq(R.wrap_u16(-1), 65535)
end)
test("i32 mul wraps like C", function()
  eq(R.mul_i32(65536, 65536), 0); eq(R.mul_i32(-1, -1), 1)
  eq(R.mul_i32(2147483647, 2147483647), 1); eq(R.mul_i32(-2147483648, -1), -2147483648)
  eq(R.mul_i32(123456789, 987654321), -67153019)
end)
test("i32 div/rem truncate toward zero", function()
  eq(R.div_i32(7, 2), 3); eq(R.div_i32(-7, 2), -3); eq(R.div_i32(7, -2), -3); eq(R.div_i32(-7, -2), 3)
  eq(R.rem_i32(7, 2), 1); eq(R.rem_i32(-7, 2), -1); eq(R.rem_i32(7, -2), 1); eq(R.rem_i32(-7, -2), -1)
  eq(R.div_i32(-2147483647, 1), -2147483647); eq(R.rem_i32(-2147483648, -1), 0)
  eq(R.div_u32(4294967295, 2), 2147483647); eq(R.rem_u32(4294967295, 10), 5)
  raises(function() R.div_i32(1, 0) end, "divide by zero")
  raises(function() R.div_i32(-2147483648, -1) end, "overflow")
  raises(function() R.rem_u32(1, 0) end, "divisor of zero")
end)
test("64-bit traps", function()
  raises(function() R.udiv64(1, 0, 0, 0) end, "divide by zero")
  raises(function() R.sdiv64(0, 0x80000000, 0xFFFFFFFF, 0xFFFFFFFF) end, "overflow")
end)
test("conversions", function()
  local lo, hi = R.i32_to_i64(-1); eq(lo, 4294967295); eq(hi, 4294967295)
  lo, hi = R.i32_to_i64(5); eq(lo, 5); eq(hi, 0)
  eq(R.i64_to_f64(0xFFFFFFFF, 0xFFFFFFFF), -1); eq(R.u64_to_f64(0, 1), 4294967296)
  lo, hi = R.f64_to_i64(-3.9); eq(R.i64_tostring(lo, hi), "-3")
  lo, hi = R.f64_to_i64(1e30); eq(R.i64_tostring(lo, hi), "9223372036854775807")
  lo, hi = R.f64_to_i64(-1e30); eq(R.i64_tostring(lo, hi), "-9223372036854775808")
  lo, hi = R.f64_to_i64(0 / 0); eq(lo, 0); eq(hi, 0)
  lo, hi = R.f64_to_u64(-5.0); eq(lo, 0); eq(hi, 0)
  lo, hi = R.f64_to_u64(1e30); eq(R.u64_tostring(lo, hi), "18446744073709551615")
  lo, hi = R.f64_to_u64(4294967296.0 * 3 + 7); eq(lo, 7); eq(hi, 3)
  eq(R.f32_round(0.1), 0.10000000149011612); eq(R.f32_round(16777217), 16777216)
end)

test("alloc: alignment, distinctness, no overlap", function()
  R.init(1 << 20, 1 << 16)
  local ptrs = {}
  for i = 1, 200 do
    local n = 1 + (i * 37) % 3000
    local p = R.alloc(n, 8)
    eq(p % 16, 0, "alignment"); assert(p >= 32, "inside reserved area")
    ptrs[i] = { p = p, n = n }
    R.memset(p, i % 251, n)
  end
  for i, a in ipairs(ptrs) do
    eq(buffer.readu8(R.mem, a.p), i % 251, "first byte " .. i)
    eq(buffer.readu8(R.mem, a.p + a.n - 1), i % 251, "last byte " .. i)
  end
  table.sort(ptrs, function(x, y) return x.p < y.p end)
  for i = 2, #ptrs do assert(ptrs[i - 1].p + ptrs[i - 1].n <= ptrs[i].p, "overlap") end
end)
test("alloc: free lists reuse memory", function()
  R.init(1 << 20, 1 << 16)
  local a = R.alloc(100, 1); local used = R.heap_used()
  R.dealloc(a, 100, 1); eq(R.heap_used(), 0)
  eq(R.alloc(97, 1), a, "same class reuses block"); eq(R.heap_used(), used)
  local big = R.alloc(5000, 1); R.dealloc(big, 5000, 1)
  eq(R.alloc(8000, 1), big, "power-of-two class reuses block")
  local w = R.alloc(64, 8); R.dealloc(w, 64, 8) -- warm up the 64-byte class
  local hw = R.heap_high_water()
  for _ = 1, 1000 do local p = R.alloc(64, 8); R.dealloc(p, 64, 8) end
  eq(R.heap_high_water(), hw, "no leak across churn")
end)
test("alloc: zero size, zeroed, realloc", function()
  R.init(1 << 20, 1 << 16)
  eq(R.alloc(0, 8), 8, "dangling pointer equals alignment"); R.dealloc(8, 0, 8)
  local p = R.alloc(64, 8); R.memset(p, 0xAB, 64); R.dealloc(p, 64, 8)
  local z = R.alloc_zeroed(64, 8)
  for i = 0, 63 do eq(buffer.readu8(R.mem, z + i), 0, "zeroed " .. i) end
  local q = R.alloc(10, 1); R.write_string(q, "0123456789")
  local q2 = R.realloc(q, 10, 1, 5000)
  eq(R.read_string(q2, 10), "0123456789", "realloc grows keeping data")
  local q3 = R.realloc(q2, 5000, 1, 4); eq(R.read_string(q3, 4), "0123", "realloc shrinks keeping data")
  eq(R.realloc(q3, 4, 1, 0), 1); eq(R.heap_used(), 64)
end)
test("alloc: out of memory and bad alignment", function()
  R.init(1024, 1024)
  raises(function() R.alloc(2000, 1) end, "out of memory")
  raises(function() R.alloc(8, 32) end, "alignment")
  R.init(1 << 20, 1 << 16)
end)
test("stack", function()
  R.init(1 << 12, 1 << 12)
  local saved = R.stack_enter()
  local a = R.stack_alloc(12, 4); local b = R.stack_alloc(16, 16)
  eq(b % 16, 0); assert(b + 16 <= a, "frames do not overlap")
  R.store64(b, 0xDEADBEEF, 0x12345678)
  local lo, hi = R.load64(b); eq(lo, 0xDEADBEEF); eq(hi, 0x12345678)
  R.stack_leave(saved); eq(R.stack_enter(), saved)
  raises(function() R.stack_alloc(1 << 13, 8) end, "stack overflow")
  R.init(1 << 20, 1 << 16)
end)
test("memory ops", function()
  R.init(1 << 20, 1 << 16)
  local p = R.alloc(64, 1); R.write_string(p, "abcdefgh")
  R.memmove(p + 2, p, 6); eq(R.read_string(p, 8), "ababcdef", "overlapping forward move")
  R.write_string(p, "abcdefgh"); R.memmove(p, p + 2, 6); eq(R.read_string(p, 8), "cdefghgh", "overlapping backward move")
  local a, b = R.static_string("hello world"), R.static_string("hello worle")
  eq(R.memcmp(a, a, 11), 0); assert(R.memcmp(a, b, 11) < 0); assert(R.memcmp(b, a, 11) > 0)
  eq(R.memcmp(a, b, 10), 0, "equal prefix")
end)
test("function table and handles", function()
  local id = R.fn_register(function(x) return x + 1 end); eq(R.fn_get(id)(1), 2); assert(id ~= 0)
  local h1, h2 = R.handle_new("a"), R.handle_new("b")
  eq(R.handle_get(h1), "a"); eq(R.handle_get(h2), "b")
  R.handle_free(h1); eq(R.handle_new("c"), h1, "freed handle id is reused"); eq(R.handle_get(h1), "c")
end)
test("panic and catch", function()
  local ok, msg = R.catch(function() R.panic("boom") end); eq(ok, false); eq(msg, "boom")
  local ok2, v = R.catch(function(x) return x * 2 end, 21); eq(ok2, true); eq(v, 42)
  raises(function() R.catch(function() error("not a panic", 0) end) end, "not a panic")
end)

print(("%d passed, %d failed"):format(passed, failed))
os.exit(failed == 0 and 0 or 1)
