--!optimize 2
-- Tutorials (BuiltInStandalonePlugins/Tutorials.rbxm): Src/Util/Tutorial, Src/Util/TutorialSteps
-- and the closures of Src/Tutorials/StudioTour3, in the Edit VM of the place
-- StartPageService:startTutorial opens. The shell sends the module's steps (`ui_spec.tour`) and
-- the widget's actions, and draws TourWidget from the `TourState` this sends. Its own chunk, as
-- the services' one is at Luau's limit of 200 locals.
local api = ...
local event, hold = api.event, api.hold
local H = game:GetService("HttpService")
local handlers = {}
local Tutorials = game:GetService("TutorialService")
local Selection = game:GetService("Selection")
local History = game:GetService("ChangeHistoryService")
local Run = game:GetService("RunService")
local Workspace = game:GetService("Workspace")
local globals = { Enum = Enum, Vector3 = Vector3, Vector2 = Vector2, CFrame = CFrame, Color3 = Color3 }
local tour, advance
-- The engine sleeps when nothing is pending: keep it stepping through a timed wait.
local function delay(seconds: number, f)
	hold(seconds * 1000 + 100)
	advance = task.delay(seconds, f)
end

local function resolve(path: string): any
	local value = globals
	for name in path:gmatch("[^.]+") do
		value = value[name]
	end
	return value
end
-- `ui_spec.tour` keeps paths, unevaluated calls and closures as {path}, {call, args}, {fn};
-- steps have fields of those names too (SelectStep's `path`).
local function only(v, a: string, b: string?)
	for k in v do
		if k ~= a and k ~= b then
			return false
		end
	end
	return true
end
local function decode(v: any): any
	if type(v) ~= "table" then
		return v
	elseif v.path and only(v, "path") then
		return resolve(v.path)
	elseif v.call and only(v, "call", "args") then
		local args = {}
		for i, a in v.args do
			args[i] = decode(a)
		end
		return resolve(v.call)(table.unpack(args))
	end
	local t = {}
	for k, x in v do
		t[k] = decode(x)
	end
	return t
end

local function send(state)
	event(H:JSONEncode({ TourState = state }))
end

-- StudioTour3's locals.
local function locateBall()
	local ball = Workspace:FindFirstChild("Ball")
	if ball then
		return ball
	end
	local ok, inserted = pcall(function()
		local model = game:GetObjects(("rbxassetid://%*"):format(17274156146))[1]
		model:SetPrimaryPartCFrame(CFrame.new(Vector3.new(-363.583, 18.009, 74.073)))
		model.Parent = Workspace
		return model
	end)
	if ok and inserted then
		return inserted
	end
	warn("Could not insert ball:", inserted)
	return nil
end
local function findOrCreateWedge()
	local wedge
	for _, child in Workspace:GetChildren() do
		if child:IsA("Part") and child.Shape == Enum.PartType.Wedge then
			wedge = child
			break
		end
	end
	if not wedge then
		wedge = Instance.new("Part")
		wedge.Shape = Enum.PartType.Wedge
		wedge.Rotation = Vector3.new(0, -90, 0)
		wedge.Size = Vector3.new(40, 15, 25)
		wedge.Position = Vector3.new(-846.491, -185.828, 67.012)
		wedge.Parent = Workspace
	end
	tour.instances.wedge = wedge
	return wedge
end
local function selectBall()
	local ball = locateBall()
	if ball then
		Selection:Set({ ball })
	end
end
local closures = {
	insertMarketplace = { onSkip = locateBall },
	wedge = {
		-- Tutorials marks the tour completed here, before the remaining topics.
		onBind = function()
			Tutorials:SetTutorialCompletionStatus(true)
		end,
		onSkip = findOrCreateWedge,
		onUnbind = findOrCreateWedge,
	},
	move = {
		onSkip = function()
			findOrCreateWedge().Position = Vector3.new(-843.991, -192.828, 68.512)
		end,
	},
	rotate = {
		onSkip = function()
			findOrCreateWedge().Rotation = Vector3.new(0, -90, 0)
		end,
	},
	scale = {
		onSkip = function()
			local wedge = findOrCreateWedge()
			wedge.Position = Vector3.new(-846.491, -185.828, 67.012)
			wedge.Size = Vector3.new(40, 15, 25)
		end,
	},
	color = {
		onSkip = function()
			findOrCreateWedge().Color = Color3.fromRGB(129, 246, 136)
		end,
	},
	anchor = {
		onSkip = function()
			findOrCreateWedge().Anchored = true
		end,
	},
	select = { onSkip = selectBall },
	focus = { onSkip = selectBall },
	speed = {
		onSkip = function()
			local ball = locateBall()
			if ball then
				ball:SetAttribute("Speed", 250)
			end
		end,
	},
}
local function setLocked(locked: boolean)
	for _, d in Workspace:GetDescendants() do
		if d:IsA("BasePart") then
			d.Locked = locked
		end
	end
end

-- Util/Tutorial and TutorialSteps/TutorialStep.
local function getCurrentStepData()
	local step = tour.steps[tour.currentStep]
	local state = {
		currentStep = tour.currentStep,
		stepCount = #tour.steps,
		showNext = step.data.showNext,
		topic = table.find(tour.topics, step.data.topic),
		topics = tour.topics,
		topicStepCount = 0,
	}
	for _, s in tour.steps do
		if s.data.topic == step.data.topic then
			state.topicStepCount += 1
		end
		if s == step then
			state.topicStep = state.topicStepCount
		end
	end
	return state
end
local function setCameraFocus(step)
	local focus = step.data.cameraFocus
	local offset = step.data.cameraOffset or Vector3.new(15, 3, 0)
	local duration = step.data.cameraMoveDuration or 1.5
	if not focus then
		return
	end
	if type(focus) == "string" then
		focus = tour.instances[focus]
	end
	local target
	if typeof(focus) == "CFrame" then
		target = focus
	elseif typeof(focus) == "Vector3" then
		target = CFrame.lookAt(focus + offset, focus)
	elseif typeof(focus) == "Instance" then
		if focus:IsA("BasePart") then
			target = CFrame.lookAt(focus.Position + offset, focus.Position)
		elseif focus:IsA("Model") then
			local position = focus:GetPivot().Position
			target = CFrame.lookAt(position + Vector3.new(5, 5, 0), position)
		end
	end
	if not target then
		return
	end
	step.cameraThread = task.spawn(function()
		local camera = Workspace.CurrentCamera
		step.priorCameraType = step.priorCameraType or camera.CameraType
		local from = camera.CFrame
		camera.CameraType = Enum.CameraType.Scriptable
		local t = 0
		hold(duration * 1000 + 200)
		while t < duration do
			local pose = from:Lerp(target, math.clamp(t / duration, 0, 1))
			camera = Workspace.CurrentCamera
			if camera.CFrame ~= pose then
				camera.CFrame = pose
				api.editor._cameraApplied(camera)
				api.camera(camera.CFrame, false)
			end
			t += Run.RenderStepped:Wait()
		end
		Workspace.CurrentCamera.CFrame = target
		api.editor._cameraApplied(Workspace.CurrentCamera)
		api.camera(Workspace.CurrentCamera.CFrame, true)
		Run.RenderStepped:Wait()
		Workspace.CurrentCamera.CameraType = step.priorCameraType
		step.priorCameraType = nil
		step.cameraThread = nil
	end)
end

local increment
local function complete(step)
	step.completed = true
	if tour.steps[tour.currentStep] == step then
		increment(false)
	end
end
local function connect(step, signal, f)
	table.insert(step.connections, signal:Connect(f))
end
-- Each step kind's `bind`; `unbind` disconnects what it connected.
local kinds = {}
function kinds.Insert(step)
	connect(step, Workspace.ChildAdded, function(child)
		if not child:IsA(step.data.className) then
			return
		end
		for name, value in step.data.properties or {} do
			if child[name] ~= value then
				return
			end
		end
		if step.data.instanceId then
			tour.instances[step.data.instanceId] = child
		end
		complete(step)
	end)
end
function kinds.Move(step)
	local instance = tour.instances[step.data.instanceId]
	if instance then
		connect(step, instance:GetPropertyChangedSignal("Position"), function()
			if (instance:GetPivot().Position - step.data.position).Magnitude >= step.data.distance then
				complete(step)
			end
		end)
	end
end
function kinds.Rotate(step)
	local instance = tour.instances[step.data.instanceId]
	if instance then
		local look = instance.CFrame.LookVector
		connect(step, instance:GetPropertyChangedSignal("CFrame"), function()
			if look == instance.CFrame.LookVector then
				return
			end
			if not step.data.distance then
				return complete(step)
			end
			local r = step.data.rotation
			local base = CFrame.Angles(math.rad(r.X), math.rad(r.Y), math.rad(r.Z)).LookVector
			if math.deg(math.acos(instance.CFrame.LookVector:Dot(base))) >= step.data.distance then
				complete(step)
			end
		end)
	end
end
function kinds.Scale(step)
	local instance = tour.instances[step.data.instanceId]
	if instance then
		connect(step, instance:GetPropertyChangedSignal("Size"), function()
			local size, min = instance.Size, step.data.minSize
			if size.X >= min.X and size.Y >= min.Y and size.Z >= min.Z then
				complete(step)
			end
		end)
	end
end
function kinds.Edit(step)
	local watches = {}
	local function update()
		for _, watch in watches do
			local done = true
			for key, value in step.data.changes do
				if key == "Attributes" then
					for name, v in value do
						local now = watch.instance:GetAttribute(name)
						if if v == true then now == watch.initial.Attributes[name] else now ~= v then
							done = false
						end
					end
				else
					local now = watch.instance[key]
					if if value == true then now == watch.initial[key] else now ~= value then
						done = false
					end
				end
			end
			if done then
				return complete(step)
			end
		end
	end
	local function watch(instance)
		local initial = {}
		for key, value in step.data.changes do
			if key == "Attributes" then
				initial.Attributes = {}
				for name in value do
					initial.Attributes[name] = instance:GetAttribute(name)
				end
				connect(step, instance.AttributeChanged, update)
			else
				initial[key] = instance[key]
			end
		end
		table.insert(watches, { instance = instance, initial = initial })
		connect(step, instance.Changed, update)
	end
	for _, child in Workspace:GetChildren() do
		if child:IsA(step.data.className) then
			watch(child)
		end
	end
	connect(step, Workspace.ChildAdded, function(child)
		if child:IsA(step.data.className) then
			watch(child)
		end
	end)
end
function kinds.Select(step)
	connect(step, Selection.SelectionChanged, function()
		for _, selected in Selection:Get() do
			if selected.Name == step.data.path then
				return complete(step)
			end
		end
	end)
end
function kinds.Focus(step)
	connect(step, Workspace.CurrentCamera.Changed, function()
		complete(step)
	end)
end
function kinds.Input(step)
	local keys, inputs = {}, {}
	for _, key in step.data.keys or {} do
		keys[key] = false
	end
	for _, input in step.data.inputs or {} do
		inputs[input] = false
	end
	local function all(t)
		for _, pressed in t do
			if not pressed then
				return false
			end
		end
		return true
	end
	local function update()
		if step.data.keys and all(keys) then
			complete(step)
		end
		if step.data.inputs and all(inputs) then
			complete(step)
		end
	end
	local function onInput(input, began)
		if input.UserInputType == Enum.UserInputType.Keyboard then
			if keys[input.KeyCode] == false then
				keys[input.KeyCode] = true
				if began then
					send({ pressed = input.KeyCode.Name })
				end
				update()
			end
		elseif inputs[input.UserInputType] == false then
			inputs[input.UserInputType] = true
			update()
		end
	end
	local uis = game:GetService("UserInputService")
	connect(step, uis.InputBegan, function(input)
		onInput(input, true)
	end)
	connect(step, uis.InputChanged, function(input)
		onInput(input, false)
	end)
	-- The shell's viewport keeps its keys and wheel from the engine: it reports them.
	local function named(t, name)
		for item in t do
			if item.Name == name then
				return item
			end
		end
		return nil
	end
	step.on = {
		key = function(_, name)
			local key = named(keys, name)
			if key then
				onInput({ UserInputType = Enum.UserInputType.Keyboard, KeyCode = key }, true)
			end
		end,
		input = function(_, name)
			onInput({ UserInputType = named(inputs, name) }, false)
		end,
	}
end
-- Toolbox events, play state and the play client's humanoid come from the shell.
function kinds.ToolboxSearch(step)
	step.on = { search = complete }
end
function kinds.ToolboxInsert(step)
	step.on = { insert = complete }
end
function kinds.StartPlaytest(step)
	step.on = { playing = complete }
end
function kinds.StopPlaytest(step)
	step.on = { stopped = complete }
end
function kinds.Avatar(step)
	step.on = {
		humanoid = function(_, state)
			if state == step.data.state.Name then
				complete(step)
			end
		end,
	}
end
local showComplete = {
	Insert = true,
	Move = true,
	Rotate = true,
	Scale = true,
	Edit = true,
	Select = true,
	ToolboxInsert = true,
	Avatar = true,
}

local function unbind(step)
	if step.cameraThread then
		task.cancel(step.cameraThread)
		Workspace.CurrentCamera.CameraType = step.priorCameraType
		step.cameraThread, step.priorCameraType = nil, nil
	end
	for _, c in step.connections do
		c:Disconnect()
	end
	step.connections, step.on = {}, nil
end
local function skip(step)
	local onSkip = step.closures.onSkip
	if not onSkip then
		return
	end
	local recording = History:TryBeginRecording(("Skipping step %*/%*"):format(step.data.topic, step.data.id))
	local ok, err = pcall(onSkip, tour)
	if not ok then
		warn(("Error skipping step %*/%*: %*"):format(step.data.topic, step.data.id, err))
	end
	if recording then
		History:FinishRecording(recording, Enum.FinishRecordingOperation.Commit)
	end
end
local function setStep(index: number)
	if advance then
		task.cancel(advance)
		advance, tour.incrementing = nil, false
	end
	local step = tour.steps[index]
	tour.currentStep = index
	if api.editor then
		api.editor._tourLimits = step.data.toolboxLimits
	end
	send({ step = getCurrentStepData() })
	setCameraFocus(step)
	local bind = kinds[step.data.kind]
	if bind then
		bind(step)
	end
	if step.closures.onBind then
		step.closures.onBind(tour)
	end
end
local function finishIncrement()
	advance = nil
	if tour.currentStep == #tour.steps then
		tour.completed = true
		setLocked(false)
		send({ completed = true })
	else
		setStep(tour.currentStep + 1)
	end
	tour.incrementing = false
end
function increment(skipping: boolean)
	if tour.incrementing then
		return
	end
	tour.incrementing = true
	local step = tour.steps[tour.currentStep]
	if step.closures.onUnbind then
		step.closures.onUnbind(tour)
	end
	unbind(step)
	local data = getCurrentStepData()
	if data.topic == #tour.topics and data.topicStep == data.topicStepCount then
		return finishIncrement()
	end
	if skipping then
		data.kind = "Skipped"
		send({ step = data })
		skip(step)
		delay(1.5, finishIncrement)
	elseif showComplete[step.data.kind] then
		delay(0.4, function()
			data.kind = "Completed"
			send({ step = data })
			delay(2, finishIncrement)
		end)
	else
		finishIncrement()
	end
end

-- KnowledgeTutorials/Src/Util/getTutorialSource. Only the engine touches the
-- active ServerStorage and reads the public asset. Never require its source.
local function watchTutorial(config)
	local storage = game:GetService("ServerStorage")
	local function matches(v)
		return v:IsA("IntValue") and v.Name:find("%.tutorial$")
	end
	local function trusted(id)
		local marketplace = game:GetService("MarketplaceService")
		local ok, info = pcall(marketplace.GetProductInfo, marketplace, id, Enum.InfoType.Asset)
		if ok and info and info.IsPublicDomain and info.Creator then
			for _, creator in config.creators do
				if creator.CreatorType == info.Creator.CreatorType and creator.CreatorTargetId == info.Creator.CreatorTargetId then
					return true
				end
			end
		end
		return false
	end
	local function read(id)
		local ok, items = pcall(game.GetObjects, game, ("rbxassetid://%*"):format(id))
		if ok and items and #items == 1 then
			local item = items[1]
			local source
			if item:IsA("LuaSourceContainer") then
				local _, _, _, markdown = item.Source:find("^%-%-%[(=*)%[%s*(.-)%s*%-%-%]%1%]%s*$")
				source = markdown or item.Source
			elseif item:IsA("StringValue") then
				source = item.Value
			end
			item:Destroy()
			return source
		end
		return nil
	end
	local connection, loading
	local pending = {}
	local function scan()
		if loading then return end
		loading = true
		local i = 1
		while i <= #pending do
			local id = pending[i]
			i += 1
			local source = trusted(id) and read(id)
			if source then
				connection:Disconnect()
				local enums
				if source:find("Enum", 1, true) then
					enums = {}
					for _, enum in Enum:GetEnums() do
						enums[tostring(enum)] = "Enum"
					end
				end
				send({ knowledge = source, enums = enums })
				return
			end
		end
		table.clear(pending)
		loading = false
	end
	local added = if config.direct then storage.ChildAdded else storage.DescendantAdded
	connection = added:Connect(function(v)
		if matches(v) then
			table.insert(pending, v.Value)
			scan()
		end
	end)
	local nodes = if config.direct then storage:GetChildren() else storage:GetDescendants()
	local start = os.clock()
	for _, v in nodes do
		if config.direct and os.clock() - start >= config.scanMs / 1000 then break end
		if matches(v) then table.insert(pending, v.Value) end
	end
	scan()
end

local function findInstance(path, class)
	local object = game
	for _, name in path:split(".") do
		if name == "" then
			return nil
		end
		object = object:FindFirstChild(name)
		if not object then
			return nil
		end
	end
	return if not class or object:IsA(class) then object else nil
end

-- isStepComplete/stepHandlers/instanceMatch. Keep typed property reads and
-- comparisons inside the edit VM, including userdata FuzzyEq and Lua patterns.
local constructors = { Vector3 = Vector3.new, Vector2 = Vector2.new, CFrame = CFrame.new,
	UDim = UDim.new, UDim2 = UDim2.new, Rect = Rect.new }
local function convert(value, kind)
	if kind == "boolean" then
		return value:lower() == "true"
	elseif kind == "number" then
		return tonumber(value)
	elseif kind == "EnumItem" then
		local t, item = value:match("^Enum%.(%w+)%.(%w+)$")
		return Enum[t][item]
	elseif constructors[kind] then
		local parts = value:split(",")
		-- createFromNumericComponents falls back to the type's zero value
		-- if any component or the constructor's arity is invalid.
		for i, part in parts do
			parts[i] = tonumber(part) or part
		end
		local ok, result = pcall(constructors[kind], table.unpack(parts))
		if ok then
			return result
		end
		if kind == "CFrame" then return CFrame.identity end
		if kind == "Vector3" then return Vector3.zero end
		if kind == "Vector2" then return Vector2.zero end
		if kind == "UDim" then return UDim.new(0, 0) end
		return constructors[kind](0, 0, 0, 0)
	end
	return value
end

local function matchesProperty(actual, raw)
	local op, value = raw:match("^=(.-)%((.+)%)$")
	local kind = typeof(actual)
	local ok, expected = pcall(convert, value or raw, kind)
	if not ok then
		expected = value or raw
	end
	if op == "MATCH" then
		return tostring(actual):match(tostring(expected)) ~= nil
	elseif op == "GREATERTHAN" then
		return tonumber(actual) > tonumber(expected)
	elseif op == "LESSTHAN" then
		return tonumber(actual) < tonumber(expected)
	elseif op == "FUZZYEQUALS" then
		return math.abs((tonumber(actual) or 0) - (tonumber(expected) or 0)) < 0.001 * (tonumber(expected) or 1)
	elseif op == "VEC_FUZZYEQUALS" or op == "VEC_GREATERTHAN" or op == "VEC_LESSTHAN"
		or op == "CFRAME_FUZZYEQUALS" or op == "CFRAME_GREATERTHAN" or op == "CFRAME_LESSTHAN" then
		if kind ~= (if op:match("^VEC_") then "Vector3" else "CFrame") then
			return false
		end
		if op:match("_FUZZYEQUALS$") then
			return expected:FuzzyEq(actual)
		end
		if kind == "CFrame" then
			actual, expected = actual.Position, expected.Position
		end
		if op:match("_LESSTHAN$") then
			return actual.X < expected.X and actual.Y < expected.Y and actual.Z < expected.Z
		end
		return actual.X > expected.X and actual.Y > expected.Y and actual.Z > expected.Z
	end
	local equal = if typeof(expected) == kind then expected == actual else tostring(expected) == tostring(actual)
	return if op == "NOT" then not equal else equal
end

local function instanceMatch(attrs)
	local obj = findInstance(attrs.target)
	if not obj or (attrs["target-state-Selected"] and not table.find(Selection:Get(), obj)) then
		return false
	end
	for key, raw in attrs do
		local name = key:match("^target%-prop%-(.+)$")
		if name and not matchesProperty(obj[name], raw) then
			return false
		end
	end
	return true
end

-- Markdown's checkStepCompletions latches satisfied steps until its AST changes.
-- Re-evaluate only on changes to a watched path, its properties or selection.
local subscriptions, dirty = {}, nil
local function watchSteps(steps)
	for _, conn in subscriptions do
		conn:Disconnect()
	end
	subscriptions, dirty = {}, nil
	local current = subscriptions
	-- Notify the reader once, then sample the final values on its next 500 ms boundary.
	local function check()
		if subscriptions == current and not dirty then
			dirty = steps
			send({ knowledgeDirty = true })
		end
	end
	local function watch(signal, callback)
		if not current[signal] then
			current[signal] = signal:Connect(callback or check)
		end
	end
	local missing = {}
	local function arrived(child)
		local wanted = missing[child.Parent]
		if wanted and wanted[child.Name] then
			check()
		end
	end
	local selected = false
	for i, step in steps do
		local attrs = step.attrs
		local ok, matched = pcall(instanceMatch, attrs)
		if ok and matched then
			steps[i] = nil
			send({ knowledgeStep = step.offset })
			continue
		end
		selected = selected or attrs["target-state-Selected"]
		local obj = game
		for _, name in attrs.target:split(".") do
			local parent = obj
			obj = parent:FindFirstChild(name)
			if not obj then
				missing[parent] = missing[parent] or {}
				missing[parent][name] = true
				watch(parent.ChildAdded, arrived)
				break
			end
			watch(obj.AncestryChanged)
			watch(obj:GetPropertyChangedSignal("Name"))
		end
		if obj then
			for key in attrs do
				local name = key:match("^target%-prop%-(.+)$")
				if name then
					local ok, signal = pcall(obj.GetPropertyChangedSignal, obj, name)
					if ok then
						watch(signal)
					end
				end
			end
		end
	end
	if selected then
		watch(Selection.SelectionChanged)
	end
	if next(missing) then
		-- Missing paths may resolve through a rename, without ChildAdded. Use
		-- one document observer instead of subscribing to every sibling.
		watch(game.ItemChanged, function(child, property)
			if property == "Name" then
				arrived(child)
			end
		end)
	end
end

local function handle(a)
	if a.knowledge then
		task.spawn(watchTutorial, a.knowledge)
	elseif a.knowledgeSteps then
		watchSteps(a.knowledgeSteps)
	elseif a.knowledgeCheck then
		if dirty then
			watchSteps(dirty)
		end
	elseif a.selectInstance then
		local object = findInstance(a.selectInstance, a.class)
		if object then
			Selection:Set({ object })
		end
	elseif a.start then
		if tour then
			unbind(tour.steps[tour.currentStep])
		end
		tour = { steps = {}, topics = {}, instances = {}, currentStep = 0 }
		for _, raw in a.start do
			local data = decode(raw)
			if data.topic ~= tour.topics[#tour.topics] then
				table.insert(tour.topics, data.topic)
			end
			table.insert(tour.steps, { data = data, closures = closures[data.id] or {}, connections = {} })
		end
		-- StudioTour3.onStart
		tour.instances.camera = Workspace.CurrentCamera
		setLocked(true)
		setStep(1)
	elseif not tour or tour.completed then
		return
	elseif a.next then
		increment(not tour.steps[tour.currentStep].data.showNext)
	elseif a.back and tour.currentStep ~= 1 then
		unbind(tour.steps[tour.currentStep])
		setStep(tour.currentStep - 1)
	elseif a.topic then
		-- Util/Tutorial selectTopic: later topics skip every step before them.
		local target
		for i, step in tour.steps do
			if step.data.topic == tour.topics[a.topic] then
				target = i
				break
			end
		end
		if target and target ~= tour.currentStep then
			unbind(tour.steps[tour.currentStep])
			for i = tour.currentStep, target - 1 do
				skip(tour.steps[i])
			end
			setStep(target)
		end
	else
		local step = tour.steps[tour.currentStep]
		local on = step.on and step.on[a.event]
		if on then
			on(step, a.value)
		end
	end
end
-- Every call gets its one reply; the steps' own state goes out as events.
function handlers.tour(request: number, args: string)
	task.spawn(function()
		local ok, err = pcall(function() handle(H:JSONDecode(args)) end)
		api.send(request, H:JSONEncode(if ok then { TourState = {} } else { Fault = tostring(err) }), false)
	end)
end

if Tutorials:ShouldLaunchTutorial() then
	send({ launch = true })
end
