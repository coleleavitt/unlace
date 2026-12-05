function greet(name) print("hi", name) end
local function dup() return 1 end
do local function dup() return 2 end end
greet("a")
