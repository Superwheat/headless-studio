-- AnimationEditor/Contexts/NativeGraphContext exposes these definitions in the
-- active DataModel. Node configuration is separate from runtime properties.
local function nodePoint(node)
	local config = node:FindFirstChild("Configuration")
	local p = config and config:GetAttribute("AnimGraph_Position") or Vector2.zero
	return {p.X, p.Y}
end
local function configure(node, name, value)
	local config = node:FindFirstChild("Configuration") or Instance.new("Configuration")
	config:SetAttribute(name, value)
	config.Parent = node
end
local function positionNode(node, point) configure(node, "AnimGraph_Position", Vector2.new(point[1], point[2])) end

local function entryState(machine)
	local value = machine:GetAttribute("EntryState")
	return if typeof(value) == "InstanceHandle" then value:Get() else value
end

-- The same canvas can display ObjectValue states and their incoming transitions.
-- Entry is a single instance attribute. Any is represented by a nil From.
local function machineNodes(machine)
	local nodes, rows, entry, any = {}, {}
	local children = machine:GetChildren()
	for _, state in children do
		if not state:IsA("ObjectValue") then continue end
		if state:GetAttribute("RBX_IsStart") then entry = state end
		if state:GetAttribute("RBX_IsAny") then any = state end
		local row = { id = idOf(state), name = state.Name, point = nodePoint(state), props = {}, inputs = {},
			kind = if state == entry or state == any then "Synthetic" else "State" }
		rows[state] = row
		table.insert(nodes, row)
	end
	local function edge(src, dst, t)
		if rows[src] and rows[dst] and rows[dst].kind == "State" then
			local pin = { name = src.Name, source = idOf(src), wire = if t then idOf(t) else 0 }
			if t then
				local curve = t:GetAttribute("Curve")
				if type(curve) == "number" then curve = Enum.PoseEasingStyle:FromValue(curve) end
				pin.transition = {
					length = t:GetAttribute("Duration") or 0.2, priority = t.Priority,
					curve = (curve or Enum.PoseEasingStyle.Linear).Name,
					wait = (t:GetAttribute("WaitFor") or Enum.AnimationNodeWaitFor.Trigger).Name,
					when = (t:GetAttribute("When") or Enum.AnimationNodeTransitionWhen.Finished).Name,
					expression = t:GetAttribute("Expression") or "",
				}
			end
			table.insert(rows[dst].inputs, pin)
		end
	end
	edge(entry, entryState(machine), nil)
	for _, t in children do
		if t:IsA("StateMachineTransitionDefinition") then edge(t.From or any, t.To, t) end
	end
	for _, node in nodes do
		if node.kind == "State" then table.insert(node.inputs, { name = "+", append = true }) end
	end
	return nodes
end

local function editMachine(machine, a)
	local function state(id)
		local item = objs[id]
		assert(item and item.Parent == machine and item:IsA("ObjectValue"))
		return item
	end
	local function title(t)
		t.Name = (if t.From then t.From.Name else "Any") .. "_to_" .. t.To.Name
	end
	local function connect(src, dst)
		if dst:GetAttribute("RBX_IsStart") or dst:GetAttribute("RBX_IsAny") then return end
		if src:GetAttribute("RBX_IsStart") then return machine:SetAttribute("EntryState", dst) end
		if src:GetAttribute("RBX_IsAny") then src = nil end
		for _, t in machine:GetChildren() do
			if t:IsA("StateMachineTransitionDefinition") and t.From == src and t.To == dst then return end
		end
		local t = Instance.new("StateMachineTransitionDefinition")
		t.TransitionId, t.From, t.To, t.Priority = H:GenerateGUID(false), src, dst, 1
		title(t)
		t:SetAttribute("Expression", "")
		t:SetAttribute("Duration", 0.2)
		t:SetAttribute("Curve", Enum.PoseEasingStyle.Linear)
		t:SetAttribute("WaitFor", Enum.AnimationNodeWaitFor.Trigger)
		t:SetAttribute("When", Enum.AnimationNodeTransitionWhen.Finished)
		t.Parent = machine
	end
	if a.op == "property" then
		local t = objs[a.transition]
		assert(t and t.Parent == machine and t:IsA("StateMachineTransitionDefinition") and t.To == state(a.node))
		local key, value = a.prop, a.value
		if key == "Priority" then t.Priority = value
		elseif key == "Length" then t:SetAttribute("Duration", value)
		elseif key == "Expression" then t:SetAttribute(key, value)
		elseif key == "Curve" then t:SetAttribute(key, Enum.PoseEasingStyle[value])
		elseif key == "Wait For" then t:SetAttribute("WaitFor", Enum.AnimationNodeWaitFor[value])
		elseif key == "When" then t:SetAttribute(key, Enum.AnimationNodeTransitionWhen[value]) end
	elseif a.op == "states" then
		for _, change in a.changes do
			if change.Position then
				positionNode(state(change.Position.node), change.Position.point)
			elseif change.Insert then
				local order = machine:GetOrderedInputPinNames()
				local name, n, taken = "State", 1, {}
				for _, key in order do taken[key] = true end
				while taken[name] do
					name = "State" .. n
					n += 1
				end
				local item = Instance.new("ObjectValue")
				item.Name = name
				positionNode(item, change.Insert.point)
				table.insert(order, name)
				machine:SetOrderedInputPinNames(order)
				item.Parent = machine
				item:SetAttribute("InputId", H:GenerateGUID(false))
				return { idOf(item) }
			else
				local edit = change.Wire or change.AppendInput
				local dst = state(edit.node)
				if edit.pin == "0" then
					if entryState(machine) == dst then machine:SetAttribute("EntryState", nil) end
				elseif edit.pin then
					local t = objs[tonumber(edit.pin)]
					assert(t.Parent == machine and t:IsA("StateMachineTransitionDefinition") and t.To == dst)
					t.Parent = nil
				end
				if edit.source then connect(state(edit.source), dst) end
			end
		end
	elseif a.op == "delete" or a.op == "rename" then
		local order = machine:GetOrderedInputPinNames()
		for _, id in a.nodes or {a.node} do
			local item = state(id)
			local slot = assert(table.find(order, item.Name))
			if a.op == "rename" then
				assert(not machine:FindFirstChild(a.name))
				item.Name, order[slot] = a.name, a.name
			else
				table.remove(order, slot)
				if entryState(machine) == item then machine:SetAttribute("EntryState", nil) end
				item.Parent = nil
			end
			for _, t in machine:GetChildren() do
				if t:IsA("StateMachineTransitionDefinition") and (t.From == item or t.To == item) then
					if a.op == "rename" then title(t) else t.Parent = nil end
				end
			end
		end
		machine:SetOrderedInputPinNames(order)
	end
end

-- Input panel properties live on the ObjectValue, independent of the node's attributes.
local function inputFields(kind)
	if kind == "Blend1DNode" then return { "Position", 0 } end
	if kind == "Blend2DNode" then return { "X", 0, "Y", 0 } end
	if kind == "CompositeNode" then return { "Weight", 1, "BlendMode", Enum.AnimationNodeBlendMode.Over, "Extrapolate", false } end
	if kind == "RandomSequenceNode" then return { "Weight", 1 } end
	if kind == "PrioritySelectNode" then return { "Trigger", false, "InterruptibleTrigger", false } end
	if kind == "SequenceNode" then return { "WaitForTrigger", false } end
end

local function parameterValue(kind, value)
	if kind == "Vector2" or kind == "Vector3" then
		local parts = string.split(value, ",")
		if kind == "Vector2" then return Vector2.new(tonumber(parts[1]), tonumber(parts[2])) end
		return Vector3.new(tonumber(parts[1]), tonumber(parts[2]), tonumber(parts[3]))
	end
	if kind == "PlayMode" then return Enum.AnimationNodePlayMode[value] end
	if kind == "InputMode" then return Enum.AnimationNodeBlend2DInputMode[value] end
	if kind == "PhaseSync" then return Enum.AnimationNodePhaseSync[value] end
	return value
end

local function scriptTarget(parent)
	if not parent then return end
	local target = { id = idOf(parent), name = parent.Name }
	for _, item in parent:GetChildren() do
		if item.Name == "Animate" and (item:IsA("BaseScript") or item:IsA("ModuleScript")) then
			target.existing = target.existing or {}
			table.insert(target.existing, idOf(item))
		end
	end
	return target
end

-- As Studio's node components: the main setting first, the default transition last.
local FIRST = { AnimationId = 1, Mask = 1, PhaseSync = 1, PlayMode = 2, InputMode = 2, Reverse = 3, Speed = 4 }
local function inOrder(props)
	local order, place = table.clone(props or {}), {}
	for i, prop in order do
		place[prop] = (FIRST[prop.Name] or if prop.Name:match("^Default") then 6 else 5) * 100 + i
	end
	table.sort(order, function(a, b) return place[a] < place[b] end)
	return order
end

-- MaskEditorContext: a mask is a folder of nested joint weights in the graph's SharedMasks.
local function weight(parent, name)
	local item = Instance.new("NumberValue")
	item.Name, item.Value = name, 1
	item:SetAttribute("Order", #parent:GetChildren() + 1)
	item.Parent = parent
	return item
end

local function humanoidWeights(mask)
	local function chain(parent, side, names)
		for _, name in names do parent = weight(parent, side .. name) end
		return parent
	end
	local root = weight(mask, "Root")
	local chest = chain(root, "", {"Waist", "Spine", "Chest"})
	chain(chest, "", {"Neck", "HeadBase"})
	for _, side in {"Left", "Right"} do
		chain(chest, side, {"Clavicle", "Shoulder", "Elbow", "Wrist"})
		chain(root, side, {"Hip", "Knee", "Ankle", "ToeBase"})
	end
end

local function rigWeights(mask, rig)
	local links, order = {}, {}
	for _, joint in rig:GetDescendants() do
		local from, to = ends(joint)
		if not to then continue end
		links[to] = { name = joint.Name, from = from }
		table.insert(order, links[to])
	end
	local function place(parent, up)
		for _, link in order do
			local from = link.from
			if (from and (links[from] or links[from.Parent])) == up then place(weight(parent, link.name), link) end
		end
	end
	place(mask, nil)
end

local function editMask(graph, a, rig)
	local shared = graph:FindFirstChild("SharedMasks")
	if a.joint then
		local item = objs[a.joint]
		assert(shared and item:IsDescendantOf(shared) and item:IsA("NumberValue"))
		item.Value = a.weight
		return
	end
	local mask = objs[a.mask]
	if not mask then
		shared = child(graph, "SharedMasks", "Folder")
		local n = 0
		for _, item in shared:GetChildren() do
			n = math.max(n, if item.Name == "Mask" then 1 else tonumber(item.Name:match("^Mask (%d+)$")) or 0)
		end
		mask = Instance.new("Folder")
		mask.Name = if n == 0 then "Mask" else "Mask " .. n + 1
		mask:SetAttribute("RBX_MaskRigType", "HRD")
		humanoidWeights(mask)
		mask.Parent = shared
		if a.node then child(objs[a.node], "Mask", "ObjectValue").Value = mask end
		return idOf(mask)
	end
	assert(mask.Parent == shared)
	if a.name then
		assert(not shared:FindFirstChild(a.name))
		mask.Name = a.name
	elseif a.weight then
		for _, item in mask:GetDescendants() do
			if item:IsA("NumberValue") then item.Value = a.weight end
		end
	elseif a.type then
		mask:SetAttribute("RBX_MaskRigType", a.type)
		if a.type == "Custom" and not rig then return end
		mask:SetAttribute("RBX_MaskRigName", if rig then rig.Name else "")
		for _, item in mask:GetChildren() do item.Parent = nil end
		if rig then rigWeights(mask, rig) else humanoidWeights(mask) end
	else
		mask.Parent = nil
	end
end

local function graphMasks(graph)
	local masks = {}
	local shared = graph and graph:FindFirstChild("SharedMasks")
	for _, mask in if shared then shared:GetChildren() else {} do
		local joints = {}
		local function walk(parent, depth)
			local items = parent:GetChildren()
			table.sort(items, function(a, b)
				local x, y = a:GetAttribute("Order") or 0, b:GetAttribute("Order") or 0
				return if x == y then a.Name < b.Name else x < y
			end)
			for _, item in items do
				if not item:IsA("NumberValue") then continue end
				table.insert(joints, { idOf(item), item.Name, item.Value, depth })
				walk(item, depth + 1)
			end
		end
		walk(mask, 0)
		table.insert(masks, { id = idOf(mask), name = mask.Name, custom = mask:GetAttribute("RBX_MaskRigType") == "Custom",
			rig = mask:GetAttribute("RBX_MaskRigName") or "", joints = joints })
	end
	return masks
end

local function selectedRig()
	local rig = game:GetService("Selection"):Get()[1]
	while rig and rig ~= workspace and not (rig:IsA("Model") and controller(rig)) do rig = rig.Parent end
	return if rig ~= workspace then rig else nil
end

-- Every graph with its rig, the one that was changed last first.
local function savedGraphs()
	local graphs = {}
	local root = game:GetService("ServerStorage"):FindFirstChild("RBX_ANIMSAVES")
	for _, folder in if root then root:GetChildren() else {} do
		if not folder:IsA("ObjectValue") then continue end
		for _, child in folder:GetChildren() do
			if child:IsA("AnimationGraphDefinition") then
				table.insert(graphs, { graph = child, rig = folder.Value, timestamp = child:GetAttribute("RBX_GraphTimestamp") or 0 })
			end
		end
	end
	table.sort(graphs, function(a, b) return a.timestamp > b.timestamp end)
	return graphs
end

-- observeEditingAnimationGraphDefinition: the selected graph, or that of a selected part; else one
-- of the selected rig's. With neither the open one stays, or the last one opens.
local function graphFor(open)
	local selected = game:GetService("Selection"):Get()[1]
	local graph = selected and (if selected:IsA("AnimationGraphDefinition") then selected
		else selected:FindFirstAncestorWhichIsA("AnimationGraphDefinition"))
	if graph then return graph end
	local rig, graphs = selectedRig(), savedGraphs()
	for _, item in graphs do
		if rig and item.rig == rig and (item.graph == open or not graph) then graph = item.graph end
	end
	return graph or open or (graphs[1] and graphs[1].graph)
end

local defaults = { String = "", Boolean = false, Trigger = false, Number = 0, Vector2 = Vector2.zero, Vector3 = Vector3.zero,
	PlayMode = Enum.AnimationNodePlayMode.Loop, InputMode = Enum.AnimationNodeBlend2DInputMode.Cartesian,
	PhaseSync = Enum.AnimationNodePhaseSync.Synced }
local function graphState(graph, machine)
	local rig, clips = selectedRig(), {}
	for _, item in savedGraphs() do
		table.insert(clips, { id = idOf(item.graph), name = item.graph.Name, timestamp = item.timestamp,
			rig = if item.rig then idOf(item.rig) else nil })
	end
	graph = graph or graphFor()
	local nodes, parameters, hints, types = {}, {}, {}, {"String", "Boolean", "Number"}
	local enums, ids = {}, {}
	for _, node in if graph then graph:GetDescendants() else {} do
		if node:IsA("AnimationNodeDefinition") and node.NodeId ~= "" then ids[node.NodeId] = idOf(node)
		elseif node:IsA("StateMachineTransitionDefinition") then ids[node.TransitionId] = idOf(node) end
	end
	if machine and machine.Parent == graph then
		nodes = machineNodes(machine)
	elseif graph and graph.Parent then
		if game:GetEngineFeature("AnimGraphTriggerParameters") then table.insert(types, "Trigger") end
		if animationFlag("AnimGraphUIEnableValueNodes")
			and (game:GetEngineFeature("AnimGraphValueNodes") or animationFlag("AnimGraphValueNodes"))
			and animationFlag("AnimGraphUIEnableFeatureMatchNode")
			and game:GetEngineFeature("AnimGraphFeatureMatch") and animationFlag("FeatureMatchingEnabled") then
			table.insert(types, "Vector2")
			table.insert(types, "Vector3")
		end
		local children = graph:GetChildren()
		local function parameter(node, name, kind)
			local id = idOf(node)
			local value = graph:GetAttribute(name)
			if value == nil then value = defaults[kind] end
			local props = {}
			if value ~= nil and not name:match("^RBX_") then
				local typ = typeof(value)
				if typ == "EnumItem" then
					local items = {}
					for _, v in value.EnumType:GetEnumItems() do table.insert(items, v.Name) end
					enums[kind] = items
					value = value.Name
				end
				table.insert(props, { name = kind, value = tostring(value), kind = if typ:match("^Vector") then "string" else typ })
			end
			table.insert(nodes, { id = id, name = name, kind = "Parameter", parameter = kind,
				point = nodePoint(node), inputs = {}, props = props })
			for _, wire in node:GetChildren() do
				local key = wire.Name:match("^connectionHint_(.+)$")
				if key and wire:IsA("ObjectValue") and wire.Value then
					local target = wire.Value
					hints[target] = hints[target] or {}
					hints[target][key] = { source = id, hint = idOf(wire), kind = kind, parameter = name }
				end
			end
		end
		for _, def in children do
			local name = def:GetAttribute("AnimGraph_BindingName")
			if not name or not def:IsA("Folder") then continue end
			local kind = def:GetAttribute("AnimGraph_ParameterType")
			if not kind then continue end
			if def:GetAttribute("RBX_IsParameterDefinition") then
				table.insert(parameters, name)
				for _, item in def:GetChildren() do
					if item:IsA("Folder") then parameter(item, name, kind) end
				end
			else
				parameter(def, name, kind)
			end
		end
		for _, node in children do
			if not node:IsA("AnimationNodeDefinition") then continue end
			local info = game:GetService("AnimationClipProvider"):GetAnimationNodeDefinition(node.NodeType)
			local inputs, props = {}, {}
			for _, pin in info.Inputs or {} do
				local wire = node:FindFirstChild(pin.InputName)
				table.insert(inputs, { name = pin.InputName, source = if wire and wire.Value then idOf(wire.Value) else nil })
			end
			local function field(target, name, default, typ)
				local value = target:GetAttribute(name)
				if value == nil then value = default end
				local kind = typeof(default)
				if kind == "EnumItem" then
					if not enums[name] then
						local options = {}
						for _, item in default.EnumType:GetEnumItems() do table.insert(options, item.Name) end
						enums[name] = options
					end
					if typeof(value) == "EnumItem" then value = value.Name end
					typ = name
				end
				local binding = hints[target] and hints[target][name] or { kind = tostring(typ or kind) }
				if binding.parameter then
					value = graph:GetAttribute(binding.parameter)
					if value == nil then value = defaults[binding.kind] end
					if typeof(value) == "EnumItem" then value = value.Name end
				end
				if kind == "EnumItem" then binding.enum_type = tostring(default.EnumType):gsub("^Enum%.", "") end
				if target ~= node then binding.target = {idOf(target), target.Name} end
				table.insert(props, { name = name, value = tostring(value), kind = kind, binding = binding })
			end
			local fields = inputFields(node.NodeType.Name)
			if fields then
				for _, key in node:GetOrderedInputPinNames() do
					local wire = node:FindFirstChild(key)
					if not wire or not wire:IsA("ObjectValue") then continue end
					for i = 1, #fields, 2 do field(wire, fields[i], fields[i+1]) end
				end
			end
			for _, prop in inOrder(info.Properties) do
				if tostring(prop.Type) == "Mask" then
					local ref = node:FindFirstChild("Mask")
					local mask = ref and ref:IsA("ObjectValue") and ref.Value
					table.insert(props, { name = prop.Name, kind = "Mask", value = if mask and mask.Parent then tostring(idOf(mask)) else "" })
				else
					field(node, prop.Name, prop.Value, prop.Type)
				end
			end
			local config = node:FindFirstChild("Configuration")
			table.insert(nodes, { id = idOf(node), name = node.Name, kind = node.NodeType.Name, point = nodePoint(node), inputs = inputs, props = props,
				collapsed = config and config:GetAttribute("AnimGraph_Collapsed") })
		end
	end
	local folder = graph and graph:FindFirstAncestorWhichIsA("ObjectValue")
	local source = graph and graph:GetAttribute("RBX_SourceAssetId")
	return { kind = "graph", rig = if rig then idOf(rig) else nil, clips = clips, masks = graphMasks(graph), machine = machine and idOf(machine),
		target = graph and scriptTarget(rig or (folder and folder.Value)),
		starter = graph and scriptTarget(game:GetService("StarterPlayer"):FindFirstChildWhichIsA("StarterCharacterScripts")),
		source = source and tostring(source), time_settings = animationFlag("AnimGraphUITimestampFrames"),
		parameters = parameters, types = types, enums = if next(enums) then enums else nil, break_connections = animationFlag("AnimGraphUI_BreakConnections"),
		keep_parameter_wires = animationFlag("AnimGraphUIKeepParameterNoodlesOnDrag"), switch_state = animationFlag("AnimGraphUI_SwitchToState"),
		graph = if graph and graph.Parent then idOf(graph) else nil, nodes = nodes, ids = if next(ids) then ids else nil }
end

local function publishGraph(graph, asNew)
	local asset = not asNew and graph:GetAttribute("RBX_SourceAssetId")
	if asset then
		game:GetService("AssetService"):CreateAssetVersionAsync(graph, Enum.AssetType.Animation, asset, nil)
	else
		local group = if game.CreatorType == Enum.CreatorType.Group then game.CreatorId else nil
		local id, name = game:GetService("StudioAssetService"):PromptSaveInstanceToRobloxAsync(graph, Enum.AssetType.Animation, group)
		if not id then return end
		graph:SetAttribute("RBX_SourceAssetId", id)
		for _, root in game:GetService("CollectionService"):GetTagged("AnimationEditor_AnimateScript") do
			if root:GetAttribute("GraphName") == graph.Name then
				root:SetAttribute("SourceAssetId", tostring(id))
				if name and name ~= "" then root:SetAttribute("GraphName", name) end
			end
		end
		if name and name ~= "" then graph.Name = name end
	end
	graph:SetAttribute("RBX_GraphDirty", false)
end

local function createAnimate(graph, a)
	local parent = objs[a.target]
	local starter = parent:IsA("StarterCharacterScripts")
	assert(starter or controller(parent))
	local target = scriptTarget(parent)
	for _, id in target.existing or {} do
		assert(a.replace and table.find(a.replace, id), "Animate changed. Confirm overwrite again.")
	end
	local server = workspace.AuthorityMode == Enum.AuthorityMode.Server
	local folder = graph:FindFirstAncestorWhichIsA("ObjectValue")
	local root = Instance.new("ModuleScript")
	root.Name = "Animate"
	root:AddTag("AnimationEditor_AnimateScript")
	root:SetAttribute("GraphName", graph.Name)
	root:SetAttribute("CharacterName", if folder then folder.Name elseif starter then "" else parent.Name)
	root:SetAttribute("SourceAssetId", tostring(graph:GetAttribute("RBX_SourceAssetId") or ""))
	root:SetAttribute("IsServerAuthority", server)
	root:SetAttribute("PreviewInStudio", true)
	local values = { Boolean = "humanoid.FloorMaterial == Enum.Material.Air", String = '""',
		-- Up and down don't count: a jump from standing is no walk.
		Number = "(humanoid.RootPart.AssemblyLinearVelocity * Vector3.new(1, 0, 1)).Magnitude" }
	local lines = {}
	for _, def in graph:GetChildren() do
		local value = values[def:GetAttribute("AnimGraph_ParameterType")]
		if value then
			table.insert(lines, string.format("\t-- track:SetParameter(%q, %s)\n", def:GetAttribute("AnimGraph_BindingName"), value))
		end
	end
	if #lines == 0 then lines = { string.format('\t-- track:SetParameter("Speed", %s)\n', values.Number) } end
	root.Source = [[
-- Runs before every frame. Give the graph's parameters their values here: take the "-- " away and change what follows the name.
local function update(track, humanoid)
]] .. table.concat(lines) .. [[
end

local run = game:GetService("RunService")
return function(character)
	local preview = run:IsStudio() and script:GetAttribute("PreviewInStudio")
	if preview and run:IsServer() and script:FindFirstChild("RunClient") then return end
	local owner = character:FindFirstChildOfClass("AnimationController") or character:WaitForChild("Humanoid")
	local animator = owner:FindFirstChildOfClass("Animator")
	if not animator then
		if run:IsServer() then animator = Instance.new("Animator", owner)
		else animator = owner:WaitForChild("Animator") end
	end
	local animation = Instance.new("Animation")
	if preview then
		local rig, name = script:GetAttribute("CharacterName"), script:GetAttribute("GraphName")
		local graph
		if run:IsServer() then
			local saves = game:GetService("ServerStorage"):FindFirstChild("RBX_ANIMSAVES")
			local folder = saves and saves:FindFirstChild(rig)
			graph = folder and folder:FindFirstChild(name)
		else
			local staged = game:GetService("ReplicatedStorage"):WaitForChild("AnimationGraphEditor", 30)
			graph = staged and staged:WaitForChild(rig .. "_" .. name, 30)
		end
		if not graph then return warn("Missing animation graph", rig, name) end
		animation.AnimationId = game:GetService("AnimationClipProvider"):RegisterAnimationClip(graph)
	else
		local id = script:GetAttribute("SourceAssetId")
		if not id or id == "" then return end
		animation.AnimationId = "rbxassetid://" .. id
		animation:AddTag("AnimationEditor_GraphAnimation")
	end
	animation.Parent = script
	local function play()
		local track = animator:LoadAnimation(animation)
		track:Play()
		return track
	end
	local connection
	if preview or not script:GetAttribute("IsServerAuthority") then
		local track = play()
		connection = run.PreAnimation:Connect(function() update(track, owner) end)
	else
		if run:IsClient() and game:GetService("Players").LocalPlayer.Character == character then
			run:SetPredictionMode(animator, Enum.PredictionMode.On)
			run:SetPredictionMode(owner, Enum.PredictionMode.On)
		end
		connection = run:BindToSimulation(function()
			for _, track in animator:GetPlayingAnimationTracks() do
				if track.Animation and track.Animation.AnimationId == animation.AnimationId then return update(track, owner) end
			end
			update(play(), owner)
		end, Enum.StepFrequency.Hz60, 1999)
	end
	local function stop() connection:Disconnect() end
	script.Destroying:Once(stop)
	if owner:IsA("Humanoid") then owner.Died:Once(stop) end
end
]]
	local function runner(class, name)
		local child = Instance.new(class)
		child.Name = name
		child.Source = "require(script.Parent)(script.Parent.Parent)"
		child.Parent = root
	end
	if starter then runner("LocalScript", "RunClient") end
	if server or not starter then runner("Script", "RunServer") end
	if #game:GetService("CollectionService"):GetTagged("AnimationEditor_PreviewStaging") == 0 then
		local stage = Instance.new("Script")
		stage.Name = "AnimationGraphPreviewStaging"
		stage.RunContext = Enum.RunContext.Server
		stage:AddTag("AnimationEditor_PreviewStaging")
		stage.Source = [[
if not game:GetService("RunService"):IsStudio() then return end
local saves = game:GetService("ServerStorage"):FindFirstChild("RBX_ANIMSAVES")
if not saves then return end
local storage = game:GetService("ReplicatedStorage")
local staged = storage:FindFirstChild("AnimationGraphEditor") or Instance.new("Folder")
staged.Name = "AnimationGraphEditor"
staged.Parent = storage
for _, root in game:GetService("CollectionService"):GetTagged("AnimationEditor_AnimateScript") do
	local rig, name = root:GetAttribute("CharacterName"), root:GetAttribute("GraphName")
	if not rig or not name then continue end
	local key = rig .. "_" .. name
	local folder = saves:FindFirstChild(rig)
	local graph = folder and folder:FindFirstChild(name)
	if graph and not staged:FindFirstChild(key) then
		local clone = graph:Clone()
		clone.Name = key
		clone.Parent = staged
	end
end
]]
		stage.Parent = game:GetService("ServerScriptService")
	end
	for _, id in target.existing or {} do objs[id].Parent = nil end
	root.Parent = parent
	game:GetService("Selection"):Set({root})
end

-- AnimationRigDataUtils: what tells a graph which joint is which, so that a mask finds them.
local function rigData(parent, rig)
	if parent:FindFirstChildWhichIsA("AnimationRigData") then return end
	local data = Instance.new("AnimationRigData")
	data.Name, data.Parent = rig.Name .. "_AnimationRigData", parent
	local ok, loaded = pcall(data.LoadFromModel, data, rig)
	if not (ok and loaded) then data:Destroy() end
end

-- createSpotlightedAnimationGraph: a copy whose output is that node.
local function spotlit(graph, node)
	graph = graph:Clone()
	local pose
	for _, v in graph:GetChildren() do
		if v:IsA("AnimationNodeDefinition") and v.NodeType == Enum.AnimationNodeType.GraphOutput then
			pose = v:FindFirstChild("Pose") or Instance.new("ObjectValue", v)
			pose.Name = "Pose"
		end
	end
	node = graph:FindFirstChild(node.Name)
	for _, v in graph:GetDescendants() do
		if v:IsA("ObjectValue") and v.Value == node then v.Value = nil end
	end
	if pose then pose.Value = node end
	return graph
end

-- What a track plays of a graph, by its nodes: a machine's state and the inputs' weights in percent.
local function playedNodes(track)
	local nodes = {}
	for key, data in track:GetDebugData() or {} do
		local weights = {}
		for _, input in data.children or {} do
			if input.pin and input.weight then weights[input.pin] = math.round(input.weight * 100) end
		end
		local state = data.state or {}
		-- A thirtieth of a second is as fine as anybody sees. A clip that does not play ends at 0.
		local t = state.TimeProgress
		nodes[key] = { state = state.State, transition = state.ActiveTransition and state.ActiveTransition.Id,
			weights = next(weights) and weights, time = t and t.EndTime ~= t.StartTime and { math.round(t.Time * 30) / 30, t.StartTime, t.EndTime, t.Duration } or nil }
	end
	return nodes
end
local function tell(news) event(H:JSONEncode({ Animation = H:JSONEncode(news) })) end
local function sendLive(p)
	local nodes = playedNodes(p.track)
	local text = H:JSONEncode(nodes)
	if text == p.live then return end
	p.live = text
	tell({ kind = "graphLive", nodes = nodes })
end

-- GraphPlayedContext: what a character of the test plays of the open graph, the player's own first.
toolActions.graphPlayed = function(request, a)
	task.wait(0.1)
	local player = game:GetService("Players").LocalPlayer
	local own = player and player.Character
	local found = {}
	for _, animator in workspace:QueryDescendants("Animator") do
		for _, track in animator:GetPlayingAnimationTracks() do
			local nodes = playedNodes(track)
			for _, id in a.nodes do
				if nodes[id] and (not next(found) or own and animator:IsDescendantOf(own)) then found = nodes end
			end
		end
	end
	animReply(request, { kind = "graphLive", nodes = found })
end

local graphPlayback
local function stopGraphPlayback()
	stopPlayback(graphPlayback)
	graphPlayback = nil
end

toolActions.graphPreview = function(request, a)
	if a.op == "stop" then
		stopGraphPlayback()
		return animReply(request, { kind = "refresh" })
	end
	local p = graphPlayback
	local ok, err = pcall(function()
		if not a.op then
			stopGraphPlayback()
			p = {}
			graphPlayback = p
			local graph = objs[a.graph]
			rigData(graph, objs[a.rig])
			rigData(controller(objs[a.rig]), objs[a.rig])
			if objs[a.node] then graph = spotlit(graph, objs[a.node]) end
			local track = loadTrack(p, objs[a.rig], graph, true)
			if not track then return end
			track.Looped = true
			drawPosed(p, objs[a.rig], function(dt)
				if not p.animator:IsDescendantOf(workspace) then return stopGraphPlayback() end
				show(p, dt * p.speed)
				sendLive(p)
			end)
			p.authored = graph:GetAttributes()
			p.defaults = track:GetParameterDefaults() or p.authored
			p.applied = {}
		end
		if a.values then
			for name, default in p.defaults do
				if name:match("^RBX_") then continue end
				local value = a.values[name]
				if value == nil then value = p.authored[name] end
				if value == nil then value = default end
				if typeof(default) == "EnumItem" and type(value) == "string" then value = default.EnumType[value] end
				if p.applied[name] ~= value then
					p.track:SetParameter(name, value)
					p.applied[name] = value
				end
			end
		end
		if a.op == "reset" then
			if game:GetEngineFeature("AnimGraphResetAPI") then p.track:ResetGraph() end
			p.track.TimePosition = 0
		elseif a.op == "switch" then
			-- overrideEntryState: for this one reset the machine starts in that state.
			local state, at = objs[a.state], 0
			local machine = state.Parent
			for _, child in machine:GetChildren() do
				if child.Archivable then at += 1 end
				if child == state then break end
			end
			local entry = machine:Clone()
			entry:SetAttribute("EntryState", entry:GetChildren()[at])
			p.track:UpdateGraphNodeDefinition(machine.NodeId, entry)
			p.track:ResetGraph()
			p.track:UpdateGraphNodeDefinition(machine.NodeId, machine)
			entry:Destroy()
		end
		p.speed = if a.playing then a.speed else 0
		show(p, if a.op == "step" then 1 / 30 else 0)
	end)
	if not ok and graphPlayback == p then stopGraphPlayback() end
	animReply(request, { kind = "graphPreview", ok = ok, error = if not ok then tostring(err) else nil })
end

toolActions.graphNames = function(request, a)
	local market, provider = game:GetService("MarketplaceService"), game:GetService("AnimationClipProvider")
	local function ask(key, id, field, ...)
		local ok, found = pcall(...)
		if ok then tell({ kind = "graphNames", [key] = { [id] = found[field] } }) end
	end
	for _, id in a.ids do
		task.spawn(ask, "names", id, "Name", market.GetProductInfoAsync, market, tonumber(id))
		task.spawn(ask, "lengths", id, "Length", provider.GetAnimationClipAsync, provider, "rbxassetid://" .. id)
	end
	reply(request, nil)
end

toolActions.graph = function(request, a)
	local graph = objs[a.graph]
	local machine = objs[a.machine]
	if machine and (not graph or machine.Parent ~= graph or machine.NodeType.Name ~= "StateMachineNode") then machine = nil end
	if a.follow then
		local new = graphFor(graph)
		return new ~= graph and animReply(request, { kind = "graphFollow", graph = idOf(new) })
	end
	if not a.op then
		local state = graphState(graph, machine)
		if a.palette then
			local hidden = {}
			if not game:GetEngineFeature("AnimGraphOneShotNode") then table.insert(hidden, "OneShotNode") end
			if not game:GetEngineFeature("AnimGraphCompositeNode") then table.insert(hidden, "CompositeNode") end
			if not animationFlag("AnimGraphUI_PoseStateMachineNode") or not pcall(function()
				return Instance.new("StateMachineTransitionDefinition").TransitionId, Enum.AnimationNodeType.StateMachineNode
			end) then table.insert(hidden, "StateMachineNode") end
			state.hidden = hidden
		end
		if a.rigs then
			state.rigs = {}
			for _, owner in workspace:GetDescendants() do
				if (owner:IsA("Humanoid") or owner:IsA("AnimationController")) and owner.Parent:IsA("Model")
					and controller(owner.Parent) == owner then
					table.insert(state.rigs, {idOf(owner.Parent), owner.Parent.Name})
				end
			end
		end
		return animReply(request, state)
	end
	assert(not a.machine or machine)
	if a.op == "save" or a.op == "saveAs" then
		local ok, err = pcall(publishGraph, graph, a.op == "saveAs")
		if not ok and not tostring(err):lower():find("cancel") then error(err) end
		return animReply(request, graphState(graph, machine))
	elseif a.op == "script" then
		return record(request, a.label, function()
			createAnimate(graph, a)
			return { Animation = H:JSONEncode(graphState(graph, machine)) }
		end)
	end
	local pasted, loadedClip, rig, mask
	if a.op == "mask" and a.rig then
		rig = objs[a.rig]
		if not rig:IsA("Model") then rig = rig:FindFirstAncestorWhichIsA("Model") end
		if not rig or rig == workspace then return animReply(request, graphState(graph, machine)) end
	end
	if a.op == "property" and not machine then
		local id
		if a.prop == "AnimationId" then
			assert(a.value:match("^rbxassetid://%d+$"))
			id = a.value
		elseif a.prop == "TrimStart" or a.prop == "TrimEnd" then
			id = objs[a.node]:GetAttribute("AnimationId")
		end
		if id and id ~= "" then loadedClip = game:GetService("AnimationClipProvider"):GetAnimationClipAsync(id) end
	end
	if a.op == "copy" or a.op == "cut" or a.op == "paste" then
		local clipboard = graph and game:GetEngineFeature("InstanceClipboardReader") and plugin:GetPluginComponent("InstanceClipboardReader")
		if not clipboard then
			if a.op == "copy" then return reply(request, nil) end
			return animReply(request, graphState(graph))
		end
		if a.op == "paste" then
			pasted = {}
			local output = false
			for _, node in graph:GetChildren() do
				if node:IsA("AnimationNodeDefinition") and node.NodeType == Enum.AnimationNodeType.GraphOutput then output = true break end
			end
			for _, node in clipboard:GetInstancesOnClipboardAsync() or {} do
				if not node:IsA("AnimationNodeDefinition") then continue end
				if node.NodeType == Enum.AnimationNodeType.GraphOutput then
					if output then continue end
					output = true
				end
				table.insert(pasted, node)
			end
			if #pasted == 0 then return animReply(request, graphState(graph)) end
		else
			local nodes = {}
			for _, id in a.nodes do table.insert(nodes, objs[id]) end
			local copied = clipboard:CopyInstancesToClipboardAsync(nodes)
			if a.op == "copy" then return reply(request, nil) end
			if copied == false then return animReply(request, graphState(graph)) end
			a.op = "delete"
		end
	end
	record(request, a.label, function()
		local selected
		local function place(node)
			local p = nodePoint(node)
			positionNode(node, {p[1] + 10, p[2] + 10})
			node.Parent = graph
			table.insert(selected, idOf(node))
		end
		if a.op == "mask" then
			mask = editMask(graph, a, rig)
		elseif machine then
			selected = editMachine(machine, a)
		elseif pasted then
			selected = {}
			local strip = animationFlag("AnimGraphUIPasteWithoutConnections")
			for _, node in pasted do
				if strip then
					for _, child in node:GetChildren() do
						if child:IsA("ObjectValue") then child.Parent = nil end
					end
					for key, value in node:GetAttributes() do
						if type(value) == "string" and value:match("^param::.+$") then node:SetAttribute(key, nil) end
					end
				end
				place(node)
			end
		elseif a.op == "parameter" then
			local name = a.name or a.parameter .. "Parameter"
			local def = graph:FindFirstChild("Parameter_" .. name)
			if a.name then
				assert(def and def:GetAttribute("RBX_IsParameterDefinition"))
			else
				local n = 0
				while graph:FindFirstChild("Parameter_" .. name) do
					n += 1
					name = a.parameter .. "Parameter" .. n
				end
				def = Instance.new("Folder")
				def.Name = "Parameter_" .. name
				def:SetAttribute("AnimGraph_ParameterType", a.parameter)
				def:SetAttribute("AnimGraph_BindingName", name)
				if animationFlag("AnimGraphUIDisallowParameterNodeDeletionOnNodeDelete") then def:SetAttribute("RBX_IsParameterDefinition", true) end
				def.Parent = graph
				-- The engine knows only the parameters that have a value.
				if graph:GetAttribute(name) == nil then graph:SetAttribute(name, defaults[a.parameter]) end
			end
			local item = def
			if def:GetAttribute("RBX_IsParameterDefinition") then
				item = Instance.new("Folder")
				item.Name = "node"
				item.Parent = def
			end
			positionNode(item, a.point)
			selected = { idOf(item) }
		elseif a.op == "new" then
			graph = Instance.new("AnimationGraphDefinition")
			graph.Name = a.name
			local output = Instance.new("AnimationNodeDefinition")
			output.NodeType = Enum.AnimationNodeType.GraphOutput
			output.Name = "GraphOutput"
			positionNode(output, {0, 0})
			output.Parent = graph
			graph.Parent = saves(objs[a.rig])
		elseif a.op == "duplicate" or a.op == "delete" then
			local copies = {}
			selected = {}
			for _, id in a.nodes do
				local node = objs[id]
				if node:IsA("Folder") then
					local def = if node.Parent == graph then node else node.Parent
					assert(def.Parent == graph and def:GetAttribute("AnimGraph_BindingName"))
					if a.op == "delete" then
						for _, wire in node:GetChildren() do
							local key = wire.Name:match("^connectionHint_(.+)$")
							if key and wire:IsA("ObjectValue") and wire.Value then wire.Value:SetAttribute(key, nil) end
						end
						node.Parent = nil
					end
					continue
				end
				assert(node.Parent == graph and node.NodeType ~= Enum.AnimationNodeType.GraphOutput)
				if a.op == "duplicate" then
					copies[node] = node:Clone()
				else
					copies[node] = true
				end
			end
			if a.op == "duplicate" then
				local valueNodes = animationFlag("AnimGraphUIEnableValueNodes")
				for _, id in a.nodes do
					local copy = copies[objs[id]]
					for _, wire in copy:GetDescendants() do
						if not wire:IsA("ObjectValue") or not wire.Value then continue end
						local source = wire.Value
						if copies[source] then
							wire.Value = copies[source]
						elseif valueNodes and source:IsA("AnimationValueOutputDefinition") and source.Parent then
							local endpoint = source:Clone()
							endpoint.Parent = source.Parent
							wire.Value = endpoint
						end
					end
					place(copy)
				end
			else
				local keep = animationFlag("AnimGraphUI_KeepDynamicInputOnNodeDelete")
				local removed = {}
				for _, wire in graph:GetDescendants() do
					if not wire:IsA("ObjectValue") or not wire.Value or not (copies[wire.Value] or copies[wire.Value.Parent]) then continue end
					local input = wire.Parent
					if copies[input] then continue end
					if input:IsA("AnimationNodeDefinition") then
						local order = input:GetOrderedInputPinNames()
						local slot = table.find(order, wire.Name)
						if slot then
							local info = game:GetService("AnimationClipProvider"):GetAnimationNodeDefinition(input.NodeType)
							for _, pin in info.Inputs or {} do
								if pin.InputName == wire.Name and bit32.band(pin.InputFlags or 0, 1) == 0 then slot = nil break end
							end
						end
						if slot and keep then wire.Value = nil continue end
						if slot and input.NodeType == Enum.AnimationNodeType.StateMachineNode then
							editMachine(input, {op = "delete", node = idOf(wire)})
						elseif slot then
							table.remove(order, slot)
							input:SetOrderedInputPinNames(order)
						end
						removed[wire] = true
					end
					wire.Parent = nil
				end
				if next(removed) then
					for _, hint in graph:GetDescendants() do
						if hint:IsA("ObjectValue") and removed[hint.Value] then hint.Parent = nil end
					end
				end
				for node in copies do node.Parent = nil end
			end
		else
			local node = objs[a.node]
			if node:IsA("Folder") and a.op == "property" then
				local def = if node.Parent == graph then node else node.Parent
				local name = def:GetAttribute("AnimGraph_BindingName")
				assert(def.Parent == graph and name and not name:match("^RBX_"))
				graph:SetAttribute(name, parameterValue(def:GetAttribute("AnimGraph_ParameterType"), a.value))
			elseif node:IsA("Folder") and a.op == "rename" then
				local def = if node.Parent == graph then node else node.Parent
				assert(def.Parent == graph and def:GetAttribute("AnimGraph_BindingName") and not graph:FindFirstChild("Parameter_" .. a.name))
				local previous = def:GetAttribute("AnimGraph_BindingName")
				assert(not previous:match("^RBX_") and not a.name:match("^RBX_"))
				graph:SetAttribute(a.name, graph:GetAttribute(previous))
				graph:SetAttribute(previous, nil)
				def.Name = "Parameter_" .. a.name
				def:SetAttribute("AnimGraph_BindingName", a.name)
				for _, wire in def:GetDescendants() do
					local key = wire.Name:match("^connectionHint_(.+)$")
					if key and wire:IsA("ObjectValue") and wire.Value then wire.Value:SetAttribute(key, "param::" .. a.name) end
				end
			elseif node.Parent ~= graph then error("Node no longer belongs to the graph")
			elseif a.op == "fold" then
				configure(node, "AnimGraph_Collapsed", a.value)
			elseif a.op == "blend" then
				local target = if a.target then objs[a.target] else node
				assert(target == node or target.Parent == node)
				for name, value in a.values do target:SetAttribute(name, value) end
			elseif a.op == "property" then
				local target = if a.target then objs[a.target] else node
				assert(target == node or (target.Parent == node and target:IsA("ObjectValue")))
				local value = a.value
				if a.prop == "Mask" then
					child(node, "Mask", "ObjectValue").Value = objs[tonumber(value)]
					value = nil
				end
				if a.enum then value = Enum[a.enum][value] end
				if a.prop == "AnimationId" and loadedClip and node.NodeType.Name == "ClipNode" then
					node:SetAttribute("TrimStart", 0)
					node:SetAttribute("TrimEnd", loadedClip.Length)
					if loadedClip.Loop then node:SetAttribute("PlayMode", Enum.AnimationNodePlayMode.Loop) end
				elseif a.prop == "TrimStart" then
					local length = loadedClip and loadedClip.Length or 0
					value = math.clamp(value, 0, math.clamp(node:GetAttribute("TrimEnd") or length, 0, length))
				elseif a.prop == "TrimEnd" then
					local length = loadedClip and loadedClip.Length or 0
					value = math.clamp(value, math.clamp(node:GetAttribute("TrimStart") or 0, 0, length), length)
				end
				if target ~= node and node.NodeType.Name == "CompositeNode" then
					if a.prop == "Weight" and not target:GetAttribute("Extrapolate") then value = math.clamp(value, 0, 1) end
					local weight = target:GetAttribute("Weight")
					if a.prop == "Extrapolate" and not value and typeof(weight) == "number" then
						target:SetAttribute("Weight", math.clamp(weight, 0, 1))
					end
				end
				local modes = Enum.AnimationNodeBlend2DInputMode
				if a.prop == "InputMode" and (node:GetAttribute(a.prop) or modes.Cartesian) ~= value then
					-- An angle shows the number that X was.
					local turn = if value == modes.Polar then math.rad else math.deg
					for _, point in {node, table.unpack(node:GetChildren())} do
						local x = point:GetAttribute("X")
						if type(x) == "number" then point:SetAttribute("X", turn(x)) end
					end
				end
				target:SetAttribute(a.prop, value)
			elseif a.op == "rename" then
				assert(not graph:FindFirstChild(a.name))
				node.Name = a.name
			end
		end
		graph:SetAttribute("RBX_GraphTimestamp", os.time())
		graph:SetAttribute("RBX_GraphDirty", true)
		local state = graphState(graph, machine)
		state.selected, state.mask = selected, mask
		return { Animation = H:JSONEncode(state) }
	end)
end
