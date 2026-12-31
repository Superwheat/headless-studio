-- What of the field and the models is there, ten times a second, and how near the nearest hole is.
local Players, Run, Http = game:GetService("Players"), game:GetService("RunService"), game:GetService("HttpService")
local field, models, rows = workspace:WaitForChild("Field"), workspace:WaitForChild("Models"), {}
local start, modes = os.clock(), Enum.ModelStreamingMode:GetEnumItems()
local last, frames, born = "", 0, os.clock()
Run.PreRender:Connect(function() frames += 1 end)
repeat
	local phase = workspace:GetAttribute("Phase") or ""
	if phase ~= last then last, start = phase, os.clock() end
	local at = Players.LocalPlayer.ReplicationFocus or Players.LocalPlayer.Character and Players.LocalPlayer.Character.PrimaryPart
	local eye = if at then at.Position else Vector3.zero
	local there, far, hole = {}, 0, 1e9
	for _, p in field:GetChildren() do
		there[p.Name] = true
		far = math.max(far, (p.Position - eye).Magnitude)
	end
	for x = -32, 31 do
		for z = -32, 31 do
			if not there[`{x},{z}`] then hole = math.min(hole, (Vector3.new(x * 64 + 32, -1, z * 64 + 32) - eye).Magnitude) end
		end
	end
	local whole, some = {}, {}
	for i, mode in modes do whole[i], some[i] = 0, 0 end
	for _, m in models:GetChildren() do
		local i, n = table.find(modes, m.ModelStreamingMode), #m:GetChildren()
		whole[i] += if n == 5 then 1 else 0
		some[i] += if n < 5 then 1 else 0
	end
	table.insert(rows, { phase, math.round((os.clock() - start) * 1000), #field:GetChildren(), math.round(far), math.round(hole), whole, some })
	task.wait(.1)
until last == "end"
local names = {}
for i, mode in modes do names[i] = mode.Name end
local text = Http:JSONEncode({ modes = names, asked = workspace:GetAttribute("Asked"), fps = frames / (os.clock() - born), rows = rows, version = version() })
local n = math.ceil(#text / 900)
for i = 1, n do print(`@c@{i}/{n} {text:sub((i - 1) * 900 + 1, i * 900)}`) if i % 100 == 0 then task.wait() end end
