-- DataModel bridge only. The native editor owns the timeline, playback clock and edits.
local function animReply(request, value)
	reply(request, { Animation = H:JSONEncode(value) })
end

local function animationFlag(flag)
	pcall(game.DefineFastFlag, game, flag, false)
	local ok, enabled = pcall(game.GetFastFlag, game, flag)
	return ok and enabled
end

local function controller(model)
	return model:FindFirstChildOfClass("Humanoid") or model:FindFirstChildOfClass("AnimationController")
end

local function editableClip(clip)
	return clip:IsA("KeyframeSequence") or clip:IsA("CurveAnimation")
end

local function matchingAttachments(a, b)
	for _, att in a:GetChildren() do
		if att:IsA("Attachment") then
			local other = b:FindFirstChild(att.Name)
			if other and other:IsA("Attachment") then return att, other end
		end
	end
end

local function canUseIK(rig, links)
	local expected = { LowerTorso = "HumanoidRootPart", UpperTorso = "LowerTorso", Head = "UpperTorso" }
	for _, side in {"Left", "Right"} do
		expected[side.."UpperArm"] = "UpperTorso"
		expected[side.."LowerArm"] = side.."UpperArm"
		expected[side.."Hand"] = side.."LowerArm"
		expected[side.."UpperLeg"] = "LowerTorso"
		expected[side.."LowerLeg"] = side.."UpperLeg"
		expected[side.."Foot"] = side.."LowerLeg"
	end
	for name, parent in expected do
		if links[name] ~= parent or not (rig:FindFirstChild(name) and rig:FindFirstChild(parent))
			or not matchingAttachments(rig[name], rig[parent]) then return false end
	end
	return true
end

-- What a joint connects, from the root outwards, and where on either side.
local function ends(joint)
	if joint:IsA("Motor6D") then return joint.Part0, joint.Part1, joint.C0, joint.C1 end
	if joint:IsA("Bone") then return joint.Parent, joint, joint.CFrame, CFrame.identity end
	if joint:IsA("AnimationConstraint") and joint.Attachment0 and joint.Attachment1 then
		return joint.Attachment0.Parent, joint.Attachment1.Parent, joint.Attachment0.CFrame, joint.Attachment1.CFrame
	end
end

-- The edited rig is held while it is deleted. The undo that brings it back gives it the numbers
-- the editor knows, and the animation goes on.
local edited, moved = {}, nil
local leftPlace
local function hold(rig, parts)
	if moved then moved:Disconnect() end
	edited = {[idOf(rig)] = rig}
	for _, part in parts do edited[idOf(part)] = part end
	moved = rig.AncestryChanged:Connect(function()
		if not rig:IsDescendantOf(workspace) then return leftPlace() end
		if api.ids[rig] then return end
		for id, obj in edited do api.ids[obj], objs[id] = id, obj end
		event(H:JSONEncode({ Animation = H:JSONEncode({ kind = "rigBack" }) }))
	end)
end
local function standing(id)
	local rig = objs[id]
	return if rig and rig:IsDescendantOf(workspace) then rig else nil
end

local function selectedRig(request)
	local rig = game:GetService("Selection"):Get()[1]
	while rig and rig:IsDescendantOf(workspace) do
		if rig:IsA("Model") and controller(rig) then break end
		rig = rig.Parent
	end
	if not rig or not rig:IsDescendantOf(workspace) then return animReply(request, { kind = "empty" }) end

	local joints, clips, links, parts = {}, {}, {}, {}
	local constrained = false
	local facePath
	for _, joint in rig:GetDescendants() do
		local parent, child = ends(joint)
		if (joint:IsA("HingeConstraint") or joint:IsA("BallSocketConstraint")) and joint.Attachment0 and joint.Attachment1 then
			constrained = true
		elseif not facePath and joint:IsA("FaceControls") and (joint.Parent:IsA("BasePart") or joint.Parent:IsA("Bone")) then
			facePath = {}
			local node = joint
			while node ~= rig do
				table.insert(facePath, 1, node.Name)
				node = node.Parent
			end
		end
		if parent and child and parent:IsDescendantOf(rig) and child:IsDescendantOf(rig) then
			local part = child:IsA("BasePart")
			if part then
				links[child.Name] = parent.Name
				table.insert(parts, child)
			end
			table.insert(joints, { name = child.Name, parent = parent.Name, part = if part then idOf(child) else nil })
		end
	end
	local function list(folder)
		if not folder then return end
		for _, clip in folder:GetChildren() do
			if editableClip(clip) then
				table.insert(clips, { name = clip.Name, id = idOf(clip), tags = clip:GetTags() })
			end
		end
	end
	local link = rig:FindFirstChild("AnimSaves")
	if link and link:IsA("ObjectValue") then list(link.Value) end
	list(link)
	local r15 = not constrained and canUseIK(rig, links)
	local human = rig:FindFirstChildOfClass("Humanoid")
	hold(rig, parts)
	animReply(request, { kind = "rig", id = idOf(rig), name = rig.Name, joints = joints, clips = clips, walk = human and human.WalkSpeed,
		face_path = facePath, ik = constrained or r15, r15 = r15 })
end

local function readClip(clip)
	local frames = {}
	for _, key in clip:GetKeyframes() do
		local poses, events, index = {}, {}, {}
		for _, pose in key:GetDescendants() do
			if pose:IsA("PoseBase") then
				index[pose] = #poses+1
				table.insert(poses, { name = pose.Name, parent = index[pose.Parent] or 0,
					cf = if pose:IsA("Pose") then { pose.CFrame:GetComponents() } else nil,
					value = if pose:IsA("NumberPose") then pose.Value else nil, weight = pose.Weight,
					style = pose.EasingStyle.Name, direction = pose.EasingDirection.Name })
			elseif pose:IsA("Folder") and pose.Name == "FaceControls" then
				index[pose] = #poses+1
				table.insert(poses, { name = pose.Name, parent = index[pose.Parent] or 0,
					weight = 0, style = "Linear", direction = "In" })
			elseif pose:IsA("KeyframeMarker") and pose.Parent == key then
				table.insert(events, { name = pose.Name, value = pose.Value })
			end
		end
		table.insert(frames, { time = key.Time, name = key.Name, poses = poses, events = events })
	end
	return { kind = "clip", name = clip.Name, looped = clip.Loop, priority = clip.Priority.Name,
		frames = frames, curve = false }
end

local function writeMarkers(clip, frames)
	local curves = {}
	local function insert(name, value, time)
		local curve = curves[name]
		if not curve then
			curve = Instance.new("MarkerCurve")
			curve.Name, curve.Parent = name, clip
			curves[name] = curve
		end
		curve:InsertMarkerAtTime(time, value)
	end
	for _, frame in frames do
		if frame.name ~= "Keyframe" and frame.name ~= "" then insert("NamedKeyframeEvent", frame.name, frame.time) end
		for _, event in frame.events do insert(event.name, event.value, frame.time) end
	end
end

local function child(parent, name, class)
	local obj = parent:FindFirstChild(name)
	if not obj then
		obj = Instance.new(class)
		obj.Name, obj.Parent = name, parent
	end
	return obj
end

local function sequence(data, source, saving)
	local clip = if source then source:Clone() else Instance.new("KeyframeSequence")
	clip.Name = data.name
	clip.Loop = data.looped
	clip.Priority = Enum.AnimationPriority[data.priority]
	if data.curve then
		assert(clip:IsA("CurveAnimation"))
		for _, child in clip:GetChildren() do
			if child:IsA("MarkerCurve") then child:Destroy() end
		end
		local descendants = clip:GetDescendants()
		local added = false
		for _, change in data.channels do
			local index, axis, samples, kind, path, order = table.unpack(change)
			local curve = descendants[index]
			if index == 0 then
				local parent = clip
				for _, part in path do parent = child(parent, part, "Folder") end
				if kind == "position" then
					parent = child(parent, "Position", "Vector3Curve")
				elseif kind == "rotation" then
					local rotation = parent:FindFirstChild("Rotation")
					parent = rotation or child(parent, "Rotation", "EulerRotationCurve")
					if not rotation then parent.RotationOrder = Enum.RotationOrder[order] end
				end
				curve = child(parent, axis, if kind == "quaternion" then "RotationCurve" else "FloatCurve")
				added = true
			end
			assert(curve and curve.Name == axis and (curve:IsA("FloatCurve") or curve:IsA("RotationCurve")))
			local keys, cubic = {}, false
			for i, sample in samples do
				local mode = Enum.KeyInterpolationMode[sample.mode]
				local key = if sample.rotation then RotationCurveKey.new(sample.time, CFrame.new(table.unpack(sample.rotation)), mode)
					else FloatCurveKey.new(sample.time, sample.value, mode)
				key.LeftTangent = if cubic then sample.left else nil
				cubic = sample.mode == "Cubic"
				if cubic then key.RightTangent = sample.right end
				keys[i] = key
			end
			curve:SetKeys(keys)
		end
		local indices
		if saving and added then
			local position = {}
			for i, obj in clip:GetDescendants() do position[obj] = i end
			indices = {}
			for i, obj in descendants do indices[i] = position[obj] end
		end
		writeMarkers(clip, data.frames)
		if indices then return clip, indices end
		return clip
	end
	for _, child in clip:GetChildren() do
		if child:IsA("Keyframe") then child:Destroy() end
	end
	for _, frame in data.frames do
		local key = Instance.new("Keyframe")
		key.Time = frame.time
		key.Name = frame.name
		local nodes = {}
		for i, entry in frame.poses do
			local pose
			if not entry.cf and entry.value == nil then
				pose = Instance.new("Folder")
			elseif entry.value then
				pose = Instance.new("NumberPose")
				pose.Value = entry.value
			else
				pose = Instance.new("Pose")
				pose.CFrame = CFrame.new(table.unpack(entry.cf))
			end
			pose.Name = entry.name
			if pose:IsA("PoseBase") then
				pose.Weight = entry.weight
				pose.EasingStyle = Enum.PoseEasingStyle[entry.style]
				pose.EasingDirection = Enum.PoseEasingDirection[entry.direction]
			end
			nodes[i] = pose
		end
		for i, entry in frame.poses do
			nodes[i].Parent = nodes[entry.parent] or key
		end
		for _, marker in frame.events do
			local event = Instance.new("KeyframeMarker")
			event.Name = marker.name
			event.Value = marker.value
			event.Parent = key
		end
		key.Parent = clip
	end
	return clip
end

-- RigUtils.getAnimSavesFolder's bidirectional links, including pre-ObjectValue rigs.
local function saves(rig)
	local root = child(game:GetService("ServerStorage"), "RBX_ANIMSAVES", "Model")
	if not rig then return child(root, "EmptyAnimSaves", "ObjectValue") end
	local link = rig:FindFirstChild("AnimSaves")
	if not link or not link:IsA("ObjectValue") then
		local legacy = link
		link = Instance.new("ObjectValue")
		link.Name = "AnimSaves"
		link.Parent = rig
		if legacy then
			for _, child in legacy:GetChildren() do child.Parent = link end
			legacy.Parent = nil
		end
	end
	local folder = link.Value
	if not folder or not folder:IsA("ObjectValue") or folder.Value ~= rig then
		folder = Instance.new("ObjectValue")
		folder.Name = rig.Name
		folder.Value = rig
		link.Value = folder
	end
	if not folder.Parent then folder.Parent = root end
	return folder
end

-- Promotion works on an unparented copy. Saving is the first place edit.
local draftId
local function discardDraft(id)
	if not draftId or id ~= draftId then return end
	local clip = objs[id]
	api.ids[clip], objs[id], draftId = nil, nil, nil
	clip:Destroy()
end
local function promote(a)
	local data, hz = a.clip, a.frequency
	local clip = Instance.new("CurveAnimation")
	clip.Name, clip.Loop, clip.Priority = data.name .. " [CHANNELS]", data.looped, Enum.AnimationPriority[data.priority]
	local function tick(t) return math.floor(t * hz + 0.5) / hz end
	writeMarkers(clip, data.frames)
	local tracks = {}
	for _, frame in data.frames do
		local nodes, t = {}, tick(frame.time)
		for i, pose in frame.poses do
			local parent = nodes[pose.parent] or clip
			local node = child(parent, pose.name, if pose.value ~= nil then "FloatCurve" else "Folder")
			nodes[i] = node
			if pose.weight == 0 or not pose.cf and pose.value == nil then continue end
			pose.shape = a.shapes[if pose.style == "CubicV2" then "Cubic" else pose.style]
			local keys = tracks[node] or {}
			tracks[node] = keys
			keys[t] = pose
		end
	end
	local function sorted(map)
		local keys = {}
		for t in map do table.insert(keys, t) end
		table.sort(keys)
		return keys
	end
	local cubic = Enum.KeyInterpolationMode.Cubic
	local function samples(keys, times, get, angular)
		local out = {}
		local function segment(shape, inward, x, u, y, v)
			local dt = y - x
			if dt <= 0 then return end
			local function lerp(t) return if angular then u:Lerp(v, t) else u + (v - u) * t end
			local scale = (if angular then 1 else v - u) / dt
			local k = if angular then 3 else 1
			out[x].right = shape[if inward then k + 1 else k] * scale
			out[y].left = shape[if inward then k else k + 1] * scale
			for _, p in shape[5] do
				local t = tick(x + dt * (if inward then 1 - p[1] else p[1]))
				if t <= x or t >= y then continue end
				out[t] = {value = lerp(if inward then 1 - p[2] else p[2]), mode = cubic,
					left = p[k + (if inward then 3 else 2)] * scale,
					right = p[k + (if inward then 2 else 3)] * scale}
			end
		end
		for _, t in times do
			local pose = keys[t]
			local shape = pose.shape
			out[t] = {value = get(pose), mode = if shape then cubic else Enum.KeyInterpolationMode[pose.style]}
		end
		for i = 1, #times - 1 do
			local x, y = times[i], times[i + 1]
			local pose, u, v = keys[x], out[x].value, out[y].value
			local shape = pose.shape
			if not shape then continue end
			local m = tick((x + y) / 2)
			if pose.direction == "InOut" and x < m and m < y then
				local mid = if angular then u:Lerp(v, 0.5) else (u + v) / 2
				out[m] = {value = mid, mode = cubic}
				segment(shape, true, x, u, m, mid)
				segment(shape, false, m, mid, y, v)
				if pose.style == "Elastic" then out[m] = nil end
			else
				segment(shape, pose.direction == "In", x, u, y, v)
			end
		end
		return out, sorted(out)
	end
	local function fill(curve, axis, angular, points, times)
		local constructor = if angular then RotationCurveKey.new else FloatCurveKey.new
		local function value(i)
			local p = points[times[i]].value
			return if axis then p[axis] else p
		end
		for i, t in times do
			local p = points[t]
			local key = constructor(t, value(i), p.mode)
			if i > 1 and points[times[i-1]].mode == cubic then
				key.LeftTangent = if typeof(p.left) == "Vector3" then p.left[axis] elseif axis and p.left then p.left * (value(i) - value(i-1)) else p.left
			end
			if p.mode == cubic then
				key.RightTangent = if typeof(p.right) == "Vector3" then p.right[axis] elseif axis and p.right and times[i+1] then p.right * (value(i+1) - value(i)) else p.right
			end
			curve:InsertKey(key)
		end
	end
	for node, keys in tracks do
		local times = sorted(keys)
		if node:IsA("FloatCurve") then
			fill(node, nil, false, samples(keys, times, function(p) return p.value end, false))
			continue
		end
		local position = child(node, "Position", "Vector3Curve")
		local vectors, ticks = samples(keys, times, function(p) return Vector3.new(p.cf[1], p.cf[2], p.cf[3]) end, false)
		for _, axis in {"X", "Y", "Z"} do fill(position[axis](position), axis, false, vectors, ticks) end
		local points, steps = samples(keys, times, function(p) return CFrame.new(table.unpack(p.cf)).Rotation end, true)
		if not a.order then
			fill(child(node, "Rotation", "RotationCurve"), nil, true, points, steps)
			continue
		end
		local rotation = child(node, "Rotation", "EulerRotationCurve")
		rotation.RotationOrder = Enum.RotationOrder[a.order]
		local prev
		local middle = Vector3[a.order:sub(2, 2):lower() .. "Axis"]
		for _, t in steps do
			local point = points[t]
			local angles = Vector3.new(point.value:ToEulerAngles(rotation.RotationOrder))
			if prev then
				local function near(v)
					local d = (prev - v) / (2 * math.pi) + Vector3.one * 0.5
					return v + Vector3.new(math.floor(d.X), math.floor(d.Y), math.floor(d.Z)) * (2 * math.pi)
				end
				local other = near(angles + Vector3.one * math.pi - 2 * middle * angles:Dot(middle))
				angles = near(angles)
				if (prev - other).Magnitude < (prev - angles).Magnitude then angles = other end
			end
			point.value, prev = angles, angles
		end
		for _, axis in {"X", "Y", "Z"} do fill(rotation[axis](rotation), axis, false, points, steps) end
	end
	return clip
end

local temporaryAnimators = {}
local function stopPlayback(job)
	if not job then return end
	job.cancelled = true
	local animator = job.animator
	if not animator then return end
	for _, signal in {job.step, job.draw} do signal:Disconnect() end
	if job.track then
		job.track:Stop(0)
		-- Destroyed while it plays, a track goes on and lies over the next preview of the rig.
		if job.rest then job.rest:Stop(0) job.rest:Destroy() end
		if animator.Parent then
			-- A track shown at its end is fading out already, which Stop(0) does not shorten.
			pcall(animator.StepAnimations, animator, 1)
			-- The joints would keep the pose, and AnimationConstraints save theirs with the place. The face too.
			for _, obj in animator.Parent.Parent:GetDescendants() do
				if ends(obj) then
					obj.Transform = CFrame.identity
				elseif obj:IsA("FaceControls") then
					for _, p in game:GetService("ReflectionService"):GetPropertiesOfClass("FaceControls") do
						if p.Owner == "FaceControls" and p.Type.ScriptType == "number" then obj[p.Name] = 0 end
					end
				end
			end
			pcall(animator.StepAnimations, animator, 0)
		end
		job.track:Destroy()
	end
	local users = temporaryAnimators[animator]
	if users then
		temporaryAnimators[animator] = if users > 1 then users - 1 else nil
		if users == 1 then animator:Destroy() end
	end
	job.animator = nil
end
local function loadTrack(job, rig, clip, graph)
	local provider = game:GetService("AnimationClipProvider")
	local animation = Instance.new("Animation")
	if graph then
		animation.Name = "Animation_" .. clip.Name
		animation.AnimationId = provider:RegisterAnimationClip(clip)
	else
		animation.AnimationId = provider:RegisterActiveAnimationClip(clip)
	end
	if job.cancelled then animation:Destroy() return end
	local owner = controller(rig)
	local animator = owner:FindFirstChildOfClass("Animator")
	if not animator then
		animator = Instance.new("Animator")
		animator.Archivable = false
		animator.Parent = owner
		temporaryAnimators[animator] = 0
	end
	if temporaryAnimators[animator] then temporaryAnimators[animator] += 1 end
	job.animator = animator
	local ok, track = pcall(animator.LoadAnimation, animator, animation)
	animation:Destroy()
	if not job.animator then
		if ok then track:Destroy() end
		return
	end
	if not ok then stopPlayback(job) error(track) end
	job.track = track
	return track
end
-- FloorGrid, RigVisualization's bones and the boxes around the picked limbs: shapes in CoreGui, on
-- the rig's root, that move with the pose.
local guides
local function placeGuides(time)
	local root, step, half = guides.root.CFrame, guides.step, guides.step * 5
	local shift = guides.speed * time % step
	for i, line in guides.lines do
		local n = ((i - 1) // 2 - 5) * step
		line.CFrame = if i % 2 == 1 then CFrame.new(n, guides.floor, half + shift)
			else CFrame.new(half, guides.floor, n + shift) * CFrame.Angles(0, math.pi / 2, 0)
	end
	for _, link in guides.bones do
		local at, above = link.bone.TransformedWorldCFrame, link.bone.Parent
		local length = if above:IsA("Bone") then (above.TransformedWorldCFrame.Position - at.Position).Magnitude else 0
		link.at, link.long, link.radius = at.Position, 0, length / 15
		if link.cone then
			local to = link.to and link.to.TransformedWorldCFrame.Position
			link.long = if to then (to - at.Position).Magnitude elseif above:IsA("Bone") then length * 0.75 else 1
			at = if to and link.long > 0 then CFrame.lookAt(at.Position, to) else at * CFrame.Angles(math.pi / 2, 0, 0)
			link.radius, link.look = link.long / 15, at.LookVector
			link.shape.Height = link.long
		end
		link.shape.Radius = link.radius
		link.shape.CFrame = root:ToObjectSpace(at)
	end
end
local function setGuides(a)
	if guides then guides.folder:Destroy() guides = nil end
	local rig = objs[a.rig]
	local root = rig and (rig:FindFirstChild("HumanoidRootPart") or rig.PrimaryPart or rig:FindFirstChildWhichIsA("BasePart", true))
	if not root then return end
	local folder, extents = Instance.new("Folder"), rig:GetExtentsSize()
	folder.Name = "AnimationGuides"
	guides = {folder = folder, rig = rig, root = root, lines = {}, bones = {}, speed = a.speed,
		step = (math.max(extents.X, extents.Z) + 3) / 10,
		-- Right on the ground, the lines across are lost in it.
		floor = rig:GetModelCFrame().Y - extents.Y / 2 - root.Position.Y + 0.05}
	local function shape(class, adornee)
		local new = Instance.new(class)
		new.Archivable, new.Adornee, new.Parent = false, adornee, folder
		return new
	end
	for i = 1, if a.grid then 22 else 0 do
		local line = shape("LineHandleAdornment", root)
		line.Thickness, line.Length, line.Color3 = 2, guides.step * 10, Color3.new(1, 1, 1)
		guides.lines[i] = line
	end
	-- The bones in a jointed head are the face's, which the Face Editor moves.
	local head
	for _, obj in rig:GetDescendants() do
		local _, child = ends(obj)
		if child and child:IsA("BasePart") and child:FindFirstChildOfClass("FaceControls") then head = child end
	end
	for _, obj in rig:GetDescendants() do
		local picked = table.find(a.names, obj.Name)
		if picked and obj:IsA("BasePart") then
			local box = shape("SelectionBox", obj)
			box.StudioSelectionBox, box.LineThickness, box.Transparency, box.SurfaceTransparency = true, 1, 0.5, 0.8
		elseif a.bones and obj:IsA("Bone") and not (head and obj:IsDescendantOf(head)) then
			local function link(class, to)
				local new = shape(class, root)
				new.AlwaysOnTop, new.Transparency = true, 0.3
				new.Color3 = if picked then Color3.fromRGB(13, 105, 172) else Color3.fromRGB(207, 88, 224)
				table.insert(guides.bones, {shape = new, bone = obj, to = to, cone = class == "ConeHandleAdornment"})
			end
			link("SphereHandleAdornment")
			local leaf = true
			for _, below in obj:GetChildren() do
				if below:IsA("Bone") then leaf = false link("ConeHandleAdornment", below) end
			end
			if leaf then link("ConeHandleAdornment") end
		end
	end
	folder.Parent = game:GetService("CoreGui")
end
-- The bone nearest to the viewer, within a few pixels of the ray: they are drawn over the parts.
local function boneAt(ray)
	local best, found = math.huge, nil
	for _, link in guides.bones do
		local away, look = link.at - ray.Origin, link.look or ray.Direction
		local slant = look:Dot(ray.Direction)
		local along = if 1 - slant * slant < 1e-6 then 0
			else math.clamp((slant * away:Dot(ray.Direction) - away:Dot(look)) / (1 - slant * slant), 0, link.long)
		local point = away + look * along
		local depth = point:Dot(ray.Direction)
		if depth > 0 and depth < best and (point - ray.Direction * depth).Magnitude < math.max(link.radius, depth * 0.004) then
			best, found = depth, link.bone
		end
	end
	return found
end
local preview
local function stopPreview()
	stopPlayback(preview)
	preview = nil
end
leftPlace = stopPreview
local stepOptions = { automaticScalingEnabledOverride = false, retargetingEnabledOverride = false }
-- The rig stands in the clip's pose from PreRender to Heartbeat, while a picture is drawn, and at
-- rest between them: the place saves the pose of an AnimationConstraint, whoever saves it.
local function show(job, dt)
	if not api.posed(true) then return end
	job.shown = true
	job.rest:Stop(0)
	if not job.time then return job.animator:StepAnimations(dt) end
	job.track.TimePosition = job.time
	job.animator:StepAnimationsInternal(0, stepOptions)
	if guides then placeGuides(job.time) end
end
local function settle(job)
	job.shown = false
	job.rest:Play(0, 1, 0)
	job.animator:StepAnimationsInternal(0, stepOptions)
	api.posed(false)
end
-- A clip above the previewed one that holds every joint at rest.
local function loadRest(job, rig)
	local clip, key, parents, poses = Instance.new("KeyframeSequence"), Instance.new("Keyframe"), {}, {}
	key.Parent = clip
	for _, joint in rig:GetDescendants() do
		local parent, child = ends(joint)
		if parent and child then parents[child] = parent end
	end
	local function pose(node)
		if not poses[node] then
			poses[node] = Instance.new("Pose")
			poses[node].Name = node.Name
			poses[node].Parent = if parents[node] then pose(parents[node]) else key
		end
		return poses[node]
	end
	for node in parents do pose(node) end
	local animation = Instance.new("Animation")
	animation.AnimationId = game:GetService("AnimationClipProvider"):RegisterActiveAnimationClip(clip)
	job.rest = job.animator:LoadAnimation(animation)
	job.rest.Priority, job.rest.Looped = Enum.AnimationPriority.Action4, true
end
-- Plays the job's track in the pictures; without a time to stand at, `draw` moves it on.
local function drawPosed(job, rig, draw)
	loadRest(job, rig)
	job.track.Priority = Enum.AnimationPriority.Action3
	job.track:Play(0, 1, if job.time then 0 else 1)
	job.draw = Run.PreRender:Connect(draw)
	job.step = Run.Heartbeat:Connect(function() if job.shown then settle(job) end end)
end
-- What a tool reads off the rig is the pose in the picture.
local function inPose(read)
	return function(...)
		local job = preview
		local rested = job and job.rest and not job.shown
		if rested then show(job) end
		local result = read(...)
		if rested then settle(job) end
		return result
	end
end
-- The limb under the cursor; what hangs on the rig lets the one below it be picked.
local function limbAt(rig, ray)
	local bone = guides and boneAt(ray)
	if bone then return bone end
	local limbs, others = {}, {}
	for _, obj in rig:GetDescendants() do
		local parent, child = ends(obj)
		if parent and child then limbs[child] = true end
	end
	for _, obj in rig:GetDescendants() do
		if obj:IsA("BasePart") and not limbs[obj] then table.insert(others, obj) end
	end
	local params = RaycastParams.new()
	params.FilterDescendantsInstances = others
	params.BruteForceAllSlow = true
	local hit = workspace:Raycast(ray.Origin, ray.Direction * 10000, params)
	return if hit and limbs[hit.Instance] then hit.Instance else nil
end
handlers._limb = inPose(function(ray)
	return guides and limbAt(guides.rig, ray)
end)

local importJob
local published
local function cancelImport()
	local job = importJob
	importJob = nil
	if job and job.session then job.session:Cancel() end
end
local toolActions = {}
-- RigIK. Solve against a disposable assembly so authored joints and anchors stay untouched.
local ikDrag
toolActions.ik = inPose(function(request, a)
	if ikDrag and (ikDrag.part ~= a.part or not a.delta) then
		ikDrag.rig:Destroy()
		ikDrag = nil
	end
	if a.clear then return reply(request, nil) end
	local source, part = objs[a.rig], objs[a.part]
	if not (part and source and part:IsDescendantOf(source) and game:GetService("RunService"):IsEdit()) then
		return animReply(request, {kind = "ik"})
	end
	if not a.delta then
		local p = part.Position
		return animReply(request, {kind = "ik", point = {p.X, p.Y, p.Z}})
	end
	local rig = if ikDrag then ikDrag.rig else source:Clone()
	if not rig then return animReply(request, {kind = "ik"}) end
	local at, moving
	local ok, result = pcall(function()
		if not ikDrag then
			rig.Archivable = false
			local selected = rig:FindFirstChild(part.Name, true)
			local pins, links, limits, chain, joints = {}, {}, {}, {}, {}
			for _, name in a.pins do pins[name] = true end
			for _, obj in rig:GetDescendants() do
				if obj:IsA("BasePart") then
					obj.Anchored = pins[obj.Name] == true and obj ~= selected or obj.Name == "HumanoidRootPart"
					obj.CanCollide = false
				elseif obj:IsA("HingeConstraint") or obj:IsA("BallSocketConstraint") then
					if obj.Attachment0 and obj.Attachment1 then limits[obj.Attachment1.Parent] = obj end
				elseif not obj:IsA("Bone") then
					local p, q, c0, c1 = ends(obj)
					if p and q and p:IsDescendantOf(rig) and q:IsDescendantOf(rig) then
						links[q] = {joint = obj, parent = p, c0 = c0, c1 = c1, offset = c0 * c1:Inverse()}
					end
				end
			end
			-- Only what lies between the root and the picked and pinned limbs comes loose.
			for limb in links do
				if limb ~= selected and not pins[limb.Name] then continue end
				while links[limb] do
					chain[limb] = true
					limb = links[limb].parent
				end
			end
			local hinge = {LowerArm = {0, 135}, LowerLeg = {-135, -10}, UpperTorso = {-90, 90}}
			local ball = {Foot = {20}, UpperLeg = {80, -3, 3}, UpperArm = {170}, Hand = {20, 0, 0}, Head = {30}}
			for q in chain do
				local link, limit = links[q], limits[q]
				local p, key = link.parent, q.Name:gsub("^Left", ""):gsub("^Right", "")
				local h, b = hinge[key], ball[key]
				if a.r15 and (h or b) then
					limit = Instance.new(if h then "HingeConstraint" else "BallSocketConstraint")
					limit.Attachment0, limit.Attachment1 = matchingAttachments(p, q)
					limit.LimitsEnabled = key ~= "Foot"
					if h then
						limit.LowerAngle, limit.UpperAngle = h[1], h[2]
					else
						limit.UpperAngle = b[1]
						if b[2] then
							limit.TwistLimitsEnabled = true
							limit.TwistLowerAngle, limit.TwistUpperAngle = b[2], b[3]
						end
					end
					limit.Parent = q
				end
				if limit then
					limit.Enabled = true
					if limit:IsA("BallSocketConstraint") and chain[p] then
						-- The cone opens along the limb: to the next joint's part, or from the last one.
						local along = link.offset.Position
						for _, other in links do
							if other.parent == q then along = other.offset.Position end
						end
						limit.Attachment0.Axis, limit.Attachment1.Axis = along.Unit, along.Unit
					end
				end
				link.joint.Enabled = false
				table.insert(joints, {p, q, link.c0, link.c1, p.CFrame:ToObjectSpace(q.CFrame)})
			end
			ikDrag = {rig = rig, part = a.part, selected = selected, joints = joints, origin = selected.CFrame, orders = a.orders}
		end
		local selected, joints = ikDrag.selected, ikDrag.joints
		local camera, cf = workspace.CurrentCamera, ikDrag.origin
		local dx, dy = table.unpack(a.delta)
		local target
		if a.rotate then
			target = cf * CFrame.Angles(math.rad(dy), math.rad(dx), 0)
		else
			local pos = camera:WorldToViewportPoint(cf.Position)
			local screen = handlers._screen()
			local ray = camera:ViewportPointToRay(pos.X + dx * screen.Width, pos.Y + dy * screen.Height)
			local normal = camera.CFrame.LookVector
			local distance = (cf.Position - ray.Origin):Dot(normal) / ray.Direction:Dot(normal)
			target = cf + (ray.Origin + ray.Direction * distance - cf.Position)
		end
		rig.Parent = workspace
		-- One solve goes a small part of the way. Go on while there is time in this picture; the
		-- shell asks again until the limb stands still.
		local start, last = os.clock()
		repeat
			last = selected.CFrame
			workspace:IKMoveTo(selected, target, a.translation, a.rotation, Enum.IKCollisionsMode.NoCollisions)
			moving = not selected.CFrame:FuzzyEq(last, 0.001)
		until not moving or os.clock() - start > 0.008
		local changes = {}
		for _, joint in joints do
			local p, q, c0, c1, before = table.unpack(joint)
			local relative = p.CFrame:ToObjectSpace(q.CFrame)
			if joint[6] or not relative:FuzzyEq(before) then
				joint[6] = true
				local transform = c0:Inverse() * relative * c1
				local order = Enum.RotationOrder[ikDrag.orders[q.Name] or a.order]
				changes[q.Name] = {{transform:GetComponents()}, {transform:ToEulerAngles(order)}}
			end
		end
		at = selected.Position
		return changes
	end)
	if not ok or a.finish then
		rig:Destroy()
		ikDrag = nil
	else
		rig.Parent = nil
	end
	if not ok then error(result) end
	animReply(request, {kind = "ik", changes = result, point = {at.X, at.Y, at.Z}, moving = moving})
end)

-- The clip editor's DraggerSchema: what the cursor is over, where the joints of the picked limbs
-- are, and their poses once the handles stand at `to`.
local limbs
toolActions.pose = inPose(function(request, a)
	if a.to then
		local turn, changes = CFrame.new(table.unpack(a.to)) * limbs[#limbs].frame:Inverse(), {}
		for _, limb in limbs do
			local transform = limb.base:Inverse() * turn * limb.frame
			local order = Enum.RotationOrder[a.orders[limb.name] or a.order]
			changes[limb.name] = {{transform:GetComponents()}, {transform:ToEulerAngles(order)}}
		end
		return animReply(request, {kind = "pose", changes = changes})
	end
	local rig = standing(a.rig)
	if not rig then return animReply(request, {kind = "pose"}) end
	if a.at then
		local limb = limbAt(rig, workspace.CurrentCamera:ViewportPointToRay(handlers._point(a.at[1], a.at[2], 1, 1)))
		return animReply(request, {kind = "pose", name = limb and limb.Name})
	end
	local joints, byName = {}, {}
	for _, obj in rig:GetDescendants() do
		local p, q, c0, c1 = ends(obj)
		if p and q then
			joints[q] = {p, c0, c1, obj}
			byName[q.Name] = q
		end
	end
	-- Part.CFrame follows Transform only in the next step.
	local function place(node)
		local joint = joints[node]
		if not joint then return node.CFrame end
		local base = place(joint[1]) * joint[2]
		local frame = base * joint[4].Transform
		return frame * joint[3]:Inverse(), base, frame
	end
	limbs = {}
	for _, name in a.names do
		local node = byName[name]
		local above = node and joints[node][1]
		-- A limb follows the picked one it hangs on.
		while above and not table.find(a.names, above.Name) do above = joints[above] and joints[above][1] end
		if node and not above then
			local _, base, frame = place(node)
			table.insert(limbs, {name = name, base = base, frame = frame})
		end
	end
	local last = limbs[#limbs]
	animReply(request, {kind = "pose", frame = if last then {last.frame:GetComponents()} else nil})
end)

-- FaceControlsEditorWindow's focusFace.
toolActions.face = inPose(function(request, a)
	local rig, camera = standing(a.rig), workspace.CurrentCamera
	local controls = rig and rig:FindFirstChildWhichIsA("FaceControls", true)
	local head = controls and controls.Parent
	if head and head:IsA("BasePart") then
		local far = 1.5 * head.Size.Y / 1.2 * math.tan(math.rad(35)) / math.tan(math.rad(camera.FieldOfView / 2))
		camera.CFrame = CFrame.lookAt(head.Position + head.CFrame.LookVector * (far + head.Size.Z / 2), head.Position)
		camera.Focus = head.CFrame
	end
	animReply(request, {kind = "face"})
end)

toolActions.guides = function(request, a)
	setGuides(a)
	if guides then placeGuides(if preview then preview.time else 0) end
	animReply(request, {kind = "refresh"})
end

serve("animation", function(request, a)
	if toolActions[a.action] then return toolActions[a.action](request, a) end
	if a.action == "fileImport" and a.cancel then
		cancelImport()
		return animReply(request, { kind = "cancel" })
	end
	if a.action == "discard" then
		discardDraft(a.id)
		return reply(request, nil)
	end
	if a.action == "stop" then
		stopPreview()
		return animReply(request, { kind = "refresh" })
	end
	if a.action == "settings" then
		-- AnimationClipEditorPlugin restores these at mount; SettingsMenu writes them.
		if a.key then
			plugin:SetSetting(a.key, a.value)
			return reply(request, nil)
		end
		local values = {}
		for _, key in a.keys do
			values[key] = plugin:GetSetting(key)
		end
		return animReply(request, { kind = "settings", values = values })
	end
	assert(Run:IsEdit(), a.runningError)
	if a.action == "inspect" then
		selectedRig(request)
	elseif a.action == "promote" then
		local clip = promote(a)
		discardDraft(draftId)
		draftId = idOf(clip)
		animReply(request, { kind = "draft", id = draftId })
	elseif a.action == "read" then
		animReply(request, readClip(objs[a.id]))
	elseif a.action == "pickFile" then
		local service = game:GetService("AssetImportService")
		local path = service:PickMeshFileWithPrompt()
		if not path or path == "" then return animReply(request, { kind = "cancel" }) end
		cancelImport()
		local job = {}
		importJob = job
		local session = service:StartSessionWithPathAsync(path)
		if importJob ~= job then
			session:Cancel()
			return animReply(request, { kind = "cancel" })
		end
		job.session = session
		local tree = session:GetImportTree()
		if not tree then
			cancelImport()
			return animReply(request, { kind = "fileError" })
		end
		local extended = game:GetEngineFeature("ACEExtendedRestPoseOptions")
		local tracks = {}
		if extended then
			for i, seq in session:GetKeyframeSequences() do
				tracks[i] = if seq.Name ~= "" then seq.Name else "Animation " .. i
			end
		end
		local r15 = tree.RigType == Enum.RigType.R15
		if importJob ~= job then return animReply(request, { kind = "cancel" }) end
		animReply(request, { kind = "fileOptions", tracks = tracks, extended = extended, selected = {if r15 then 0 else 1, 0, 0, 0} })
	elseif a.action == "fileImport" then
		local job, rig = importJob, objs[a.rig]
		if not job or not job.session then return animReply(request, { kind = "cancel" }) end
		local session = job.session
		assert(rig:IsDescendantOf(workspace))
		session:GetImportTree().RigType = if a.r15 then Enum.RigType.R15 else Enum.RigType.Custom
		local rest = Enum.RestPoseModel[a.rest]
		local sequences = if a.rest == "FromCustomClip" or a.rest == "FromRigInFileZeroedRotations"
			then session:GetKeyframeSequencesForSelectedRestPoseWithClip(rig, rest, a.pose)
			else session:GetKeyframeSequencesForSelectedRestPose(rig, rest)
		if importJob ~= job then return animReply(request, { kind = "cancel" }) end
		importJob = nil
		local selected = sequences[a.track]
		if not selected then return animReply(request, { kind = "cancel" }) end
		selected.Loop = false
		local data = readClip(selected)
		data.kind, data.scale, data.saves = "fileClip", a.scale, {}
		record(request, a.label, function()
			local folder, indices = saves(rig), {}
			for _, seq in sequences do
				local old = folder:FindFirstChild(seq.Name)
				if old then assert(editableClip(old)) old.Parent = nil end
				seq.Parent = folder
				local i = indices[seq.Name] or #data.saves + 1
				indices[seq.Name] = i
				data.saves[i] = { id = idOf(seq), name = seq.Name, tags = seq:GetTags() }
			end
			return { Animation = H:JSONEncode(data) }
		end)
	elseif a.action == "publish" then
		-- Asset Configuration says by its Guid that the clip is uploaded, and whether the one here
		-- is to go (ExportAnimation).
		local clip = objs[a.id]
		assert(clip and editableClip(clip) and clip:IsDescendantOf(game:GetService("ServerStorage")))
		if published then published:Disconnect() end
		published = game:GetService("MemStorageService"):Bind("AnimationClipPublished", function(payload)
			local info = H:JSONDecode(payload)
			if not table.find(info.guids, clip.Guid:lower()) then return end
			published:Disconnect()
			if info.deleteLocal then clip:Destroy() end
		end)
		game:GetService("StudioAssetService"):ShowSaveToRoblox({ clip }, Enum.AssetType.Animation, false)
		reply(request, nil)
	elseif a.action == "export" then
		local export = plugin:GetPluginComponent("AssetExportController")
		if export then
			export:RequestAnimationExportAsync(edited[a.rig], sequence(a.clip, if a.clip.curve then objs[a.id] else nil))
		end
		reply(request, nil)
	elseif a.action == "save" or a.action == "import" then
		local rig = assert(edited[a.rig])
		local importing = a.action == "import"
		local clip, indices
		if importing then
			local ok, id = pcall(function() return plugin:PromptForExistingAssetId("Animation") end)
			if not ok or (tonumber(id) or 0) <= 0 then return animReply(request, { kind = "cancel" }) end
			local provider = game:GetService("AnimationClipProvider")
			ok, clip = pcall(provider.GetAnimationClipById, provider, id, false)
			assert(ok and clip and editableClip(clip), a.invalid)
		else
			clip, indices = sequence(a.clip, objs[a.id], true)
		end
		record(request, a.label, function()
			local folder = saves(rig)
			local old = folder:FindFirstChild(clip.Name)
			if old then
				assert((importing or old == objs[a.replace]) and editableClip(old))
				old.Parent = nil
			end
			clip.Parent = folder
			if importing then
				return { Animation = H:JSONEncode({ kind = "imported", id = idOf(clip), name = clip.Name, tags = clip:GetTags() }) }
			end
			for _, tag in clip:GetTags() do clip:RemoveTag(tag) end
			clip:AddTag(tostring(os.time()))
			discardDraft(a.id)
			return { Animation = H:JSONEncode({ kind = "saved", id = idOf(clip), name = clip.Name, indices = indices }) }
		end)
	elseif a.action == "seek" then
		-- A null reply: the shell requests the frame with the seek, and edit jobs drain in
		-- PreRender of the step that renders it.
		if a.id or a.clip then
			stopPreview()
			local rig = standing(a.rig)
			if not rig then return reply(request, nil) end
			local clip = if a.clip then sequence(a.clip, if a.clip.curve then objs[a.id] else nil) else objs[a.id]
			local job = { time = a.time }
			preview = job
			local track = loadTrack(job, rig, clip)
			if not track then return reply(request, nil) end
			drawPosed(job, rig, function() show(job) end)
		elseif preview then
			preview.time = a.time
		end
		if preview and preview.rest then show(preview) end
		reply(request, nil)
	end
end)
