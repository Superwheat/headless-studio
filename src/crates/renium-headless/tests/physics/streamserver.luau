-- Streaming: 4,096 plates and 32 models of every streaming mode, and a player who is moved over them by a timetable. The client records.
local V = Vector3.new
local function part(name, size, at, parent)
	local p = Instance.new("Part")
	p.Name, p.Size, p.Position, p.Anchored, p.Parent = name, size, at, true, parent
end
local field, models = Instance.new("Folder"), Instance.new("Folder")
field.Name, models.Name, field.Parent, models.Parent = "Field", "Models", workspace, workspace
for x = -32, 31 do
	for z = -32, 31 do part(`{x},{z}`, V(60, 2, 60), V(x * 64 + 32, -1, z * 64 + 32), field) end
end
for i, mode in Enum.ModelStreamingMode:GetEnumItems() do
	for k = 0, 31 do
		local m = Instance.new("Model")
		m.Name, m.ModelStreamingMode = `{mode.Name} {k}`, mode
		for j = 1, 5 do part(`{j}`, V(4, 4, 4), V(k * 128 - 1984 + j * 5, 2, i * 24), m) end
		m.Parent = models
	end
end
game:GetService("Players").PlayerAdded:Connect(function(player)
	local body = player.Character or player.CharacterAdded:Wait()
	local root = body:WaitForChild("HumanoidRootPart")
	root.Anchored = true
	local function go(name, at) workspace:SetAttribute("Phase", name) root.CFrame = CFrame.new(at) end
	go("start", V(0, 5, 0)) task.wait(8)
	go("far", V(1500, 5, 0)) task.wait(8)
	go("back", V(0, 5, 0)) task.wait(8)
	workspace:SetAttribute("Phase", "ask")
	local asked = os.clock()
	player:RequestStreamAroundAsync(V(0, 5, -1500), 10)
	workspace:SetAttribute("Asked", (os.clock() - asked) * 1000)
	go("arrive", V(0, 5, -1500)) task.wait(8)
	workspace:SetAttribute("Phase", "ride")
	local t = os.clock()
	repeat -- 300 studs a second
		local z = math.min(-1500 + 300 * (os.clock() - t), 1500)
		root.CFrame = CFrame.new(0, 5, z)
		task.wait()
	until z == 1500
	workspace:SetAttribute("Phase", "end")
end)
