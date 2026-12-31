-- on a client: which of the figures the engine slows down, and how often each one's arm moves; figures near and far, in view and behind the camera
local Run, Http, KSP = game:GetService("RunService"), game:GetService("HttpService"), game:GetService("KeyframeSequenceProvider")
local Suite = require(game:GetService("ReplicatedStorage"):WaitForChild("Suite"))
local report = game:GetService("ReplicatedStorage"):WaitForChild("Report")
local me = game:GetService("Players").LocalPlayer
if not me.Character then me.CharacterAdded:Wait() end
task.wait(3)
local cam = workspace.CurrentCamera
cam.CameraType = Enum.CameraType.Scriptable
local eye = CFrame.new(0, 10, 0); cam.CFrame = eye -- looks along -Z
local function make(class, props, parent) local i = Instance.new(class); for k, v in props do i[k] = v end; i.Parent = parent; return i end
local s = Instance.new("KeyframeSequence"); s.Loop = true
for i = 0, 2 do
	local t = make("Pose", { Name = "Torso" }, make("Pose", { Name = "HumanoidRootPart" }, make("Keyframe", { Time = i * .5 }, s)))
	make("Pose", { Name = "Left Arm", CFrame = CFrame.Angles(0, 0, if i == 1 then -1.5 else 0) }, t)
end
local id = KSP:RegisterKeyframeSequence(s)
local figures = {}
for _, p in { { "near", 0, -20 }, { "beside the edge", 40, -30 }, { "behind 5", 0, 5 }, { "behind 20", 0, 20 }, { "behind 60", 10, 60 }, { "far 90", 0, -90 }, { "far 150", 5, -150 }, { "far 300", -10, -300 }, { "far 900", 0, -900 }, { "behind 300", 0, 300 } } do
	local m, h, parts = Suite.r6(CFrame.new(p[2], 10, p[3]), workspace); parts.HumanoidRootPart.Anchored = true
	local track = h.Animator:LoadAnimation(make("Animation", { AnimationId = id }, m)); track.Looped = true; track:Play(0)
	table.insert(figures, { name = p[1], arm = parts["Left Arm"], root = parts.HumanoidRootPart, animator = h.Animator, track = track, moved = 0, throttled = 0, frames = 0, far = 0, steps = {} })
end
local function phase(name)
	for _, f in figures do f.moved, f.throttled, f.frames, f.gap, f.longest = 0, 0, 0, 0, 0 end
	local t = os.clock()
	local c = Run.PreRender:Connect(function()
		for _, f in figures do
			f.frames += 1
			if f.animator.EvaluationThrottled then f.throttled += 1 end
			local at = f.root.CFrame:ToObjectSpace(f.arm.CFrame)
			if at ~= f.last then f.moved += 1; f.gap = 0 else f.gap += 1; f.longest = math.max(f.longest, f.gap) end
			f.last = at
		end
	end)
	task.wait(6); c:Disconnect()
	local out = {}
	for i, f in figures do out[i] = { f.name, f.frames, f.moved, f.throttled, f.longest } end
	return { phase = name, seconds = os.clock() - t, figures = out }
end
local out = { viewport = { cam.ViewportSize.X, cam.ViewportSize.Y }, fov = cam.FieldOfView, near = cam.NearPlaneZ, mode = workspace.ClientAnimatorThrottling.Name, phases = {} }
table.insert(out.phases, phase("default"))
cam.CFrame = eye * CFrame.Angles(0, math.pi, 0); task.wait(.5); table.insert(out.phases, phase("turned round"))
workspace.ClientAnimatorThrottling = Enum.ClientAnimatorThrottlingMode.Enabled; cam.CFrame = eye; task.wait(.5); table.insert(out.phases, phase("throttling enabled"))
cam.CFrame = eye * CFrame.Angles(0, math.pi, 0); task.wait(.5); table.insert(out.phases, phase("throttling enabled, turned round"))
-- a crowd, which is what makes the engine save on animations: how many of all frames each distance animates
for _, f in figures do f.root.Parent:Destroy() end
figures = {}
local r = Random.new(7)
for i = 1, 240 do
	local z = if i % 4 == 0 then r:NextNumber(10, 300) else -r:NextNumber(15, 600); local x = r:NextNumber(-.5, .5) * math.abs(z)
	local m, h, parts = Suite.r6(CFrame.new(x, 10, z), workspace); parts.HumanoidRootPart.Anchored = true
	local track = h.Animator:LoadAnimation(make("Animation", { AnimationId = id }, m)); track.Looped = true; track:Play(0)
	table.insert(figures, { name = if z > 0 then "crowd behind" elseif z > -100 then "crowd to 100" elseif z > -300 then "crowd to 300" else "crowd to 600", arm = parts["Left Arm"], root = parts.HumanoidRootPart, animator = h.Animator, track = track })
end
for _, mode in { "Default", "Disabled", "Enabled" } do
	workspace.ClientAnimatorThrottling = Enum.ClientAnimatorThrottlingMode[mode]; cam.CFrame = eye; task.wait(1)
	local p, sum = phase("240 figures, " .. mode), {}
	for _, f in p.figures do local s = sum[f[1]] or { f[1], 0, 0, 0, 0 }; sum[f[1]] = s; for i = 2, 4 do s[i] += f[i] end; s[5] = math.max(s[5], f[5]) end
	p.figures = {}; for _, s in sum do table.insert(p.figures, s) end; table.insert(out.phases, p)
end
report:FireServer(Http:JSONEncode(out))
