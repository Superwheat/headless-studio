-- Queries and persistent mapping edits use the native rig bridge. Keep live
-- CFrame operations together so a mirrored pose never crosses the IPC boundary.
local rigPlayback
local function stopRigPlayback()
	stopPlayback(rigPlayback)
	rigPlayback = nil
end
-- HrdTools applies wrist roll before measuring the two segments of each finger.
handlers._handPose = function(hand, rig, rotation, world)
	local hrd, side = hand.Parent, hand.Side.Name
	if not hrd:IsA("HumanoidRigDescription") or (side ~= "Left" and side ~= "Right") then return end
	local wristKey = Enum.RigLabel[side .. "Wrist"]
	local wrist = hrd:GetJoint(wristKey)
	local axis = if side == "Left" then -rotation.RightVector else rotation.RightVector
	local front, identity = rotation.LookVector, CFrame.identity
	local animator = rig:FindFirstChildWhichIsA("Animator", true)
	local fingers = {"Thumb", "Index", "Middle", "Ring", "Pinky"}
	local joints, frames = {}, {}
	for _, finger in fingers do
		for i = 1, 3 do
			local key = Enum.RigLabel[finger .. i]
			joints[finger .. i] = hand:GetJoint(key)
		end
	end
	local function setWorld(joint, frame)
		if joint:IsA("AnimationConstraint") then
			if joint.Attachment0 then joint.Transform = joint.Attachment0.WorldCFrame:ToObjectSpace(frame) end
		else
			joint.Transform *= world(joint, {}):ToObjectSpace(frame)
		end
	end
	local roll = identity
	if animator then pcall(animator.StepAnimations, animator, 0) end
	if wrist and joints.Thumb1 then
		local origin = world(wrist, frames)
		local mean = Vector3.zero
		for i = 2, 5 do
			local knuckle = joints[fingers[i] .. "1"]
			if knuckle then
				local dir = world(knuckle, frames).Position - origin.Position
				if dir.Magnitude > 1e-6 then mean += dir.Unit end
			end
		end
		if mean.Magnitude > 1e-6 then roll = CFrame.fromRotationBetweenVectors(mean.Unit, axis) end
		local across = if joints.Index1 and joints.Pinky1 then world(joints.Index1, frames).Position - world(joints.Pinky1, frames).Position
			else world(joints.Thumb1, frames).Position - origin.Position
		across = roll * across
		across -= across:Dot(axis) * axis
		if across.Magnitude > 1e-6 then
			local angle = math.atan2(across.Unit:Cross(front):Dot(axis), across.Unit:Dot(front))
			if math.abs(angle) > 1e-6 then roll = CFrame.fromAxisAngle(axis, angle) * roll end
		end
		if roll ~= identity then setWorld(wrist, CFrame.new(origin.Position) * roll * origin.Rotation) end
	end
	if animator then pcall(animator.StepAnimations, animator, 0) end
	table.clear(frames)
	local first = joints.Thumb1 or joints.Index1 or joints.Middle1
	local constraints = first and first:IsA("AnimationConstraint")
	local snapshot = {}
	for key, joint in joints do snapshot[key] = world(joint, frames) end
	for _, finger in fingers do
		local target = if finger == "Thumb" then (axis * 0.707107 + front * 0.707107).Unit else axis
		local parent = identity
		if constraints then
			target = rotation:VectorToObjectSpace(target)
			parent = rotation:ToObjectSpace(roll * rotation)
		end
		local pos
		for i = 1, 2 do
			local key = finger .. i
			local a, b = snapshot[key], snapshot[finger .. (i + 1)]
			if not a or not b then parent = identity continue end
			local joint, dir = joints[key], b.Position - a.Position
			pos = pos or a.Position
			if constraints then dir = rotation:VectorToObjectSpace(dir) end
			if dir.Magnitude < 1e-6 then parent, pos = identity, nil continue end
			local delta = CFrame.fromRotationBetweenVectors(parent * dir.Unit, target)
			local rotated = delta * parent
			if constraints then
				joint.Transform = delta
			elseif joint:IsA("Bone") then
				local basis = parent * a.Rotation
				joint.Transform *= basis:ToObjectSpace(delta * basis)
			else
				setWorld(joint, CFrame.new(pos) * rotated * a.Rotation)
			end
			parent, pos = rotated, pos + rotated * dir
		end
	end
	for _, finger in fingers do
		for i = 1, 3 do
			local joint = joints[finger .. i]
			hand:SetTposeAdjustment(Enum.RigLabel[finger .. i], if joint then joint.Transform else identity)
		end
	end
	if wrist then hrd:SetTposeAdjustment(wristKey, wrist.Transform) end
end

-- JointAdornmentComposite. Keep editor geometry out of the model and touch
-- only the old/new composite when hover moves between joints.
local rigView
local function tintJoint(view, id, hover)
	local node = view.nodes[id]
	if not node then return end
	local rgb = Color3.fromRGB
	local color = if id == view.selected then rgb(51,95,255)
		elseif hover then (if node.mapped then rgb(239,209,184) else rgb(196,201,217))
		elseif node.mapped then rgb(230,104,10)
		elseif node.other then rgb(153,69,7) else rgb(128,137,172)
	for shape in node.geometry do
		if not shape:IsA("WireframeHandleAdornment") then shape.Color3 = color end
	end
end

-- The dragger supplies an absolute world frame. Mirror a delta in the
-- opposite bone's bind basis, or in joint space for motors and constraints.
local function adjustJoint(request, a)
	local view = rigView
	local source = view and view.nodes[view.selected]
	if not source or not Run:IsEdit() then return animReply(request, {kind = "rigAdjust"}) end
	local delta = source.frame:ToObjectSpace(CFrame.new(table.unpack(a.frame)))
	local function apply(target, mirror)
		if not target then return end
		local desc, key = objs[target[1]], Enum.RigLabel[target[2]]
		local joint = desc and desc:GetJoint(key)
		local node = joint and view.nodes[idOf(joint)]
		if not node or (not mirror and node ~= source) then return end
		local start = desc:GetTposeAdjustment(key) or CFrame.identity
		local change = delta
		if mirror then
			local flip = CFrame.fromMatrix(Vector3.zero, -Vector3.xAxis, Vector3.yAxis, Vector3.zAxis)
			if joint:IsA("Bone") then
				local basis = joint.WorldCFrame.Rotation * start.Rotation
				local world = source.frame.Rotation
				change = basis:ToObjectSpace(flip * world * delta * world:Inverse() * flip * basis)
			else
				change = flip * delta * flip
			end
		end
		local nextPose = start * change
		if a.finish then
			desc:SetTposeAdjustment(key, nextPose)
		else
			view.restore[joint] = start
			local move = node.frame * change * node.frame:Inverse()
			local camera = workspace.CurrentCamera
			local function update(n)
				n.position = move * n.frame.Position
				for shape, frame in n.geometry do shape.CFrame = move * frame end
				if camera then n.ring.CFrame = CFrame.lookAt(n.position, camera.CFrame.Position) end
				if n.children then for _, child in n.children do update(child) end end
			end
			local previous = node.position
			update(node)
			if node.pyramid and (node.position - previous).Magnitude > 1e-6 then view.connect(node) end
		end
		joint.Transform = nextPose
	end
	local function edit()
		apply(a.target, false)
		apply(a.mirror, true)
		if view.animator then view.animator:StepAnimations(0) end
		if a.finish then
			table.clear(view.restore)
			return {Animation = H:JSONEncode({kind = "refresh"})}
		end
	end
	if a.finish then return record(request, a.finish, edit) end
	edit()
	animReply(request, {kind = "rigAdjust"})
end

toolActions.rigView = function(request, a)
	if a.op == "adjust" then return adjustJoint(request, a) end
	if a.op == "hover" then
		if rigView then
			tintJoint(rigView, rigView.hover, false)
			rigView.hover = a.id
			tintJoint(rigView, a.id, true)
		end
		return animReply(request, {kind = "refresh"})
	end
	if rigView then
		for joint, start in rigView.restore do joint.Transform = start end
		if rigView.camera then rigView.camera:Disconnect() end
		rigView.folder:Destroy()
		rigView = nil
	end
	local rig = objs[a.model]
	if not rig or not Run:IsEdit() or not rig:IsDescendantOf(workspace) then
		return animReply(request, {kind = "refresh"})
	end
	local _, size = rig:GetBoundingBox()
	local extent = math.max(size.X, size.Y, size.Z)
	local standard = if extent > 0 then extent / 60 else 0.1
	local nodes, links, items = {}, {}, {}
	for _, j in rig:GetDescendants() do
		local frame, parent, child
		if j:IsA("Bone") then
			frame, parent, child = j.TransformedWorldCFrame, j.Parent, j
		elseif j:IsA("Motor6D") and j.Part0 and j.Part1 then
			frame, parent, child = j.Part0.CFrame * j.C0 * j.Transform, j.Part0, j.Part1
		elseif j:IsA("AnimationConstraint") and j.Attachment0 and j.Attachment1 then
			frame, parent, child = j.Attachment0.WorldCFrame * j.Transform, j.Attachment0.Parent, j.Attachment1.Parent
		else continue end
		local node = {joint = j, frame = frame, parent = parent, total = 0, count = 0, geometry = {},
			item = {id = idOf(j), name = j.ClassName .. ": " .. j.Name}}
		nodes[node.item.id] = node
		if child then links[child] = node end
	end
	-- Resolve every motor chain once, even when the child precedes its parent.
	local function resolve(node)
		if node.resolved then return end
		node.resolved = true
		local parent = links[node.parent]
		if parent then resolve(parent) end
		if parent and parent.item.frame then
			if node.joint:IsA("Motor6D") and parent.joint:IsA("Motor6D") then
				node.frame = parent.frame * parent.joint.C1:Inverse() * node.joint.C0 * node.joint.Transform
			end
			parent.children = parent.children or {}
			table.insert(parent.children, node)
		else
			node.parent = nil
		end
		node.item.frame = {node.frame:GetComponents()}
		node.position = node.frame.Position
	end
	for _, node in nodes do resolve(node) end
	for _, entry in a.mapped do
		local node = nodes[entry[1]]
		if node then
			node.mapped = not a.mapping or entry[2] == a.descriptor
			node.other = not node.mapped
			if a.size and entry[1] == a.selected and entry[2] == a.descriptor then
				node.item.size = objs[a.descriptor]:GetJointSize(Enum.RigLabel[entry[3]])
			end
		end
	end
	local folder = Instance.new("Folder")
	folder.Name, folder.Archivable, folder.Parent = "AdaptiveAnimation", false, game:GetService("CoreGui")
	rigView = {folder = folder, nodes = nodes, selected = a.selected, hover = a.hover, restore = {},
		animator = rig:FindFirstChildWhichIsA("Animator", true)}
	local function adorn(node, class, cf)
		local shape = Instance.new(class)
		shape.Adornee, shape.CFrame = workspace.Terrain, cf
		shape.AlwaysOnTop, shape.ZIndex, shape.Transparency = true, 0, 0.35
		shape.Parent = folder
		node.geometry[shape] = cf
		if class == "WireframeHandleAdornment" then
			shape.Color3, shape.Transparency = Color3.fromRGB(68,73,100), 0.2
		end
		return shape
	end
	local half = standard * 0.75
	local basePath = {Vector3.new(-half,-half,0), Vector3.new(half,-half,0), Vector3.new(half,half,0), Vector3.new(-half,half,0)}
	rigView.connect = function(node)
		local p = links[node.parent].position
		local d = node.position - p
		local length, pyramid, wire = d.Magnitude, node.pyramid, node.wire
		pyramid.Visible, wire.Visible = length > 0, length > 0
		if length == 0 then return end
		local offset = if length <= standard then length * 0.5 else standard
		local base = p + d.Unit * offset
		local up = if math.abs(d.Unit.Y) > 0.9 then Vector3.xAxis else Vector3.yAxis
		local cf = CFrame.lookAt(base, base + d.Unit, up)
		pyramid.CFrame, wire.CFrame = cf, cf
		pyramid.Height = math.max(0.01, length - offset)
		wire:Clear()
		for _, corner in basePath do wire:AddLine(corner, -Vector3.zAxis * pyramid.Height) end
		wire:AddPath(basePath, true)
		return cf
	end
	for _, node in nodes do
		local parent = links[node.parent]
		if not parent then continue end
		local p = parent.position
		local length = (node.position - p).Magnitude
		if length == 0 then continue end
		node.length = length
		parent.total += length
		parent.count += 1
		node.pyramid = adorn(parent, "PyramidHandleAdornment", parent.frame)
		node.pyramid.Size = standard * 1.5
		node.wire = adorn(parent, "WireframeHandleAdornment", parent.frame)
		local cf = rigView.connect(node)
		parent.geometry[node.pyramid], parent.geometry[node.wire] = cf, cf
		node.item.link = {parent.item.id, {p.X, p.Y, p.Z}, {cf:GetComponents()}, half, node.pyramid.Height}
	end
	for id, node in nodes do
		local span = if node.children then (if node.count > 0 then node.total / node.count else nil) else node.length
		local radius = math.max(0.005, if span then math.min(standard, span * 0.2) else standard)
		adorn(node, "SphereHandleAdornment", node.frame).Radius = radius
		node.ring = adorn(node, "WireframeHandleAdornment", node.frame)
		local circle = table.create(24)
		for i = 1, 24 do
			local a = i * math.pi / 12
			circle[i] = Vector3.new(math.cos(a), math.sin(a), 0) * (radius * 1.025)
		end
		node.ring:AddPath(circle, true)
		tintJoint(rigView, id, id == a.hover)
		node.item.radius = radius
		table.insert(items, node.item)
	end
	local camera = workspace.CurrentCamera
	if camera then
		local function faceCamera()
			local eye = camera.CFrame.Position
			for _, node in nodes do node.ring.CFrame = CFrame.lookAt(node.position, eye) end
		end
		faceCamera()
		rigView.camera = camera:GetPropertyChangedSignal("CFrame"):Connect(faceCamera)
	end
	animReply(request, {kind = "rigView", items = items, joint_size = animationFlag("AdaptiveAnimationJointSize")})
end

toolActions.adaptive = function(request, a)
	if a.op == "play" or a.op == "pose" then stopRigPlayback() end
	if a.op == "pose" and not Run:IsEdit() then return reply(request, nil) end
	assert(Run:IsEdit())
	if a.op == "pick" then
		local ok, id = pcall(function() return plugin:PromptForExistingAssetId("Animation") end)
		if not ok or (tonumber(id) or 0) <= 0 then return animReply(request, { kind = "rigPreview" }) end
		local market = game:GetService("MarketplaceService")
		local found, info = pcall(market.GetProductInfoAsync, market, id, Enum.InfoType.Asset)
		return animReply(request, { kind = "rigPreview", id = "rbxassetid://" .. id, name = if found then info.Name else nil })
	end
	local rig = objs[a.model]
	if a.op == "create" then
		return record(request, a.label, function()
			assert(rig:IsDescendantOf(workspace) and not rig:FindFirstChildOfClass("HumanoidRigDescription"))
			local hrd = Instance.new("HumanoidRigDescription")
			hrd.Parent = rig
			game:GetService("Selection"):Set({ hrd })
		end)
	end
	local hrd = objs[a.hrd]
	if a.op == "play" then
		local job = {}
		rigPlayback = job
		local ok = pcall(function()
			local clip = game:GetService("AnimationClipProvider"):GetAnimationClipAsync(a.clip)
			if job ~= rigPlayback or not hrd:IsDescendantOf(rig) then return end
			local track = loadTrack(job, rig, clip)
			if not track then return end
			track.Looped = true
			drawPosed(job, rig, function(dt)
				if not job.animator:IsDescendantOf(workspace) or not hrd:IsDescendantOf(rig) then return stopRigPlayback() end
				show(job, dt)
			end)
		end)
		if job == rigPlayback and not job.step then stopRigPlayback() end
		return animReply(request, { kind = "rigPreview", ok = ok and job == rigPlayback })
	end
	if not rig or not hrd or not hrd:IsDescendantOf(rig) then return reply(request, nil) end
	local function valid(joint)
		return joint and (joint:IsA("Motor6D") or joint:IsA("Bone") or joint:IsA("AnimationConstraint"))
	end
	local function pose()
		if rigView then table.clear(rigView.restore) end
		for _, joint in rig:GetDescendants() do
			if valid(joint) then joint.Transform = CFrame.identity end
		end
		for _, entry in a.mapped do
			local desc, key = objs[entry[1]], Enum.RigLabel[entry[2]]
			local joint = desc and desc:GetJoint(key)
			if valid(joint) then joint.Transform = desc:GetTposeAdjustment(key) or CFrame.identity end
		end
		local animator = rig:FindFirstChildWhichIsA("Animator", true)
		if animator then animator:StepAnimations(0) end
		return { Animation = H:JSONEncode({ kind = "refresh" }) }
	end
	if not a.pairs then return reply(request, pose()) end
	record(request, a.label, function()
		local flip = CFrame.fromMatrix(Vector3.zero, -Vector3.xAxis, Vector3.yAxis, Vector3.zAxis)
		for _, pair in a.pairs do
			local key = Enum.RigLabel[pair[2]]
			local src, dst = hrd:GetJoint(Enum.RigLabel[pair[1]]), hrd:GetJoint(key)
			if valid(src) and valid(dst) then
				local base = dst.Transform * (hrd:GetTposeAdjustment(key) or CFrame.identity):Inverse()
				hrd:SetTposeAdjustment(key, base:ToObjectSpace(flip * src.Transform * flip))
			end
		end
		return pose()
	end)
end
