--!optimize 2
-- A server and its clients: who computes what, and what the others see of it. Every process records the same bodies once a frame, with the
-- time of one clock that all processes of a machine share, so the recordings can be laid over each other.
local Players, Run, Http, Stats = game:GetService("Players"), game:GetService("RunService"), game:GetService("HttpService"), game:GetService("Stats")
local V, C, E = Vector3.new, CFrame.new, Enum
local CYCLE, HEAD, EACH = 15, 72, 32
local Suite = {}

-- seconds since 1970; the wall clock counts whole milliseconds, os.clock the time between
local offset = -math.huge
for _ = 1, 20000 do offset = math.max(offset, DateTime.now().UnixTimestampMillis / 1000 - os.clock()) end
local function wall() return os.clock() + offset end
local function at(t) task.wait(math.max(t - wall(), 0)) end

local function part(name, size, cf, props, class)
	local p = Instance.new(class or "Part")
	p.Name, p.Size, p.CFrame, p.Anchored, p.TopSurface, p.BottomSurface = name, size, cf, true, E.SurfaceType.Smooth, E.SurfaceType.Smooth
	for k, v in props or {} do p[k] = v end
	return p
end

-- prints a text in numbered pieces, which the engine's log keeps; `who` keeps the processes of a test apart where one log has them all
local function tell(who, s)
	local n = math.ceil(#s / 900)
	for i = 1, n do
		print(`@{who}@{i}/{n} {s:sub((i - 1) * 900 + 1, i * 900)}`)
		if i % 100 == 0 then task.wait() end
	end
end

-- records `bodies` from `start` for `seconds`, once for every `signal`
local function record(who, signal, bodies, start, seconds, ownerOf, events)
	-- falls freely from rest in every frame: the speed it gains tells the time this frame simulated, the way it falls the length of one step
	local pace = part("Pace", V(1, 1, 1), C(0, 0, 2000), { CanCollide = false, Anchored = false }); pace.Parent = workspace
	if who == "s" then pace:SetNetworkOwner(nil) end
	local cap, k, row = seconds * 250, 0, HEAD + #bodies * EACH
	local all, beat = buffer.create(cap * row), 0
	at(start - .1)
	local c = { Run.Heartbeat:Connect(function(d) beat = d end) }
	table.insert(c, signal:Connect(function(d)
		if k == cap then return end
		local o = k * row; k += 1
		buffer.writef64(all, o, wall() - start)
		for i, x in { d, beat, pace.Position.Y, pace.AssemblyLinearVelocity.Y, workspace:GetRealPhysicsFPS(), Stats.DataSendKbps, Stats.DataReceiveKbps, Stats.PhysicsSendKbps, Stats.PhysicsReceiveKbps, workspace.DistributedGameTime,
			if who == "s" then 0 else Players.LocalPlayer:GetNetworkPing(), workspace:GetNumAwakeParts() } do buffer.writef32(all, o + 4 + i * 4, x) end
		pace.CFrame, pace.AssemblyLinearVelocity = C(0, 0, 2000), Vector3.zero
		for i, p in bodies do
			local q, v, b = p.Position, p.AssemblyLinearVelocity, o + HEAD + (i - 1) * EACH
			buffer.writef32(all, b, q.X); buffer.writef32(all, b + 4, q.Y); buffer.writef32(all, b + 8, q.Z); buffer.writef32(all, b + 12, v.X); buffer.writef32(all, b + 16, v.Y); buffer.writef32(all, b + 20, v.Z)
			buffer.writef32(all, b + 24, ownerOf(p)); buffer.writef32(all, b + 28, p.ReceiveAge)
		end
	end))
	at(start + seconds)
	for _, x in c do x:Disconnect() end
	pace:Destroy()
	local names, short = {}, buffer.create(k * row)
	for i, p in bodies do names[i] = if p.Name == "HumanoidRootPart" then p.Parent.Name else p.Name end
	buffer.copy(short, 0, all, 0, k * row)
	tell(who, Http:JSONEncode({ who = who, start = start, cycle = CYCLE, bodies = names, rows = short, events = events, version = version() }))
end

local FIRST, SECOND = V(-20, 3, 0), V(20, 3, 0) -- where the players stand
local HOME = { Drop = C(0, 40, -40) * CFrame.Angles(.4, .7, .2), Roll = C(-40, 1.5, 45), Given = C(-14, 1, -4), Near1 = C(-12, 1, 10), Near2 = C(0, 1, 18), Near3 = C(12, 1, 10), Thrown = C(-20, 60, 60), Row1 = C(-20, 1, -8), Row2 = C(-20, 1, -11), Row3 = C(-20, 1, -14), Row4 = C(-20, 1, -17), Raft = C(26, 1, -6) }
local ORDER = { "Drop", "Roll", "Given", "Near1", "Near2", "Near3", "Thrown", "Row1", "Row2", "Row3", "Row4", "Raft" }

-- the server; `want[1]` is the number of clients
function Suite.play(want, seconds)
	game:GetService("ReplicatedStorage").Report.OnServerEvent:Connect(function(p) p:SetAttribute("Ready", true) end)
	local floor = part("Floor", V(400, 2, 400), C(0, -1, 0)); floor.Parent = workspace
	local world, body = Instance.new("Folder"), {}
	for _, n in ORDER do
		local ball = n == "Roll" or n == "Thrown"
		body[n] = part(n, if ball then V(3, 3, 3) elseif n == "Raft" then V(8, 1, 8) else V(2, 2, 2), HOME[n], { Shape = if ball then E.PartType.Ball else E.PartType.Block }); body[n].Parent = world
	end
	local seat = part("Chair", V(2, 1, 2), HOME.Raft * C(0, 1, 0), { Disabled = true, Anchored = false }, "Seat"); seat.Parent = world
	local w = Instance.new("WeldConstraint"); w.Part0, w.Part1, w.Parent = body.Raft, seat, seat
	world.Name, world.Parent = "World", workspace
	local count, players = tonumber(want[1]), nil
	repeat
		task.wait(.2); players = Players:GetPlayers(); local here = 0
		for _, p in players do if p.Character and p.Character:FindFirstChild("HumanoidRootPart") and p:GetAttribute("Ready") then here += 1 end end
	until here == count
	table.sort(players, function(a, b) return a.Name < b.Name end)
	for i, p in players do p:SetAttribute("Number", i) end
	local start, cycles, events, bodies = wall() + 4, seconds // CYCLE, {}, {}
	for _, p in players do table.insert(bodies, p.Character.HumanoidRootPart) end
	for _, n in ORDER do table.insert(bodies, body[n]) end
	world:SetAttribute("Cycles", cycles); world:SetAttribute("Start", start)
	local function note(...) table.insert(events, { wall() - start, ... }) end
	local one, two = players[1], players[2] or players[1]
	task.spawn(function()
		for i = 0, cycles - 1 do
			local t = start + i * CYCLE
			at(t)
			for n, p in body do p.Anchored = true end
			for n, p in body do p.CFrame = HOME[n] end
			at(t + .7)
			for n, p in body do if n ~= "Drop" and n ~= "Thrown" then p.Anchored = false; p:SetNetworkOwnershipAuto() end end
			at(t + 1)
			local d, r = body.Drop, body.Roll
			d.Anchored = false; d:SetNetworkOwner(nil); d.AssemblyAngularVelocity = V(3, 5, 1); r:SetNetworkOwner(nil); r.AssemblyLinearVelocity = V(20, 0, 0); note("released")
			at(t + 6); body.Given:SetNetworkOwner(one); note("given to 1")
			at(t + 7); body.Given:SetNetworkOwner(two); note("given to 2")
			at(t + 7.5); body.Given:SetNetworkOwner(nil); note("taken back")
			at(t + 8.5)
			local a, b, ball = one.Character.HumanoidRootPart.Position, two.Character.HumanoidRootPart.Position, body.Thrown
			ball.CFrame = C(a + V(3, 3, 0)); ball.Anchored = false; ball:SetNetworkOwnershipAuto(); ball.AssemblyLinearVelocity = (b - a) * V(1, 0, 1) + V(0, workspace.Gravity / 2, 0); note("thrown")
			at(t + 10); seat.Disabled = false; seat:Sit(two.Character.Humanoid); note("seated")
			at(t + 13); two.Character.Humanoid.Sit = false; seat.Disabled = true; note("stood up")
		end
	end)
	for _, p in body do p.Touched:Connect(function(q) if q ~= floor then note("touch", p.Name, q.Name, q.Parent.Name) end end) end
	record("s", Run.Heartbeat, bodies, start, cycles * CYCLE, function(p)
		if p.Anchored then return -1 end
		local o = p:GetNetworkOwner()
		return if o then o:GetAttribute("Number") else 0
	end, events)
end

-- a player; the first one throws, pushes and walks, the second one catches, sits and drives
function Suite.client()
	local me = Players.LocalPlayer
	local character = me.Character or me.CharacterAdded:Wait()
	local human, root = character:WaitForChild("Humanoid"), character:WaitForChild("HumanoidRootPart")
	game:GetService("ReplicatedStorage"):WaitForChild("Report"):FireServer()
	local world = workspace:WaitForChild("World")
	while not world:GetAttribute("Start") or not me:GetAttribute("Number") do task.wait() end
	local start, cycles, number = world:GetAttribute("Start"), world:GetAttribute("Cycles"), me:GetAttribute("Number")
	local events, bodies, all = {}, {}, Players:GetPlayers()
	table.sort(all, function(a, b) return a.Name < b.Name end)
	for _, p in all do table.insert(bodies, (p.Character or p.CharacterAdded:Wait()):WaitForChild("HumanoidRootPart")) end
	for _, n in ORDER do table.insert(bodies, world:WaitForChild(n)) end
	local function note(...) table.insert(events, { wall() - start, ... }) end
	human.StateChanged:Connect(function(_, s) note("state", s.Name) end)
	task.spawn(function()
		for i = 0, cycles - 1 do
			local t = start + i * CYCLE
			at(t + .2); character:PivotTo(C(if number == 1 then FIRST else SECOND)); human:MoveTo(if number == 1 then FIRST else SECOND)
			at(t + 1); human:MoveTo(if number == 1 then V(-3, 3, 24) else V(9, 3, 24))
			at(t + 2); human.Jump = true
			at(t + 3.5); human:MoveTo(if number == 1 then FIRST else SECOND)
			at(t + 6.5)
			if number == 1 then world.Given.AssemblyLinearVelocity = V(20, 110, 0); note("sent off") end
			if number == 1 then
				at(t + 10); human:MoveTo(V(-20, 3, -26))
			else
				at(t + 11)
				while wall() < t + 12.5 do world.Raft.AssemblyLinearVelocity = V(0, world.Raft.AssemblyLinearVelocity.Y, -20); Run.PreSimulation:Wait() end
			end
		end
	end)
	record(tostring(number), Run.PreRender, bodies, start, cycles * CYCLE, function() return -2 end, events)
end

return Suite
