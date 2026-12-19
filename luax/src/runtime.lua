-- LuaX runtime. Each section starts with `-- @name: deps`; the compiler emits
-- only the sections a program uses (plus their deps), in this file's order.
-- Everything here must run unchanged on Luau and Lua 5.4.

-- @lx_panic
local function lx_panic(msg) error("panic: " .. msg, 0) end

-- @lx_write
local lx_write = (io and io.write) or print

-- @lx_eprint
local lx_eprint = warn or function(s) io.stderr:write(s .. "\n") end

-- @lx_i2s
local function lx_i2s(n) return string.format("%d", n) end

-- @lx_fdigits
-- Shortest round-trip digits of a finite x: returns sign, digits, exp10 so that
-- |x| = d.ddd * 10^exp10.
local function lx_fdigits(x)
  local sign = ""
  if x < 0 or (x == 0 and 1 / x < 0) then sign = "-"; x = -x end
  if x == 0 then return sign, "0", 0 end
  local s
  for p = 0, 16 do
    s = string.format("%." .. p .. "e", x)
    if tonumber(s) == x then break end
  end
  local int, frac, e = string.match(s, "^(%d)%.?(%d*)e([+-]%d+)$")
  local digits = string.gsub(int .. frac, "0+$", "")
  if digits == "" then digits = "0" end
  return sign, digits, tonumber(e)
end

-- @lx_f2s: lx_fdigits
-- Rust's `{}` for floats: never an exponent, no ".0" for whole numbers.
local function lx_f2s(x)
  if x ~= x then return "NaN" end
  if x == math.huge then return "inf" end
  if x == -math.huge then return "-inf" end
  local sign, d, e = lx_fdigits(x)
  local n = #d
  if d == "0" then return sign .. "0" end
  if e >= n - 1 then return sign .. d .. string.rep("0", e - (n - 1)) end
  if e >= 0 then return sign .. string.sub(d, 1, e + 1) .. "." .. string.sub(d, e + 2) end
  return sign .. "0." .. string.rep("0", -e - 1) .. d
end

-- @lx_f2d: lx_f2s lx_fdigits
-- Rust's `{:?}` for floats: ".0" on whole numbers, exponent for very large or small.
local function lx_f2d(x)
  if x ~= x then return "NaN" end
  if x == math.huge then return "inf" end
  if x == -math.huge then return "-inf" end
  local a = math.abs(x)
  if a ~= 0 and (a >= 1e16 or a < 1e-4) then
    local sign, d, e = lx_fdigits(x)
    local m = string.sub(d, 1, 1)
    if #d > 1 then m = m .. "." .. string.sub(d, 2) end
    return sign .. m .. "e" .. string.format("%d", e)
  end
  local s = lx_f2s(x)
  if not string.find(s, "%.") then s = s .. ".0" end
  return s
end

-- @lx_fmt_prec
local function lx_fmt_prec(x, n) return string.format("%." .. n .. "f", x) end

-- @lx_qstr
local function lx_qstr(s)
  s = string.gsub(s, '[\\"]', "\\%0")
  s = string.gsub(s, "\n", "\\n")
  return '"' .. s .. '"'
end

-- @lx_unit_s
local function lx_unit_s() return "()" end

-- @lx_idiv: lx_panic
local function lx_idiv(a, b)
  if b == 0 then lx_panic("attempt to divide by zero") end
  local q = a // b
  if q < 0 and q * b ~= a then q = q + 1 end
  return q
end

-- @lx_imod: lx_panic
local function lx_imod(a, b)
  if b == 0 then lx_panic("attempt to calculate the remainder with a divisor of zero") end
  return math.fmod(a, b)
end

-- @lx_opt
local function lx_opt(v)
  if v == nil then return Option_None end
  return {tag = "Some", v}
end

-- @lx_f2i
local function lx_f2i(x)
  if x ~= x then return 0 end
  if x >= 0 then return math.floor(x) end
  return math.ceil(x)
end

-- @lx_step: lx_panic
local function lx_step(n)
  if n <= 0 then lx_panic("step_by: step must be positive") end
  return n
end

-- @lx_index: lx_panic lx_i2s
local function lx_index(v, i)
  if i < 0 or i >= v.n then
    lx_panic("index out of bounds: the len is " .. lx_i2s(v.n) .. " but the index is " .. lx_i2s(i))
  end
  return v[i + 1]
end

-- @lx_set: lx_panic lx_i2s
local function lx_set(v, i, x)
  if i < 0 or i >= v.n then
    lx_panic("index out of bounds: the len is " .. lx_i2s(v.n) .. " but the index is " .. lx_i2s(i))
  end
  v[i + 1] = x
end

-- @lx_map_get: lx_panic
local function lx_map_get(m, k)
  local v = m.d[k]
  if v == nil then lx_panic("key not found in HashMap") end
  return v
end

-- @lx_eq
local function lx_eq(a, b)
  if a == b then return true end
  if type(a) ~= "table" or type(b) ~= "table" then return false end
  if a.tag ~= b.tag then return false end
  for k, v in pairs(a) do
    if not lx_eq(v, b[k]) then return false end
  end
  for k in pairs(b) do
    if a[k] == nil then return false end
  end
  return true
end

-- @lx_clone
local function lx_clone(x)
  if type(x) ~= "table" then return x end
  local c = {}
  for k, v in pairs(x) do c[k] = lx_clone(v) end
  return c
end

-- @lx_vec_repeat: lx_clone
local function lx_vec_repeat(x, n)
  local v = { n = n }
  for i = 1, n do v[i] = lx_clone(x) end
  return v
end

-- @lx_dbg: lx_qstr lx_f2d lx_i2s
local lx_dbg
lx_dbg = function(v)
  local t = type(v)
  if t == "string" then return lx_qstr(v) end
  if t == "number" then
    if v == math.floor(v) and math.abs(v) < 2 ^ 53 then return lx_i2s(v) end
    return lx_f2d(v)
  end
  if t ~= "table" then return tostring(v) end
  local parts = {}
  if v.tag ~= nil then
    local keys = {}
    for k in pairs(v) do if k ~= "tag" then keys[#keys + 1] = k end end
    if #keys == 0 then return v.tag end
    table.sort(keys, function(a, b) return tostring(a) < tostring(b) end)
    for _, k in ipairs(keys) do
      parts[#parts + 1] = (type(k) == "string" and (k .. ": ") or "") .. lx_dbg(v[k])
    end
    return v.tag .. "(" .. table.concat(parts, ", ") .. ")"
  end
  if v.n ~= nil and v.d == nil then
    for i = 1, v.n do parts[i] = lx_dbg(v[i]) end
    return "[" .. table.concat(parts, ", ") .. "]"
  end
  local keys = {}
  for k in pairs(v) do keys[#keys + 1] = k end
  table.sort(keys, function(a, b) return tostring(a) < tostring(b) end)
  for _, k in ipairs(keys) do parts[#parts + 1] = tostring(k) .. ": " .. lx_dbg(v[k]) end
  return "{" .. table.concat(parts, ", ") .. "}"
end

-- ---------------------------------------------------------------- Vec

-- @Vec_new
local function Vec_new() return { n = 0 } end

-- @Vec_len
local function Vec_len(v) return v.n end

-- @Vec_push
local function Vec_push(v, x)
  local n = v.n + 1
  v.n = n
  v[n] = x
end

-- @Vec_take_last
local function Vec_take_last(v)
  local n = v.n
  local x = v[n]
  v[n] = nil
  v.n = n - 1
  return x
end

-- @Vec_insert: lx_panic
local function Vec_insert(v, i, x)
  if i < 0 or i > v.n then lx_panic("insertion index is out of bounds") end
  for j = v.n, i + 1, -1 do v[j + 1] = v[j] end
  v[i + 1] = x
  v.n = v.n + 1
end

-- @Vec_remove: lx_panic
local function Vec_remove(v, i)
  if i < 0 or i >= v.n then lx_panic("removal index is out of bounds") end
  local x = v[i + 1]
  for j = i + 1, v.n - 1 do v[j] = v[j + 1] end
  v[v.n] = nil
  v.n = v.n - 1
  return x
end

-- @Vec_clear
local function Vec_clear(v)
  for j = 1, v.n do v[j] = nil end
  v.n = 0
end

-- @Vec_swap: lx_panic
local function Vec_swap(v, i, j)
  if i < 0 or i >= v.n or j < 0 or j >= v.n then lx_panic("swap index out of bounds") end
  v[i + 1], v[j + 1] = v[j + 1], v[i + 1]
end

-- @Vec_reverse
local function Vec_reverse(v)
  local i, j = 1, v.n
  while i < j do
    v[i], v[j] = v[j], v[i]
    i, j = i + 1, j - 1
  end
end

-- @Vec_sort_by
local function Vec_sort_by(v, less)
  local t = {}
  for i = 1, v.n do t[i] = v[i] end
  table.sort(t, less)
  for i = 1, v.n do v[i] = t[i] end
end

-- @Vec_extend
local function Vec_extend(v, o)
  local n = v.n
  for i = 1, o.n do v[n + i] = o[i] end
  v.n = n + o.n
end

-- @Vec_truncate
local function Vec_truncate(v, n)
  if n < v.n then
    for j = n + 1, v.n do v[j] = nil end
    v.n = n
  end
end

-- @Vec_slice: lx_panic
local function Vec_slice(v, from, to)
  if from < 0 or to > v.n or from > to then lx_panic("slice range out of bounds") end
  local out = { n = to - from }
  for i = 1, to - from do out[i] = v[from + i] end
  return out
end

-- @Vec_join
local function Vec_join(v, sep) return table.concat(v, sep, 1, v.n) end

-- ---------------------------------------------------------------- HashMap

-- @HashMap_new
local function HashMap_new() return { n = 0, d = {} } end

-- @HashMap_len
local function HashMap_len(m) return m.n end

-- @HashMap_insert
local function HashMap_insert(m, k, v)
  if m.d[k] == nil then m.n = m.n + 1 end
  m.d[k] = v
end

-- @HashMap_contains_key
local function HashMap_contains_key(m, k) return m.d[k] ~= nil end

-- @HashMap_raw_get
local function HashMap_raw_get(m, k) return m.d[k] end

-- @HashMap_delete
local function HashMap_delete(m, k)
  if m.d[k] ~= nil then
    m.d[k] = nil
    m.n = m.n - 1
  end
end

-- @HashMap_keys
local function HashMap_keys(m)
  local out, n = {}, 0
  for k in pairs(m.d) do n = n + 1; out[n] = k end
  out.n = n
  return out
end

-- @HashMap_values
local function HashMap_values(m)
  local out, n = {}, 0
  for _, v in pairs(m.d) do n = n + 1; out[n] = v end
  out.n = n
  return out
end

-- @HashMap_clear
local function HashMap_clear(m)
  m.d = {}
  m.n = 0
end

-- ---------------------------------------------------------------- str

-- @str_new
local function str_new() return "" end

-- @str_from
local function str_from(s) return s end

-- @str_len
local function str_len(s) return #s end

-- @str_contains
local function str_contains(s, t) return string.find(s, t, 1, true) ~= nil end

-- @str_starts_with
local function str_starts_with(s, t) return string.sub(s, 1, #t) == t end

-- @str_ends_with
local function str_ends_with(s, t) return t == "" or string.sub(s, -#t) == t end

-- @str_to_upper
local function str_to_upper(s) return string.upper(s) end

-- @str_to_lower
local function str_to_lower(s) return string.lower(s) end

-- @str_trim
local function str_trim(s) return (string.match(s, "^%s*(.-)%s*$")) end

-- @str_split: lx_panic
local function str_split(s, sep)
  if sep == "" then lx_panic("split: empty separator is not supported") end
  local out, n, start = {}, 0, 1
  while true do
    local i, j = string.find(s, sep, start, true)
    if not i then
      n = n + 1
      out[n] = string.sub(s, start)
      break
    end
    n = n + 1
    out[n] = string.sub(s, start, i - 1)
    start = j + 1
  end
  out.n = n
  return out
end

-- @str_chars
local function str_chars(s)
  local out, n = {}, 0
  for ch in string.gmatch(s, utf8.charpattern) do
    n = n + 1
    out[n] = ch
  end
  out.n = n
  return out
end

-- @str_replace
local function str_replace(s, from, to)
  if from == "" then return s end
  local out, start = {}, 1
  while true do
    local i, j = string.find(s, from, start, true)
    if not i then
      out[#out + 1] = string.sub(s, start)
      break
    end
    out[#out + 1] = string.sub(s, start, i - 1)
    out[#out + 1] = to
    start = j + 1
  end
  return table.concat(out)
end

-- @str_repeat
local function str_repeat(s, n) return string.rep(s, n) end

-- @str_find_raw
local function str_find_raw(s, t)
  local i = string.find(s, t, 1, true)
  if i then return i - 1 end
  return -1
end

-- @str_substring: lx_panic
local function str_substring(s, from, to)
  if from < 0 or to > #s or from > to then lx_panic("substring range out of bounds") end
  return string.sub(s, from + 1, to)
end

-- @str_is_int
local function str_is_int(s)
  if not string.match(s, "^[+-]?%d+$") then return false end
  return math.abs(tonumber(s)) <= 9007199254740992
end

-- @str_to_int_raw
local function str_to_int_raw(s) return math.floor(tonumber(s)) end

-- @str_is_float
local function str_is_float(s) return tonumber(s) ~= nil and not string.find(s, "[%sxX]") end

-- @str_to_float_raw
local function str_to_float_raw(s) return tonumber(s) + 0.0 end

-- @str_push_str
local function str_push_str(s, t) return s .. t end

-- @str_push
local function str_push(s, t) return s .. t end

-- ---------------------------------------------------------------- numbers

-- @int_to_string: lx_i2s
local int_to_string = lx_i2s

-- @int_pow: lx_panic
local function int_pow(b, e)
  if e < 0 then lx_panic("negative exponent") end
  local r = 1
  while e > 0 do
    if e % 2 == 1 then r = r * b end
    b = b * b
    e = e // 2
  end
  return r
end

-- @float_to_string: lx_f2s
local float_to_string = lx_f2s

-- @float_floor
local function float_floor(x) return math.floor(x) + 0.0 end

-- @float_ceil
local function float_ceil(x) return math.ceil(x) + 0.0 end

-- @float_round
local function float_round(x)
  if x >= 0 then return math.floor(x + 0.5) + 0.0 end
  return math.ceil(x - 0.5) + 0.0
end

-- @float_sqrt
local float_sqrt = math.sqrt

-- @float_powf
local function float_powf(x, y) return x ^ y end

-- @float_sin
local float_sin = math.sin

-- @float_cos
local float_cos = math.cos

-- @float_tan
local float_tan = math.tan

-- @float_atan2
local float_atan2 = math.atan2 or function(y, x) return math.atan(y, x) end

-- @float_asin
local float_asin = math.asin

-- @float_acos
local float_acos = math.acos

-- @float_ln
local float_ln = math.log

-- @float_exp
local float_exp = math.exp

-- @bool_to_string
local function bool_to_string(b) return tostring(b) end
