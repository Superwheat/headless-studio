-- Only data comes from the model. The checked-in runner supplies the code,
-- and the ObjectValue keeps pointing to the project module if it is moved.
local target = resolve(a.path)
assert(target:IsA("ModuleScript"), "Select a ModuleScript")

-- Luau silently discards extra arguments. Don't score a prediction for
-- a different call than the one the module actually sees.
local module = require(target)
local func = if a.method == "" then module else module[a.method]
assert(type(func) == "function", "Not a module function: " .. a.method)
local count, variadic = debug.info(func, "a")
local cases = {}
for _, case in a.cases do
	if variadic or #case.args <= count then table.insert(cases, case) end
end
assert(#cases > 0, "No test cases matched the function signature")

local folder = game:GetService("ServerStorage")
local name = target.Name .. "_Test"
local suffix = 1
while folder:FindFirstChild(name) do
	suffix += 1
	name = target.Name .. "_Test" .. suffix
end
local suite = Instance.new("ModuleScript")
suite.Name = name
local link = Instance.new("ObjectValue")
link.Name, link.Value, link.Parent = "Target", target, suite
local http = game:GetService("HttpService")
suite.Source = string.format([==[
local http = game:GetService("HttpService")
local cases = http:JSONDecode(%q)
local method = %q
local function equal(x, y)
	if type(x) ~= "table" or type(y) ~= "table" then return x == y end
	for k, v in y do if not equal(x[k], v) then return false end end
	for k in x do if y[k] == nil then return false end end
	return true
end
return function()
	local m = require(script.Target.Value)
	local f = if method == "" then m else m[method]
	assert(type(f) == "function", "Not a module function: " .. method)
	local passed, lines = 0, {}
	for i, case in cases do
		local ok, actual = pcall(f, table.unpack(case.args))
		local matches = ok and equal(actual, case.expected)
		if matches then passed += 1 end
		lines[i] = (if matches then "PASS " else "FAIL ") .. http:JSONEncode(case.args)
			.. " expected " .. http:JSONEncode(case.expected)
			.. (if matches then "" else ", got " .. tostring(actual))
	end
	return passed, lines
end
]==], http:JSONEncode(cases), a.method)
suite.Parent = folder
local ok, passed, lines = pcall(function() return require(suite)() end)
if not ok then
	suite:Destroy()
	error(tostring(passed))
end
return {text=string.format("%d/%d tests passed for %s%s\nRun again with require(game.ServerStorage[%q])()\n%s",
	passed, #lines, target:GetFullName(), a.method ~= "" and "." .. a.method or "",
	suite.Name, table.concat(lines, "\n"))}
