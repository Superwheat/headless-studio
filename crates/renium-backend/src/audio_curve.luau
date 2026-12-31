-- SoundService supplies each editor's targets independently of Selection.
do
	local service = game:GetService("SoundService")
	local editors = {}
	local function close(directional)
		local state = editors[directional]
		if state then
			stopAudioEditor(state.instances, state.connections)
		end
		editors[directional] = nil
	end
	local function open(directional, targets)
		local selected = audioTargets(targets, "AudioEmitter", "AudioListener")
		if #selected == 0 then return end
		close(directional)
		local first = selected[1]
		local property = directional and "AngleAttenuation" or "DistanceAttenuation"
		local function publish()
			local points = {}
			local data = if directional then first:GetAngleAttenuation() else first:GetDistanceAttenuation()
			for x, y in data do table.insert(points, {x, y}) end
			event(H:JSONEncode({ AudioCurve = {directional = directional, id = idOf(first), class = first.ClassName,
				name = first.Name, count = #selected, points = points} }))
		end
		local connections = watchAudioEditor(selected, publish, function() close(directional) end, property)
		editors[directional] = {instances = selected, connections = connections, property = property}
		publish()
	end
	task.defer(function()
		service.OpenAttenuationCurveEditorSignal:Connect(function(targets) open(false, targets) end)
		service.OpenDirectionalCurveEditorSignal:Connect(function(targets) open(true, targets) end)
	end)
	serve("openAudioCurve", function(request, a)
		open(a.directional, a.ids)
		reply(request, "Committed")
	end)
	serve("editAudioCurve", function(request, a)
		local state = editors[a.directional]
		if not state or idOf(state.instances[1]) ~= a.id then return reply(request, "Committed") end
		if not a.points then
			close(a.directional)
			return reply(request, "Committed")
		end
		local data = {}
		for _, pt in a.points do data[pt[1]] = pt[2] end
		editAudio(request, state.instances, state.property, a.dragging, function()
			for _, x in state.instances do
				if a.directional then x:SetAngleAttenuation(data) else x:SetDistanceAttenuation(data) end
			end
		end)
	end)
end
