-- AudioEqualizerEditor uses the engine's own filter response and FFT.
do
	local targets, connections = {}, {}
	local container, analyzer, sample, disconnect, resolution
	local function analyze(enabled)
		if disconnect then disconnect() end
		disconnect = nil
		if enabled and analyzer then
			-- A zero peak can still have a decaying FFT. Only coalesce identical silent spectra.
			local silentSize
			disconnect = audioFrames(function()
				local bins = analyzer:GetSpectrum()
				local size = #bins
				for _, value in bins do
					if value ~= 0 then
						size = nil
						api.hold(100)
						break
					end
				end
				if size and size == silentSize then return end
				silentSize = size
				event(H:JSONEncode({AudioSpectrum = bins}))
				return true
			end)
		end
	end
	local function close()
		analyze(false)
		stopAudioEditor(targets, connections)
		if container then container:Destroy() end
		if sample then sample:Destroy() end
		targets, analyzer, sample, container = {}, nil, nil, nil
	end
	local function setFilter(x, filter, v)
		x.FilterType, x.Frequency, x.Gain, x.Q = Enum.AudioFilterType[filter], v[1], v[2], v[3]
	end
	local points = {}
	local function response(a)
		sample = sample or Instance.new("AudioFilter")
		setFilter(sample, a.filter, a.values)
		local count = 0
		local function add(hz)
			count += 1
			local point = points[count] or {}
			point[1], point[2] = hz, sample:GetGainAt(hz)
			points[count] = point
		end
		if a.hz then
			for _, hz in a.hz do add(hz) end
		else
			local center = math.clamp(sample.Frequency, 20, 22000)
			local function sweep(limit, step)
				local hz, ratio = center, 1
				while hz ~= limit do
					ratio += step
					hz = math.clamp(hz * ratio, 20, 22000)
					add(hz)
				end
			end
			sweep(20, -0.005)
			for i = 1, count // 2 do
				local j = count + 1 - i
				points[i], points[j] = points[j], points[i]
			end
			add(center)
			sweep(22000, 0.005)
		end
		for i = #points, count + 1, -1 do points[i] = nil end
		return {FilterResponse = {id = a.id, points = points}}
	end
	local function curve(a)
		if a.filter == "" then return end
		local x = targets[1]
		if sample and sample.FilterType == x.FilterType and sample.Frequency == x.Frequency
			and sample.Gain == x.Gain and sample.Q == x.Q then return end
		event(H:JSONEncode(response(a)))
	end
	local function publish()
		local x = targets[1]
		local data = {id = idOf(x),name = x.Name, class = x.ClassName, count = #targets,
			bypass = x.Bypass, filter = "", resolution = resolution}
		if x:IsA("AudioFilter") then
			data.filter = x.FilterType.Name
			data.values = {x.Frequency,x.Gain,x.Q,0,0}
		else
			data.values = {x.MidRange.Min,x.LowGain,x.MidGain,x.MidRange.Max,x.HighGain}
		end
		event(H:JSONEncode({Equalizer = data}))
		curve(data)
	end
	local function open(list)
		local selected = audioTargets(list, "AudioFilter", "AudioEqualizer")
		if #selected == 0 then return end
		local enabled = not targets[1] or disconnect ~= nil
		close()
		targets = selected
		local x = selected[1]
		resolution = resolution or game:DefineFastInt("AudioEqualizerEditorAnalyzerResolution", 100)
		connections = watchAudioEditor(targets, publish, close)
		publish()
		container = audioContainer("AudioEqualizerEditor_Container", "Frame")
		analyzer = audioAnalyzer(container, "AudioAnalyzer", true)
		audioTap(x, analyzer)
		analyze(enabled)
	end
	task.defer(function() game:GetService("SoundService").OpenAudioEqualizerEditorSignal:Connect(open) end)
	serve("openEqualizer",function(request,a)
		open(a.ids)
		reply(request,"Committed")
	end)
	serve("equalizer",function(request,a)
		if not targets[1] or idOf(targets[1]) ~= a.id then return reply(request,"Committed") end
		local v = a.values
		if a.hz then
			return reply(request, response(a))
		elseif a.analyze ~= nil then
			analyze(a.analyze)
			return reply(request,"Committed")
		elseif not v then
			close()
			return reply(request,"Committed")
		end
		local class = if a.filter == "" then "AudioEqualizer" else "AudioFilter"
		editAudio(request, targets, "AudioEqualizerEditor", a.dragging, function()
			for _,x in targets do
				if not x:IsA(class) then continue end
				if a.filter ~= "" then
					setFilter(x, a.filter, v)
				else
					x.LowGain,x.MidGain,x.HighGain = v[2],v[3],v[5]
					x.MidRange = NumberRange.new(v[1],v[4])
				end
				x.Bypass = a.bypass
			end
			curve(a)
		end)
	end)
end
