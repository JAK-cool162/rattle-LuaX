-- A tiny fake of the Roblox API so the generated bindings can be exercised on plain Lua.
local V3 = {}
V3.__index = function(t, k) if k == "Magnitude" then return math.sqrt(t.X^2 + t.Y^2 + t.Z^2) end end
V3.__add = function(a, b) return Vector3.new(a.X + b.X, a.Y + b.Y, a.Z + b.Z) end
Vector3 = { new = function(x, y, z) return setmetatable({X = x, Y = y, Z = z}, V3) end }
local Inst = {}
Inst.__index = Inst
function Inst:Destroy() print("[destroyed " .. self.Name .. "]"); self.Parent = nil end
function Inst:FindFirstChild(n) for _, c in ipairs(self.children) do if c.Name == n then return c end end return nil end
Instance = { new = function(cls)
  local o = setmetatable({ClassName = cls, Name = cls, children = {}}, Inst)
  o.Touched = { Connect = function(sig, f) f(Instance.new("Hand")) end }
  return setmetatable(o, {__index = Inst, __newindex = function(t, k, v)
    rawset(t, k, v)
    if k == "Parent" and v then table.insert(v.children, t) end
  end})
end }
workspace = Instance.new("Workspace")
workspace.Name = "Workspace"
warn = function(m) print("[warn] " .. m) end
