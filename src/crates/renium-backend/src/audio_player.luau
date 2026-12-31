-- AudioPlayerEditor AssetUtil / PlayerUtil. Only engine objects and asynchronous reads live here.
do
	local session
	local function publish(s, update)
		if session == s then event(H:JSONEncode({Player = {id = s.id, update = update}})) end
	end
	local function stop(s)
		if s.playing then
			s.playing:Disconnect()
			s.playing = nil
			publish(s, {Playing = false})
		end
	end
	local function close()
		if not session then return end
		stopAudioEditor(session.targets, session.connections)
		if session.playing then session.playing:Disconnect() end
		if session.wiring then session.wiring:Disconnect() end
		session.folder:Destroy()
		session = nil
	end
	local function read(x)
		local sound = x:IsA("Sound")
		local regions = not sound or x.PlaybackRegionsEnabled
		local function range(r)
			return if regions then {r.Min, r.Max} else {0, 60000}
		end
		return {asset = x.AudioContent.Uri or "", volume = x.Volume, speed = x.PlaybackSpeed,
			looping = if sound then x.Looped else x.Looping, playback = range(x.PlaybackRegion),
			loop_region = range(x.LoopRegion), position = x.TimePosition}
	end
	-- AssetUtil.isPropertyChanged ignores unrelated signals and float round trips.
	local function changed(prev, current)
		local function different(a, b)
			return math.abs(a - b) >= 0.0001
		end
		local function range(a, b)
			return different(a[1], b[1]) or different(a[2], b[2])
		end
		return prev.asset ~= current.asset or prev.looping ~= current.looping
			or different(prev.volume, current.volume) or different(prev.speed, current.speed)
			or different(prev.position, current.position)
			or range(prev.playback, current.playback) or range(prev.loop_region, current.loop_region)
	end
	local function assign(x, data)
		x.Volume, x.PlaybackSpeed = data.volume, data.speed
		if x:IsA("Sound") then
			x.Looped, x.PlaybackRegionsEnabled = data.looping, true
		else
			x.Looping = data.looping
		end
		x.PlaybackRegion = NumberRange.new(table.unpack(data.playback))
		x.LoopRegion = NumberRange.new(table.unpack(data.loop_region))
	end
	local function route(s, context)
		if s.wiring then
			s.wiring:Disconnect()
			s.wiring = nil
		end
		for _, x in s.outputs do x:Destroy() end
		table.clear(s.outputs)
		local function wire(target, original)
			local w = Instance.new("Wire")
			w.SourceInstance = s.player
			if original then w.TargetName = original.TargetName end
			w.TargetInstance, w.Parent = target, s.folder
			s.outputs[original or w] = w
		end
		if context and s.source then
			for _, w in s.source:GetConnectedWires("Output") do wire(w.TargetInstance, w) end
			s.wiring = s.source.WiringChanged:Connect(function(connected, _, w, target)
				if connected then return wire(target, w) end
				if s.outputs[w] then
					s.outputs[w]:Destroy()
					s.outputs[w] = nil
				end
			end)
		else
			local output = Instance.new("AudioDeviceOutput")
			output.Parent = s.folder
			s.outputs[output] = output
			wire(output)
		end
	end
	local function loadAsset(s, uri)
		if s.asset == uri then return end
		s.asset = uri
		if s.ready then s.ready:Disconnect() end
		s.generation += 1
		local generation = s.generation
		local player = s.player
		player.AudioContent = Content.fromUri(uri)
		local id = tonumber(string.match(uri, "^rbxassetid://(%d+)$"))
		if id then
			task.spawn(function()
				local ok, info = pcall(function() return game:GetService("MarketplaceService"):GetProductInfoAsync(id) end)
				if generation == s.generation and ok and info and info.AssetTypeId == Enum.AssetType.Audio.Value then
					publish(s, {AssetName = info.Name or ""})
				end
			end)
		end
		if uri == "" then return end
		local function waveform()
			if session ~= s or generation ~= s.generation or not player.IsReady then return end
			if s.ready then s.ready:Disconnect() end
			local length = player.TimeLength
			publish(s, {Waveform = {length = length, samples = {}}})
			local ok, samples = pcall(function()
				return player:GetWaveformAsync(NumberRange.new(0, length), 500)
			end)
			if ok and generation == s.generation then publish(s, {Waveform = {length = length, samples = samples}}) end
		end
		if player.IsReady then
			task.spawn(waveform)
		else
			s.ready = player:GetPropertyChangedSignal("IsReady"):Connect(waveform)
		end
	end
	serve("openPlayer", function(request, a)
		local targets = audioTargets(a.ids, "AudioPlayer", "Sound")
		local first = targets[1]
		if not first then return reply(request, "Committed") end
		close()
		local folder = audioContainer("AudioPlayerEditor_Container")
		local s = {folder = folder, player = Instance.new("AudioPlayer"), outputs = {},
			id = idOf(first), targets = targets, generation = 0}
		session = s
		s.player.Parent = folder
		if first:IsA("AudioPlayer") then
			s.source = first
		else
			local ok, shim = pcall(game.GetFastFlag, game, "SoundShimEnabledLua")
			if ok and shim then s.source = first:GetUnderlyingAudioPlayer() end
		end
		route(s, false)
		local data = read(first)
		s.data = data
		publish(s, {Open = {id = s.id, name = first.Name, class = first.ClassName, count = #targets,
			can_route = s.source ~= nil, settings = data}})
		assign(s.player, data)
		loadAsset(s, data.asset)
		s.connections = watchAudioEditor(targets, function()
			local current = read(first)
			if not changed(s.data, current) then return end
			s.data = current
			publish(s, {Changed = current})
			assign(s.player, current)
			loadAsset(s, current.asset)
		end, close)
		reply(request, "Committed")
	end)
	serve("editPlayer", function(request, a)
		local s, action = session, a.action
		if not s or s.id ~= a.id then return reply(request, "Committed") end
		local p = s.player
		if action == "Close" then close()
		elseif action == "Stop" then
			stop(s)
			p:Stop()
		elseif action.Play then
			p.TimePosition = action.Play
			if not p.IsPlaying then p:Play() end
			if not s.playing then
				publish(s, {Playing = true})
				s.playing = Run.Heartbeat:Connect(function()
					if s.position ~= p.TimePosition then
						s.position = p.TimePosition
						publish(s, {Position = s.position})
					end
					if p.IsPlaying then api.hold(100) else stop(s) end
				end)
			end
			s.position = p.TimePosition
			api.hold(100)
		elseif action.Seek then p.TimePosition = action.Seek
		elseif action.Context ~= nil then route(s, action.Context)
		elseif action.Preview or action.Save then
			local data = action.Preview or action.Save
			assign(p, data)
			loadAsset(s, data.asset)
			s.data = data
			editAudio(request, s.targets, "AudioPlayerEditor", action.Preview ~= nil, function()
				for _, x in s.targets do
					x.AudioContent = Content.fromUri(data.asset)
					assign(x, data)
					x.TimePosition = data.position
				end
			end)
			return
		end
		reply(request, "Committed")
	end)
end
