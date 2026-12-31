-- Engine readings for the native monitor. Connections and meters live only while subscribed.
-- MainPlugin.closeOnDMChange and DMCoordinator.onViewMount. The focused
-- session is available on Studio plugin threads with access to the MDI.
local function onAudioModelClosing(close)
	local ok, session = pcall(function()
		return plugin.MultipleDocumentInterfaceInstance.FocusedDataModelSession
	end)
	if ok and session then return session.CurrentDataModelTypeAboutToChange:Connect(close) end
	return nil
end

local function audioAnalyzer(parent, name, spectrum)
	local analyzer = Instance.new("AudioAnalyzer")
	analyzer.Name = name or analyzer.Name
	analyzer.SpectrumEnabled = spectrum == true
	analyzer.Parent = parent
	return analyzer
end

local function audioTap(source, analyzer)
	local wire = Instance.new("Wire")
	wire.SourceInstance, wire.TargetInstance, wire.Parent = source, analyzer, analyzer
	return wire
end

local function playingAudio(x)
	if x:IsA("Sound") then return x.Playing end
	if x:IsA("AudioDeviceInput") then return x.IsReady and not x.Muted and not x.MutedByLocalUser end
	if x:IsA("AudioListener") then return #x:GetInteractingEmitters() > 0 end
	return not x:IsA("AudioEmitter") and x.IsPlaying
end

local sources, audioFrames = {}, nil
do
	local listeners, watches = {}, {}
	local playback = {Sound = true, AudioPlayer = true, AudioDeviceInput = true, AudioTextToSpeech = true}
	local routing = {Wire = true, SoundGroup = true}
	local added, removed, heartbeat, changed
	local function tick()
		local busy, dirty = false, changed
		changed = false
		for sample in listeners do
			if sample(dirty) then busy = true end
		end
		if busy or changed then return end
		for x in watches do
			if playback[x.ClassName] and playingAudio(x) then return end
		end
		heartbeat:Disconnect()
		heartbeat = nil
	end
	local function wake()
		changed = true
		if not heartbeat then heartbeat = Run.Heartbeat:Connect(tick) end
	end
	audioFrames = function(sample)
		listeners[sample] = true
		wake()
		if not added then
			local gui, shim = game:GetService("GuiService"), game:FindService("SoundShimService")
			local function track(x)
				local class = x.ClassName
				local source = playback[class] or class == "AudioListener" or class == "AudioEmitter"
				if not source then
					if routing[class] == nil then routing[class] = class:sub(1, 5) == "Audio" or x:IsA("SoundEffect") end
					if not routing[class] then return end
				end
				local internal = x:IsDescendantOf(gui) or shim and x:IsDescendantOf(shim)
				if internal and not playback[class] then return end
				if source and not internal then sources[x] = true end
				watches[x] = x.Changed:Connect(wake)
				wake()
			end
			for _, x in game:GetDescendants() do track(x) end
			added = game.DescendantAdded:Connect(track)
			removed = game.DescendantRemoving:Connect(function(x)
				if not watches[x] then return end
				watches[x]:Disconnect()
				watches[x], sources[x] = nil, nil
				wake()
			end)
		end
		return function()
			listeners[sample] = nil
			if next(listeners) then return end
			if heartbeat then heartbeat:Disconnect() end
			added:Disconnect()
			removed:Disconnect()
			heartbeat, added, removed = nil, nil, nil
			for _, c in watches do c:Disconnect() end
			table.clear(watches)
			table.clear(sources)
		end
	end
end

local stopAudio
serve("audioMonitor", function(request, a)
	if stopAudio then stopAudio() end
	if not a.enabled then
		return reply(request, { Audio = { nodes = {}, peak = 0 } })
	end
	local sound = game:GetService("SoundService")
	local gui = game:GetService("GuiService")
	local meters, names = {}, {}
	local folder
	local function asset(uri)
		local id = uri:match("rbxassetid://(%d+)$")
		if not id then return uri end
		if not names[uri] then
			names[uri] = "..."
			task.spawn(function()
				local ok, info = pcall(function() return game:GetService("MarketplaceService"):GetProductInfoAsync(tonumber(id)) end)
				names[uri] = if ok and info then info.Name else uri
			end)
		end
		return names[uri]
	end
	local wiring = {}
	local function unmeter(x)
		if wiring[x] then
			wiring[x]:Disconnect()
			wiring[x] = nil
		end
		meters[x]:Destroy()
		meters[x] = nil
	end
	local function meter(x, pins)
		if not a.metering then return nil end
		if not folder then
			folder = Instance.new("Folder")
			folder.Name = "AudioActivityMonitor_Metering"
			folder.Parent = gui
		end
		if not meters[x] then
			local analyzer = audioAnalyzer(folder)
			meters[x] = analyzer
			if #pins > 0 then
				audioTap(x, analyzer)
			else
				for _, pin in x:GetInputPins() do
					for _, wire in x:GetConnectedWires(pin) do audioTap(wire.SourceInstance, analyzer) end
				end
				wiring[x] = x.WiringChanged:Connect(function()
					unmeter(x)
					meter(x, x:GetOutputPins())
				end)
			end
		end
		return meters[x].PeakLevel
	end
	local function effect(n, x)
		if x:IsA("AudioReverb") or x:IsA("AudioEcho") or x:IsA("ReverbSoundEffect") or x:IsA("EchoSoundEffect") then
			table.insert(n.db, { x.DryLevel, x.WetLevel })
		elseif x:IsA("AudioEqualizer") or x:IsA("EqualizerSoundEffect") then
			table.insert(n.db, { x.LowGain, x.MidGain, x.HighGain })
		elseif x:IsA("AudioCompressor") then
			table.insert(n.db, { x.MakeupGain })
		elseif x:IsA("CompressorSoundEffect") then
			table.insert(n.db, { x.GainMakeup })
		end
	end
	local function position(x)
		local ok, cf = pcall(function() return x:GetWorldCFrame() end)
		return if ok and cf then cf.Position else nil
	end
	local function frame()
		local nodes, seen, playing = {}, {}, false
		local function sample(x)
			if seen[x] then return end
			seen[x] = true
			local n = { id = idOf(x), class = x.ClassName, name = x.Name, path = x:GetFullName(), db = {}, outputs = {} }
			table.insert(nodes, n)
			if x:IsA("Sound") or x:IsA("AudioPlayer") then
				local ok, state = pcall(function() return x:GetPlaybackState() end)
				if ok then n.state = state end
			end
			if x:IsA("Sound") then
				n.asset, n.volume, n.level = asset(x.SoundId), x.Volume, x.PlaybackLoudness
				local pos = position(x)
				if pos then
					local ok, cf = pcall(function() return sound:GetListenerWorldCFrame() end)
					n.attenuation = x.RollOffGain
					if ok and cf then n.distance = (cf.Position - pos).Magnitude end
				end
				n.groups = {}
				local group = x
				while group and (group == x or group:IsA("SoundGroup")) do
					if group ~= x then table.insert(n.groups, group.Volume) end
					for _, child in group:GetChildren() do
						if child:IsA("SoundEffect") and child.Enabled then effect(n, child) end
					end
					group = if group == x then x.SoundGroup else group.Parent
				end
				return
			end
			local pins = x:GetOutputPins()
			if sources[x] or x:IsA("AudioDeviceOutput") then n.level = meter(x, pins) end
			if x:IsA("AudioPlayer") then
				n.asset, n.volume = asset(x.Asset), x.Volume
			elseif x:IsA("AudioDeviceInput") then
				n.asset, n.volume = if x.Player then x.Player.Name else "", x.Volume
			elseif x:IsA("AudioTextToSpeech") then
				n.asset, n.volume = '"' .. x.Text .. '"', x.Volume
			elseif x:IsA("AudioEmitter") then
				local pos = position(x)
				n.attenuation = 0
				for _, listener in x:GetInteractingListeners() do
					local other = position(listener)
					local gain = x:GetAudibilityFor(listener)
					if pos and other then
						n.distance = math.min(n.distance or math.huge, (pos - other).Magnitude)
						n.attenuation += gain
					end
					table.insert(n.outputs, { idOf(listener), gain })
					sample(listener)
				end
			elseif x:IsA("AudioFader") then
				if not x.Bypass then n.volume = x.Volume end
			elseif #pins > 0 and not x:IsA("AudioListener") then
				local ok, bypass = pcall(function() return x.Bypass end)
				if not ok or not bypass then effect(n, x) end
			end
			for _, pin in pins do
				for _, wire in x:GetConnectedWires(pin) do
					local target = wire.TargetInstance
					if target and wire.TargetName ~= "Sidechain" and not target:IsDescendantOf(gui) then
						table.insert(n.outputs, { idOf(target), 1 })
						sample(target)
					end
				end
			end
		end
		for x in sources do
			if playingAudio(x) then
				sample(x)
				if not x:IsA("AudioListener") then playing = true end
			end
		end
		for x in meters do
			if not seen[x] then unmeter(x) end
		end
		local ok, copies = pcall(function() return sound:GetDetachedPlaybackData() end)
		if ok then
			for key, d in copies do
				playing = true
				local x = d.Instance
				table.insert(nodes, { detached = tostring(key), class = "DetachedSound", id = x and idOf(x),
					name = if x then x.Name else d.Name, path = if x then x:GetFullName() else d.Name,
					asset = asset(d.SoundId), state = d.PlaybackState, volume = d.Volume, distance = d.Distance,
					attenuation = d.AttenuationFactor, gain = d.PotentialAudibility, level = d.Metering })
			end
		end
		local success, peak = pcall(function() return sound:GetPeakLevel() end)
		return {nodes = nodes, peak = if success then peak else 0}, playing
	end
	pcall(function() sound:EnableDetachedPlaybackMetadata() end)
	local tail = 0
	local disconnect = audioFrames(function(changed)
		if not changed and tail == 0 then return end
		local data, playing = frame()
		if playing or data.peak > 0 then tail = 180
		elseif tail > 0 then tail -= 1 end
		event(H:JSONEncode({Audio = data}))
		api.hold(100)
		return tail > 0
	end)
	local closing
	stopAudio = function()
		stopAudio = nil
		if closing then closing:Disconnect() end
		disconnect()
		for _, connection in wiring do connection:Disconnect() end
		if folder then folder:Destroy() end
	end
	closing = onAudioModelClosing(stopAudio)
	reply(request, {Audio = frame()})
end)
