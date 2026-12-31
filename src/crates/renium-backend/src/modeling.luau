-- Engine access only. The native tools own their state, geometry and interaction.
local Selection = game:GetService("Selection")
local preview

local function selectionBoxes()
	local objects = {}
	local active = Selection.ActiveInstance
	for _, obj in Selection:Get() do
		local basis, size
		if obj:IsA("BasePart") and obj ~= workspace.Terrain then
			basis, size = obj.CFrame, obj.Size
		elseif obj:IsA("Model") then
			basis, size = obj:GetBoundingBox()
		end
		if basis then
			table.insert(objects, { id = idOf(obj), basis = {basis:GetComponents()}, size = {size.X, size.Y, size.Z} })
		end
	end
	return { objects = objects, active = active and idOf(active), name = active and active.Name }
end

local function draw(handles)
	if preview then preview:Destroy() preview = nil end
	if #handles == 0 then return end
	preview = Instance.new("Folder")
	preview.Name = "AlignToolPreviewUI"
	for _, h in handles do
		local handle = Instance.new(h.kind .. "HandleAdornment")
		handle.Adornee = workspace.Terrain
		handle.Color3 = Color3.fromRGB(253, 244, 161)
		handle.CFrame = CFrame.new(unpack(h.frame))
		for key, value in h.properties do
			handle[key] = if key == "Size" then Vector3.new(unpack(value)) else value
		end
		handle.Parent = preview
	end
	preview.Parent = game:GetService("CoreGui")
end

local function weld(p, q, face)
	local joint = Instance.new("Weld")
	joint.Part0, joint.C0 = p, if face then p.CFrame:ToObjectSpace(face) else CFrame.identity
	joint.Part1, joint.C1 = q, if face then q.CFrame:ToObjectSpace(face) else p.CFrame
	joint.Parent = p
end

-- Apply one rigid delta without pulling a connected assembly along with it.
local function translate(obj, delta, join)
	local motors = {}
	local parts = if obj:IsA("BasePart") then {obj} else obj:GetDescendants()
	for _, part in parts do
		if not part:IsA("BasePart") then continue end
		for _, joint in part:GetJoints() do
			if not joint:IsA("JointInstance") then continue end
			local other = if joint.Part0 == part then joint.Part1 else joint.Part0
			if not other or other == obj or other:IsDescendantOf(obj) then continue end
			if joint:IsA("Motor6D") then
				joint.Enabled = false
				motors[joint] = part
			else
				joint.Parent = nil
			end
		end
	end
	obj:PivotTo(obj:GetPivot() + delta)
	for motor, part in motors do
		local side = if motor.Part0 == part then "C0" else "C1"
		motor[side] = motor[side] - part.CFrame:VectorToObjectSpace(delta)
		motor.Enabled = true
	end
	if join then
		local terrain = workspace.Terrain
		for _, p in parts do
			if p:IsA("BasePart") and p ~= terrain and table.find(p:GetTouchingParts(), terrain) then
				weld(p, terrain)
			end
		end
	end
end

-- DraggerFramework/JointPairs broad phase. Ask the workspace for the neighbors
-- of each destination before recording the move and the resulting welds together.
local function neighbors(moves)
	local bodies, parts, pairs = {}, {}, {}
	local characters = {}
	local function character(parent)
		if not parent then return false end
		if characters[parent] == nil then
			characters[parent] = parent:FindFirstChildWhichIsA("Humanoid") ~= nil or character(parent.Parent)
		end
		return characters[parent]
	end
	local function body(p, delta)
		local cf, s = p.CFrame + delta, p.Size
		return {id = idOf(p), basis = {cf:GetComponents()}, size = {s.X,s.Y,s.Z},
			shape = if p:IsA("Part") then p.Shape.Name else p.ClassName}
	end
	for _, move in moves do
		local obj, delta = objs[move[1]], Vector3.new(unpack(move[2]))
		for _, p in (if obj:IsA("BasePart") then {obj} else obj:GetDescendants()) do
			if p:IsA("BasePart") then
				table.insert(parts, p)
				bodies[p] = {delta = delta, owner = obj, data = body(p, delta)}
			end
		end
	end
	for i, p in parts do
		if character(p.Parent) then continue end
		local a = bodies[p]
		local pos = p.Position + a.delta
		local half = p.Size.Magnitude / 2
		local r = Vector3.one * (half + 0.1)
		local function close(q, destination)
			return (destination - pos).Magnitude <= half + q.Size.Magnitude / 2 + 0.05 and not character(q.Parent)
		end
		for _, q in workspace:FindPartsInRegion3WithIgnoreList(Region3.new(pos-r,pos+r), parts, 10000) do
			if q ~= workspace.Terrain and close(q, q.Position) then
				table.insert(pairs, {a.data, body(q, Vector3.zero)})
			end
		end
		for j = 1, i-1 do
			local q, b = parts[j], bodies[parts[j]]
			if a.owner ~= b.owner and close(q, q.Position + b.delta) then
				table.insert(pairs, {a.data, b.data})
			end
		end
	end
	return pairs
end

local Physics = game:GetService("PhysicsService")
local worldModels

local function collisionWorld(a)
	if worldModels == nil then
		-- Common/defineLuaFlags and Plugin/getEngineFeatureMultiworldCollisionGroups
		pcall(function() game:DefineFastFlag("CGEMultiworldUpdateEnabled2", false) end)
		worldModels = false
		if game:GetEngineFeature("MultiworldCollisionGroups") and game:GetFastFlag("CGEMultiworldUpdateEnabled2") then
			worldModels = game:GetService("CollectionService"):CreateCollection("WorldModel", game)
		end
	end
	if not worldModels then return Physics end
	local world = a.world and objs[a.world]
	if world ~= workspace and not (world and world.Parent and world:IsA("WorldModel")) then world = nil end
	if world and not a.follow then return world end
	local selection = Selection:Get()
	if #selection == 1 then
		local item = selection[1]
		if item:IsA("WorldModel") then return item end
		local owner = item:FindFirstAncestorWhichIsA("WorldModel")
		if owner then return owner end
		if item:IsDescendantOf(workspace) then return workspace end
	end
	return world or workspace
end

local function selectedParts()
	local parts = {}
	for _, root in Selection:Get() do
		if not pcall(function() return root.Name end) then continue end
		if root:IsA("BasePart") then table.insert(parts, root) end
		for _, part in root:GetDescendants() do
			if part:IsA("BasePart") then table.insert(parts, part) end
		end
	end
	return parts
end

local function groupParts(name, world)
	local parts = {}
	local root = if worldModels then world else workspace
	for _, item in root:GetDescendants() do
		if not item:IsA("BasePart") or item.CollisionGroup ~= name then continue end
		if worldModels and (item:FindFirstAncestorWhichIsA("WorldModel") or workspace) ~= root then continue end
		table.insert(parts, item)
	end
	return parts
end

local function groups(world)
	local names, disabled, selected = {}, {}, {}
	local state = { names = names }
	if worldModels then
		local worlds = {{id = idOf(workspace), name = "Workspace", path = "Workspace"}}
		worldModels:ForEach(function(w)
			table.insert(worlds, {id = idOf(w), name = w.Name, path = w:GetFullName(), shared = w.UseWorkspaceCollisionGroups})
		end)
		state.worlds = worlds
		state.world = idOf(world)
	end
	for _, group in world:GetRegisteredCollisionGroups() do
		table.insert(names, group.name)
		for _, other in names do
			if not world:CollisionGroupsAreCollidable(group.name, other) then
				table.insert(disabled, {group.name, other})
			end
		end
	end
	local seen = {}
	for _, part in selectedParts() do
		local name = part.CollisionGroup
		if not seen[name] then table.insert(selected, name) seen[name] = true end
	end
	state.disabled, state.selected = disabled, selected
	return state
end

local function editGroups(a, world)
	if a.op == "source" then
		world.UseWorkspaceCollisionGroups = a.shared
	elseif a.op == "create" then
		world:RegisterCollisionGroup(a.name)
	elseif a.op == "delete" then
		world:UnregisterCollisionGroup(a.name)
	elseif a.op == "rename" then
		world:RenameCollisionGroup(a.name, a.new)
		for _, part in groupParts(a.name, world) do part.CollisionGroup = a.new end
	elseif a.op == "assign" then
		for _, part in selectedParts() do part.CollisionGroup = a.name end
	elseif a.op == "collide" then
		if a.register then world:RegisterCollisionGroup(a.register) end
		world:CollisionGroupSetCollidable(a.name, a.other, a.value)
	end
end

local function pathData(path, sample)
	if not path or not path:IsA("Path2D") then return false end
	local parent = path.Parent
	if not parent or not parent:IsA("GuiBase2d") then return false end
	local gui = parent
	while gui and not (gui:IsA("ScreenGui") or gui:IsA("SurfaceGui")) do
		if not (gui:IsA("GuiBase2d") or gui:IsA("Folder")) then return false end
		gui = gui.Parent
	end
	if not gui then return false end
	local surface
	if gui:IsA("SurfaceGui") then
		local part = gui.Adornee or gui.Parent
		if not part or not part:IsA("BasePart") then return false end
		local s = part.Size
		surface = { part = idOf(part), face = gui.Face.Name, frame = {part.CFrame:GetComponents()},
			size = {s.X, s.Y, s.Z}, canvas = {gui.AbsoluteSize.X, gui.AbsoluteSize.Y} }
	elseif gui:IsDescendantOf(workspace) then return false end
	local function dim(u)
		return {u.X.Scale, u.X.Offset, u.Y.Scale, u.Y.Offset}
	end
	local control = path:GetControlPoints()
	local points = table.create(#control)
	for i, p in control do
		points[i] = {dim(p.Position), dim(p.LeftTangent), dim(p.RightTangent)}
	end
	local pos, size, screen = parent.AbsolutePosition, parent.AbsoluteSize, handlers._screen()
	local curve
	if sample and #points > 1 then
		-- Util/getClosestControlPointToPosition takes these engine samples on every
		-- mouse move. Send them once per curve edit for native hit testing instead.
		curve = table.create(501)
		for i = 0, 500 do curve[i+1] = dim(path:GetPositionOnCurve(i / 500)) end
	end
	local rect = if #points > 0 then path:GetBoundingRect() else Rect.new(0, 0, 0, 0)
	return {id = idOf(path), screen = {screen.Min.X, screen.Min.Y, screen.Width, screen.Height}, origin = {pos.X,pos.Y}, size = {size.X,size.Y},
		bounds = {rect.Min.X, rect.Min.Y, rect.Max.X, rect.Max.Y},
		angle = if parent:IsA("GuiObject") then parent.AbsoluteRotation else 0,
		closed = path.Closed, points = points, surface = surface, curve = curve}
end

-- getSoftSnaps.thresholdCast refines the block contact with a short ray on
-- the same part. Reuse the two filters for the entire mouse-down query.
local function softSnaps(a)
	local studio = settings().Studio
	local count, margin = studio.DraggerMaxSoftSnaps, studio.DraggerSoftSnapMarginFactor
	if count <= 0 or margin <= 0 then return false end
	local cf = CFrame.new(table.unpack(a.frame))
	local axis = Vector3.new(table.unpack(a.axis))
	local size = Vector3.new(table.unpack(a.size)):Min(Vector3.one * 511)
	local selected, points = Selection:Get(), {}
	local thin = select(2, pcall(game.DefineFastFlag, game, "DraggerSoftSnapHandleThinParts", false)) == true
	local params, probe = RaycastParams.new(), RaycastParams.new()
	for _, p in {params, probe} do
		p.BruteForceAllSlow, p.CollisionGroup = true, "StudioSelectable"
	end
	probe.FilterType = Enum.RaycastFilterType.Include
	local pt
	local function refine(hit, origin, dir, own)
		if not own and math.abs(hit.Normal:Dot(dir)) < 0.3 then return nil end
		local part = hit.Instance
		local wedge = part:IsA("WedgePart") or part:IsA("CornerWedgePart")
			or part:IsA("Part") and (part.Shape == Enum.PartType.Wedge or part.Shape == Enum.PartType.CornerWedge)
		local center = if wedge then part.Position - part.CFrame.YVector * (part.Size.Y / 4) else part.Position
		local side = center - hit.Position
		side -= dir * side:Dot(dir)
		local at = if side.Magnitude > 0.05 then hit.Position + side.Unit * 0.05 else hit.Position
		probe.FilterDescendantsInstances = {part}
		local face = workspace:Raycast(at - dir * 0.1, dir * 0.2, probe)
		if not face or face.Distance ~= face.Distance or face.Normal ~= face.Normal then return nil end
		local normal = face.Normal
		if math.abs(normal:Dot(dir)) < 0.3 then
			if not own then return nil end
			normal = dir
		end
		local d = (face.Position - origin):Dot(normal) / dir:Dot(normal)
		pt = origin + dir * d
		if thin and part:IsA("Part") then
			local rel = part.CFrame:PointToObjectSpace(pt):Abs()
			local localDir = part.CFrame:VectorToObjectSpace(dir):Abs()
			for _, key in {"X", "Y", "Z"} do
				if part.Size[key] < 0.05 and math.abs(rel[key] - 0.025) < 0.001 then
					d += (0.05 - part.Size[key]) * 0.5 / localDir[key]
					pt = origin + dir * d
					break
				end
			end
		end
		if not own then return d end
		local function edge(x, n)
			return if math.abs(math.abs(x) - n/2) < 0.2 then math.sign(x) * n/2 else x
		end
		local rel, sz = part.CFrame:PointToObjectSpace(pt), part.Size
		pt = part.CFrame:PointToWorldSpace(Vector3.new(edge(rel.X, sz.X), edge(rel.Y, sz.Y), edge(rel.Z, sz.Z)))
		return math.abs((pt - origin):Dot(dir))
	end
	local function cast(travel, sign, own, reset)
		if reset then
			params.FilterType = if own then Enum.RaycastFilterType.Include else Enum.RaycastFilterType.Exclude
			params.FilterDescendantsInstances = selected
		end
		local start, dir, filter = cf + axis * travel, axis * sign, params
		while true do
			local hit = workspace:Blockcast(start, size, dir * 1023, filter)
			if not hit or hit.Distance ~= hit.Distance or hit.Normal ~= hit.Normal then return nil end
			local d = refine(hit, start.Position, dir, own)
			if d then
				if not own then params:AddToFilter(hit.Instance) end
				return d, hit.Instance.Size.Magnitude
			end
			if own then return nil end
			if filter == params then
				filter = RaycastParams.new()
				filter.BruteForceAllSlow, filter.CollisionGroup = true, "StudioSelectable"
				filter.FilterDescendantsInstances = params.FilterDescendantsInstances
			end
			filter:AddToFilter(hit.Instance)
		end
	end
	api.softSnaps(cast, function(distance)
		table.insert(points, {pt.X, pt.Y, pt.Z, distance})
	end, a.scale, count)
	if #points == 0 then return false end
	local function rgb(c) return {c.R, c.G, c.B} end
	return {points = points, margin = margin, colors = {rgb(studio.DraggerPassiveColor), rgb(studio.DraggerActiveColor)}}
end

local modeWatch
serve("modeling", function(request, a)
	if a.soft then
		local ok, snaps = pcall(softSnaps, a.soft)
		return reply(request, {Modeling={SoftSnaps=if ok then snaps else false, error=if ok then nil else tostring(snaps)}})
	end
	if a.hotkeyUsage then
		local hidden = plugin:GetSetting("HotkeyUsageHidden")==true
		if a.hotkeyUsage=="toggle" then
			hidden = not hidden
			plugin:SetSetting("HotkeyUsageHidden",hidden)
		end
		-- HotkeyRow inherits the running version's TextLabel defaults.
		local label = Instance.new("TextLabel")
		local info = {hidden=hidden,size=label.TextSize,legacy=label.Font==Enum.Font.Legacy}
		label:Destroy()
		return reply(request,{Modeling={HotkeyUsage=info}})
	end
	if a.constraint then return handlers._constraint(request, a.constraint) end
	if a.wind then return handlers._windControl(request, a.wind) end
	if a.pivot then return reply(request, { Modeling = { Pivot = handlers._pivotHit(a.pivot) } }) end
	if a.summon then return reply(request, { Modeling = { Summon = handlers._summon(a.summon) } }) end
	if a.slimTint then
		local slim = settings():FindFirstChild("SlimDebug")
		if not slim then
			return reply(request, { Modeling = { SlimTint = false } })
		end
		if a.slimTint.value then
			slim:SetTintMode(Enum.SlimTintMode[a.slimTint.value])
		end
		local names = {}
		for i, item in Enum.SlimTintMode:GetEnumItems() do
			names[i] = item.Name
		end
		local current = slim:GetTintMode()
		return reply(request, { Modeling = { SlimTint = {
			available = slim:GetAvailableTintModes(Enum.SlimViewContext.Editor, a.slimTint.playClient),
			names = names, current = current and current.Name,
		} } })
	end
	-- VisualizationModes/Util/readSimulationSummaryAsync reads providers in registration
	-- order. An absent dynamic state reuses the previous label, a failed call skips it.
	if a.simulationSummary then
		local summary = { providers = {} }
		pcall(function()
			local bridge = plugin:GetPluginComponent("StudioDeviceEmulator")
			summary.device = bridge:GetCurrentlyEmulatedDeviceAsync().deviceName
		end)
		pcall(function()
			local registry = plugin:GetPluginComponent("StudioDeviceSimulatorRegistry")
			for _, entry in registry:GetRegisteredSimulatorsAsync() do
				local ok, dynamic = pcall(function()
					return registry:GetSimulatorDynamicStateAsync(entry.Name)
				end)
				if ok then
					table.insert(summary.providers, {
						name = entry.Name, initial = entry.Config.InitialLabel,
						updated = dynamic ~= nil, label = dynamic and dynamic.Label,
					})
				end
			end
		end)
		return reply(request, { Modeling = { SimulationSummary = summary } })
	end
	-- VisualizationModes/Src/Hooks/useInstanceSetting, useToggleAction (Util/getActionStudioUri) and
	-- useCollaborationHighlights after the one change `v.set` makes, and the Flags modules' reads.
	local v = a.visualization
	if v then
		if v.close then
			local watch = modeWatch
			modeWatch = nil
			if watch then
				for _, link in watch.links do link:Disconnect() end
			end
			return send(request, "null", false)
		end
		local actions = plugin:GetPluginComponent("Actions")
		local function uri(id)
			local feature, item = id:match("^([^/]+)/(.+)$")
			return { DataModel = "Standalone", PluginId = feature, Category = "Actions", ItemId = item }
		end
		local function holder(name, property)
			if name == "settings" then
				for _, group in settings():GetChildren() do
					if pcall(function() return group[property] end) then
						return group
					end
				end
			end
			return if name == "Studio" then settings().Studio else game:GetService(name)
		end
		local function collaborators()
			return game:GetService("CollaboratorsService")
		end
		-- ModesAssetBridge: a plugin component's getter or setter, such as ConstraintGizmoManager's.
		local function call(q, ...)
			local component = plugin:GetPluginComponent(q.component)
			return component[q.call](component, ...)
		end
		local set = v.set
		if set and set.action then
			actions:ActivateAsync(uri(set.action))
		elseif set and set.setting then
			holder(set.setting[1], set.setting[2])[set.setting[2]] = set.value
		elseif set and set.component then
			call(set, set.value)
		elseif set then
			collaborators():ToggleSelectionHighlights(set.value)
		end
		-- GetAsync omits unavailable actions: pair states by their Uri.
		local uris, checked = {}, {}
		for _, m in v.modes do
			if m.action then
				table.insert(uris, uri(m.action))
			end
		end
		-- useToggleAction, useInstanceSetting and the modes bridges. Coalesce
		-- changes until the next read, including actions registered after mount.
		if v.mount and not modeWatch then
			local watch = { links = {} }
			modeWatch = watch
			local function changed()
				if modeWatch ~= watch or watch.dirty then return end
				watch.dirty = true
				event(H:JSONEncode({ Modeling = { Visualization = { changed = true } } }))
			end
			local function bind(signal)
				table.insert(watch.links, signal:Connect(changed))
			end
			for _, m in v.modes do
				if m.action then continue end
				pcall(function()
					if m.setting then
						local name, key = m.setting[1], m.setting[2]
						bind(holder(name, key):GetPropertyChangedSignal(key))
					elseif m.component then
						bind(plugin:GetPluginComponent(m.component).OnConstraintGizmoScaleChanged)
					else
						bind(collaborators().ToggleSelectionHighlightsSignal)
					end
				end)
			end
			local ok, signals = pcall(function() return actions:MultiBindToChangedAsync(uris, true) end)
			if modeWatch ~= watch then return send(request, "null", false) end
			if ok then
				for _, signal in signals do bind(signal) end
			end
		elseif modeWatch then
			modeWatch.dirty = false
		end
		pcall(function()
			for _, state in actions:GetAsync(uris) do
				local u = state.Uri
				if u then
					checked[u.PluginId .. "/" .. u.ItemId] = state.Checked == true
				end
			end
		end)
		local values = {}
		for i, m in v.modes do
			local ok, value = pcall(function()
				if m.action then
					return checked[m.action] == true
				elseif m.setting then
					return holder(m.setting[1], m.setting[2])[m.setting[2]]
				elseif m.component then
					return call(m)
				end
				return collaborators():GetSelectionHighlightsEnabled()
			end)
			values[i] = if not ok then false elseif typeof(value) == "EnumItem" then value.Name else value
		end
		-- Src/Flags: each module runs DefineFastFlag(name, false), which answers the fetched value;
		-- GetFastFlag fails while no loaded plugin has defined the flag.
		local flags = {}
		for i, f in v.flags do
			local feature = f:match("^GetEngineFeature/(.+)$")
			local ok, on = pcall(function()
				return if feature then game:GetEngineFeature(feature) else game:DefineFastFlag(f, false)
			end)
			flags[i] = ok and on == true
		end
		return reply(request, { Modeling = { Visualization = { values = values, flags = flags } } })
	end
	if a.pathRay then
		local part, camera = objs[a.pathRay], workspace.CurrentCamera
		local hit
		if part and camera then
			local ray = camera:ViewportPointToRay(handlers._point(a.x, a.y, a.w, a.h))
			local params = RaycastParams.new()
			params.FilterType = Enum.RaycastFilterType.Include
			params:AddToFilter(part)
			hit = workspace:Raycast(ray.Origin, ray.Direction * a.depth, params)
		end
		local p = hit and part.CFrame:PointToObjectSpace(hit.Position)
		return reply(request, { Modeling = { PathHit = if p then {p.X, p.Y, p.Z} else false } })
	end
	if a.path then
		local path = objs[a.path]
		local world = path and (path:IsA("BasePart") or path:IsA("Model") or path:IsA("Attachment"))
		return reply(request, { Modeling = { Path = pathData(path, a.sample), WorldObject = world and a.path or nil } })
	end
	if a.groups then
		local world = collisionWorld(a)
		if a.switch and #Selection:Get() == 0 then Selection:Set({world}) end
		return reply(request, { Modeling = { Groups = groups(world) } })
	elseif a.op == "select" then
		Selection:Set(groupParts(a.name, collisionWorld(a)))
		return reply(request, { Modeling = false })
	elseif a.op then
		assert(Run:IsEdit(), "Cannot modify Collision Groups while in Play mode")
		local world = collisionWorld(a)
		return record(request, a.label, function() editGroups(a, world) end)
	end
	if a.boxes then
		reply(request, { Modeling = { Align = selectionBoxes() } })
	elseif a.neighbors then
		reply(request, { Modeling = { Neighbors = neighbors(a.neighbors), moves = a.neighbors } })
	elseif a.preview then
		Selection.ShowActiveInstanceHighlight = a.highlight
		draw(a.preview)
		reply(request, { Modeling = false })
	elseif a.translate then
		record(request, "Align Objects", function()
			for _, move in a.translate do
				translate(objs[move[1]], Vector3.new(unpack(move[2])), a.welds)
			end
			for _, pair in a.welds or {} do
				weld(objs[pair[1]], objs[pair[2]], CFrame.new(unpack(pair[3])))
			end
		end)
	end
end)
