local function inc(t, n)
  t.count = t.count + n
  print("count", t.count, "ok")
  return t.count * 2.5
end
local total = 0
for i = 1, 10 do total = total + inc({count = i}, 3) end
return total
