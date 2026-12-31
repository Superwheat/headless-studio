-- Team Create's RCC command reports children absent from the local DataModel.
-- Keep its UniqueIds on this side of the bridge. Only real objects enter api.objs.
local function start(player, replica)
	local lookup = game:GetService("UniqueIdLookupService")
	local remote = game:GetService("RemoteCommandService"):ExecuteCommand(api.explorerRemote())
	local live, tracked, ghosts, keys = {}, setmetatable({}, { __mode = "k" }), {}, {}
	local function remove(key)
		local id = ghosts[key]
		if id then
			ghosts[key], keys[id] = nil, nil
			event(H:JSONEncode({ ExplorerDecoration = { RemoveGhost = id } }))
		end
	end
	local function show(key, parent, class, name)
		local child = live[key]
		if not parent or (child and child:IsDescendantOf(game)) then return end
		local id = ghosts[key] or idOf()
		ghosts[key], keys[id] = id, key
		event(H:JSONEncode({ ExplorerDecoration = { Ghost = {
			id = id, parent = parent, class = class, name = name,
		} } }))
	end
	local updates = remote.ReceivedUpdate:Connect(function(kind, data)
		if kind == "childAdded" then
			local parent = live[data.parentId]
			show(data.id, if parent then idOf(parent) else ghosts[data.parentId], data.className, data.name)
		elseif kind == "childRemoved" then
			remove(data.id)
		end
	end)
	local function pin(key, depth, pinned)
		local id = ghosts[key] or (live[key] and idOf(live[key]))
		if id then
			event(H:JSONEncode({ ExplorerDecoration = { StreamPin = { id = id, depth = depth, pinned = pinned } } }))
		end
	end
	local pinned = player.InstancePinned:Connect(function(key, depth) pin(key, depth, true) end)
	local unpinned = player.InstanceUnpinned:Connect(function(key, depth) pin(key, depth, false) end)
	replica.Destroying:Once(function()
		handlers._trackExplorer, handlers.streamExplorer = nil, nil
		updates:Disconnect()
		pinned:Disconnect()
		unpinned:Disconnect()
		for _, links in tracked do
			links[1]:Disconnect()
			links[2]:Disconnect()
		end
		for key in ghosts do remove(key) end
		remote:Stop()
	end)
	serve("streamExplorer", function(request, id)
		if keys[id] then player:PinStreamingForInstanceByUniqueId(keys[id], -1) end
		send(request, "null", false)
	end)
	local function added(child)
		if child:IsA("Camera") then return end
		local key = lookup:GetOrCreateUniqueId(child)
		live[key] = child
		remove(key)
	end
	return function(parent)
		if tracked[parent] or not replica.Parent then return end
		live[lookup:GetOrCreateUniqueId(parent)] = parent
		local removed = parent.ChildRemoved:Connect(function(child)
			if child:IsA("Camera") then return end
			local key = lookup:GetOrCreateUniqueId(child)
			if live[key] == child and not child:IsDescendantOf(game) then
				live[key] = nil
				if replica:IsStreamedOut(child) then show(key, idOf(parent), child.ClassName, child.Name) end
			end
		end)
		tracked[parent] = { parent.ChildAdded:Connect(added), removed }
		for _, child in parent:GetChildren() do added(child) end
		remote:SendUpdate("startTrackingInstance", parent)
	end
end

-- Set up on the first expansion, after the document has joined its session.
function handlers._trackExplorer(parent)
	handlers._trackExplorer = nil
	local network = game:FindService("NetworkClient")
	if not network or not Run:IsEdit() then return end
	local player = game:GetService("Players").LocalPlayer
	if not player then return end
	for _, replica in network:GetChildren() do
		if replica:IsA("ClientReplicator") and replica:GetPlayer() == player then
			local ok, track = pcall(start, player, replica)
			if not ok then
				api.trace("Explorer stream: " .. tostring(track))
				return
			end
			handlers._trackExplorer = function(instance) task.defer(track, instance) end
			task.defer(track, parent)
			return
		end
	end
end
