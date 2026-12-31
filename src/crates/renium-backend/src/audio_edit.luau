-- useCurve, useDataHook and useNodeHook update the engine throughout a drag.
-- Keep one undo step per gesture and suppress change echoes while the pointer owns the values.
local audioDrags = {}
local function finishAudioDrag(targets, cancelledLabel)
	local recording = audioDrags[targets]
	if recording then
		audioDrags[targets] = nil
		History:FinishRecording(recording, if cancelledLabel then Enum.FinishRecordingOperation.Cancel else Enum.FinishRecordingOperation.Commit)
		if cancelledLabel then History:SetWaypoint(cancelledLabel) end
	end
end

local function editAudio(request, targets, label, dragging, edit)
	if not audioDrags[targets] then
		if not dragging or not Run:IsEdit() then return record(request, label, edit) end
		api.prepareRecording(History)
		audioDrags[targets] = History:TryBeginRecording(label)
		if not audioDrags[targets] then return record(request, label, edit) end
	end
	local ok, err = pcall(edit)
	if not dragging or not ok then finishAudioDrag(targets, not ok and label) end
	reply(request, if ok then "Committed" else {Fault = tostring(err)}, ok and not dragging)
end

local function audioTargets(list, a, b)
	local targets = {}
	for _, item in list do
		local x = if type(item) == "number" then objs[item] else item
		if x and (x:IsA(a) or x:IsA(b)) then table.insert(targets, x) end
	end
	return targets
end

local function watchAudioEditor(targets, publish, close, property)
	local connections, pending = {}, false
	local function refresh()
		if pending or audioDrags[targets] then return end
		pending = true
		task.defer(function()
			pending = false
			if connections[1] and not audioDrags[targets] then publish() end
		end)
	end
	connections[1] = targets[1].Changed:Connect(function(prop)
		if not property or prop == property then refresh() end
	end)
	connections[2] = History.OnUndo:Connect(refresh)
	connections[3] = History.OnRedo:Connect(refresh)
	connections[4] = onAudioModelClosing(close)
	return connections
end

local function stopAudioEditor(targets, connections)
	for _, c in connections do c:Disconnect() end
	table.clear(connections)
	finishAudioDrag(targets)
end

local function audioContainer(name, class)
	local gui = game:GetService("GuiService")
	local stale = gui:FindFirstChild(name)
	if stale then stale:Destroy() end
	local container = Instance.new(class or "Folder")
	container.Name, container.Parent = name, gui
	return container
end
