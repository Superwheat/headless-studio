-- AudioActions. The host owns selection and the live signal graph. Native WiringUtil
-- supplies the class allowlist, pin directions and the order for two selected nodes.
do
	-- Insert.register and MainVolume.register share the ribbon Settings component.
	local settingChanged, volumeChanged
	bindAudioSettings = function(keys)
		if not table.find(keys, "Audio/Main Volume") and not table.find(keys, "Audio/InsertInOut") then return end
		local settings = plugin:GetPluginComponent("Settings")
		local function register(key, text, tooltip, value)
			local uri = settingUri("Audio/" .. key)
			local def = {Uri = uri, Text = text, Tooltip = tooltip, Value = value, Enabled = true}
			if settings:GetAsync({uri})[1] then settings:UpdateAsync({def}) else settings:CreateAsync({def}) end
			return def
		end
		if table.find(keys, "Audio/InsertInOut") then
			register("InsertInOut", "In/Out", "In/Out", 0)
			register("InsertSpatial", "3D", "3D", 0)
			register("InsertEffect", "Effects", "Effects", 5)
		end
		if table.find(keys, "Audio/Main Volume") then
			local user = UserSettings():GetService("UserGameSettings")
			local def = register("Main Volume", "Main Volume", "Change the sound output level of Studio", user.MasterVolumeStudio)
			if settingChanged then settingChanged:Disconnect() end
			settingChanged = settings:BindAsync(def.Uri):Connect(function(value)
				user.MasterVolumeStudio = value.Value
			end)
			if volumeChanged then volumeChanged:Disconnect() end
			volumeChanged = user:GetPropertyChangedSignal("MasterVolumeStudio"):Connect(function()
				def.Value = user.MasterVolumeStudio
				settings:UpdateAsync({def})
			end)
		end
	end

	local function connect(source, target)
		if not source or not target then return end
		local _, output = api.audioPins(source.ClassName)
		if not output or not api.audioPins(target.ClassName) then return end
		for _, wire in source:GetConnectedWires("Output") do
			if wire.TargetInstance == target then return wire end
		end
		local wire = Instance.new("Wire")
		wire.Parent = if source:IsA("AudioDeviceInput") then target else source
		wire.SourceInstance, wire.TargetInstance = source, target
		if wire.SourceInstance ~= source or wire.TargetInstance ~= target then
			wire:Destroy()
			return
		end
		wire.Name = source.Name .. " -> " .. target.Name
		return wire
	end

	local function neighbors(list, inputs)
		local result = {}
		local function add(instance)
			if instance then table.insert(result, instance) end
		end
		for _, x in list do
			local before = #result
			local function wires(pin)
				for _, w in x:GetConnectedWires(pin) do
					add(if inputs then w.SourceInstance else w.TargetInstance)
				end
			end
			local input, output = api.audioPins(x.ClassName)
			if x:IsA("Wire") then add(if inputs then x.SourceInstance else x.TargetInstance) end
			if inputs then
				if input then wires("Input") end
				if x:IsA("AudioCompressor") then wires("Sidechain") end
				if x:IsA("AudioListener") then
					for _, emitter in x:GetInteractingEmitters() do add(emitter) end
				end
			else
				if output then wires("Output") end
				if x:IsA("AudioEmitter") then
					for _, listener in x:GetInteractingListeners() do add(listener) end
				end
			end
			if #result == before then add(x) end
		end
		return result
	end

	local function playing(stop)
		local result = {}
		for _, x in game:GetDescendants() do
			if x:IsA("AudioPlayer") and x.IsPlaying then
				if stop then x:Stop() end
				table.insert(result, x)
			elseif stop and x:IsA("AudioDeviceInput") and x.IsReady then
				x.Active = false
				table.insert(result, x)
			elseif stop and (x:IsA("AudioReverb") or x:IsA("AudioEcho") or x:IsA("AudioListener")) then
				x:Reset()
			end
		end
		return result
	end

	-- SoundUtil and MigrateSounds. Leave the legacy nodes intact.
	local function scriptFor(parent, name, context, source)
		local child = Instance.new("Script")
		child.Name = name
		child.Parent = parent
		child.Enabled = true
		child.RunContext = context
		child.Source = source
	end

	local effects = {
		EchoSoundEffect = {"AudioEcho", "DryLevel", "WetLevel", "Feedback", DelayTime = "Delay"},
		ChorusSoundEffect = {"AudioChorus", "Mix", "Rate", "Depth"},
		FlangeSoundEffect = {"AudioFlanger", "Mix", "Rate", "Depth"},
		ReverbSoundEffect = {"AudioReverb", "Diffusion", "Density", "WetLevel", "DryLevel", "DecayTime"},
		EqualizerSoundEffect = {"AudioEqualizer", "LowGain", "MidGain", "HighGain"},
		CompressorSoundEffect = {"AudioCompressor", "Threshold", "Ratio", "Attack", "Release", MakeupGain = "GainMakeup"},
		DistortionSoundEffect = {"AudioDistortion", "Level"},
		PitchShiftSoundEffect = {"AudioPitchShifter", Pitch = "Octave"},
		TremoloSoundEffect = {"AudioFader"},
	}
	local function effect(x)
		local fields = effects[x.ClassName]
		if not fields then return end
		local node = Instance.new(fields[1], x.Parent)
		for key, prop in fields do
			if key ~= 1 then node[if type(key) == "number" then prop else key] = x[prop] end
		end
		node.Bypass = not x.Enabled
		if x:IsA("TremoloSoundEffect") then
			for _, key in {"Duty", "Depth", "Frequency"} do node:SetAttribute(key, x[key]) end
			scriptFor(node, "TremoloScript", Enum.RunContext.Client, [=[local fader = script.Parent
local RunService = game:GetService("RunService")
local radians = 0

local function getFrequency() : number
	local frequency = fader:GetAttribute("Frequency") or 5
	return math.clamp(frequency, 0.1, 20)
end

local function getDepth() : number
	local depth = fader:GetAttribute("Depth") or 1
	return math.clamp(depth, 0, 1)
end

local function getDuty() : number
	local duty = fader:GetAttribute("Duty") or 0.5
	return math.clamp(duty, 0, 1)
end

local function update(deltaTime : number)
	local volume = 1 + getDepth() * math.sin(radians)
	radians += math.pi * getFrequency() / 24000 * deltaTime
	if radians > math.pi * 2 then
		radians -= math.pi * 2
	end
end

RunService.Heartbeat:Connect(update)
]=])
		end
		return node
	end
	local function destination(x)
		if x:IsA("Sound") then return x.SoundGroup or game:GetService("SoundService") end
		if x:IsA("SoundGroup") then
			if x.Parent and x.Parent:IsA("SoundGroup") then return x.Parent end
			return game:GetService("SoundService")
		end
	end
	local function convert(x)
		if x:IsA("SoundService") then
			return {x:FindFirstChildWhichIsA("AudioDeviceOutput") or Instance.new("AudioDeviceOutput", x)}
		end
		local chain, parent = {}, x.Parent
		local function append(node)
			if node then
				connect(chain[#chain], node)
				table.insert(chain, node)
			end
		end
		if x:IsA("SoundGroup") then
			while parent and parent:IsA("SoundGroup") do parent = parent.Parent end
		end
		local fader = Instance.new("AudioFader", parent)
		fader.Volume = x.Volume
		local player
		if x:IsA("Sound") then
			player = Instance.new("AudioPlayer", fader)
			player.Asset, player.PlaybackSpeed = x.SoundId, x.PlaybackSpeed
			player.Looping, player.TimePosition = x.Looped, x.TimePosition
			if x.Name ~= "Sound" then player.Name, fader.Name = x.Name, x.Name .. " Fader" end
			if x.Playing then scriptFor(player, "AutoPlay", Enum.RunContext.Legacy, "script.Parent:Play()\n") end
			if x.PlaybackRegionsEnabled then
				player.PlaybackRegion, player.LoopRegion = x.PlaybackRegion, x.LoopRegion
			end
			append(player)
		elseif x.Name ~= "SoundGroup" then
			fader.Name = x.Name
		end
		local ordered = {}
		for _, child in x:GetChildren() do
			if child:IsA("SoundEffect") then table.insert(ordered, child) end
		end
		table.sort(ordered, function(a, b) return a.Priority > b.Priority end)
		for _, child in ordered do
			local node = effect(child)
			append(node)
			if node then node.Parent = fader end
		end
		append(fader)
		if player and parent and (parent:IsA("BasePart") or parent:IsA("Attachment")) then
			local emitter = Instance.new("AudioEmitter", parent)
			player.Parent, fader.Parent = emitter, emitter
			if x.Name ~= "Sound" then emitter.Name = x.Name .. " Emitter" end
			emitter:SetDistanceAttenuation(api.audioRolloff(x.RollOffMode.Name, x.RollOffMinDistance, x.RollOffMaxDistance))
			append(emitter)
			local name = destination(x).Name
			local listener = workspace:FindFirstChild(name .. " Listener")
			if not listener then
				listener = Instance.new("AudioListener", workspace)
				listener.Name = name .. " Listener"
				listener.AudioInteractionGroup = name .. " Interactions"
				scriptFor(listener, "ListenerScript", Enum.RunContext.Client,
					"local listener = script.Parent\nlocal camera = workspace.CurrentCamera\nlistener.Parent = camera\n")
			end
			emitter.AudioInteractionGroup = name .. " Interactions"
			table.insert(chain, listener)
		end
		return chain
	end
	local function migrate(list)
		local graph, converted, result = {}, {}, {}
		for _, item in list do
			local x = item
			while x and not graph[x] do
				graph[x] = destination(x)
				x = graph[x]
			end
		end
		for source, target in graph do
			converted[source] = converted[source] or convert(source)
			converted[target] = converted[target] or convert(target)
			local chain = converted[source]
			connect(chain[#chain], converted[target][1])
		end
		for _, x in list do
			if x:IsA("SoundEffect") and not graph[x.Parent] then converted[x] = {effect(x)} end
		end
		for _, nodes in converted do
			for _, x in nodes do table.insert(result, x) end
		end
		return result
	end

	serve("audioAction", function(request, a)
		local selection, item = game:GetService("Selection"), a.item
		local list = selection:Get()
		local class = item:match("^Insert/(.+)$")
		if item == "Select Inputs" or item == "Select Outputs" then
			selection:Set(neighbors(list, item == "Select Inputs"))
		elseif item == "Find Playing" or item == "Stop Playing" then
			local result = playing(item == "Stop Playing")
			if item == "Find Playing" or result[1] then selection:Set(result) end
		elseif class and api.audioPins(class) ~= nil then
			return record(request, "Insert " .. class, function()
				local added = {}
				if #list == 0 then list = {workspace} end
				for _, parent in list do
					local node = Instance.new(class)
					node.Parent = parent
					table.insert(added, node)
				end
				selection:Set(added)
			end)
		elseif item == "Wire Up" or item == "Migrate" then
			local changed = false
			return record(request, if item == "Migrate" then "Migrate Sounds" else item, function()
				local result = {}
				if item == "Migrate" then
					result = migrate(list)
				elseif #list == 2 then
					local i, j = api.audioPins(list[1].ClassName, list[2].ClassName)
					if i then result = {connect(list[i], list[j])} end
				end
				changed = #result > 0
				if changed then selection:Set(result) end
			end, nil, function() return not changed end)
		end
		acknowledge(request)
	end)
end
