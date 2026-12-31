-- Hosted engine handles only. The compressor graph, knobs, and history are native.
do
	local targets, connections = {}, {}
	local folder, meters, disconnect
	-- MeteringLine starts empty on open and resume. Stop sending once all 100
	-- samples are silent, and start again on the next audible frame.
	local function analyze(on)
		if disconnect then disconnect() end
		disconnect = nil
		if not (on and meters) then return end
		local input, output, side, tail = meters[1], meters[2], meters[3], 100
		disconnect = audioFrames(function()
			local a, b, c = input.PeakLevel, output.PeakLevel, side.PeakLevel
			if math.max(a, b, c) > 0.0001 then tail = 100
			elseif tail > 0 then tail -= 1
			else return end
			event(H:JSONEncode({DynamicsPeaks = {a, b, c}}))
			api.hold(100)
			return tail > 0
		end)
	end
	local function close()
		analyze(false)
		stopAudioEditor(targets, connections)
		if folder then folder:Destroy() end
		folder, targets, meters = nil, {}, nil
	end
	local function publish()
		local x = targets[1]
		local values = if x:IsA("AudioLimiter")
			then {x.MaxLevel, 1000000, 0, x.Release, 0}
			else {x.Threshold, x.Ratio, x.Attack, x.Release, x.MakeupGain}
		event(H:JSONEncode({Dynamics = {id = idOf(x), count = #targets, class = x.ClassName, name = x.Name,
			bypass = x.Bypass, values = values}}))
	end
	local function open(list)
		local selected = audioTargets(list, "AudioLimiter", "AudioCompressor")
		if #selected == 0 then return end
		local enabled = not targets[1] or disconnect ~= nil
		close()
		targets = selected
		local x = targets[1]
		connections = watchAudioEditor(targets, publish, close)
		publish()
		folder = audioContainer("AudioCompressorEditor_Container")
		meters = {audioAnalyzer(folder, "InAnalyzer"), audioAnalyzer(folder, "OutAnalyzer"), audioAnalyzer(folder, "SidechainAnalyzer")}
		local input, output, side = table.unpack(meters)
		audioTap(x, output)
		local wires = {}
		local function attach(connected, pin, wire, source)
			if pin ~= "Input" and pin ~= "Sidechain" then return end
			if connected then
				wires[wire] = audioTap(source, if pin == "Input" then input else side)
			elseif wires[wire] then
				wires[wire]:Destroy()
				wires[wire] = nil
			end
		end
		for _, pin in x:GetInputPins() do
			for _, wire in x:GetConnectedWires(pin) do
				if wire.SourceInstance then attach(true, pin, wire, wire.SourceInstance) end
			end
		end
		table.insert(connections, x.WiringChanged:Connect(attach))
		analyze(enabled)
	end
	task.defer(function() game:GetService("SoundService").OpenAudioCompressorEditorSignal:Connect(open) end)
	serve("openDynamics",function(request,a)
		open(a.ids)
		reply(request,"Committed")
	end)
	serve("editDynamics",function(request,a)
		if not targets[1] or idOf(targets[1]) ~= a.id then return reply(request,"Committed") end
		if a.analyze ~= nil then
			analyze(a.analyze)
			return reply(request,"Committed")
		elseif not a.values then
			close()
			return reply(request,"Committed")
		end
		local t,ratio,attack,release,gain = table.unpack(a.values)
		editAudio(request, targets, "AudioCompressorEditor", a.dragging, function()
			for _, x in targets do
				if x:IsA("AudioCompressor") then
					x.Threshold,x.Ratio,x.Attack,x.MakeupGain = t, ratio, attack, gain
				else
					x.MaxLevel = t
				end
				x.Release, x.Bypass = release, a.bypass
			end
		end)
	end)
end
