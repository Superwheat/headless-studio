-- NestedPackagePublisher / PublishFrame. Instances stay in the document VM.
local snapshot, active

local function allowed()
	if api.test then return false end
	local ok, internal = pcall(Studio.HasInternalPermission, Studio)
	if not ok or not internal then return false end
	pcall(game.DefineFastFlag, game, "NestedPackagePublisherPlugin", false)
	return game:GetFastFlag("NestedPackagePublisherPlugin")
end

local function link(item)
	return item and item:FindFirstChildOfClass("PackageLink")
end

local function readable(item)
	return item.Name
end

-- Stop at a matching package during scoped updates, but retain every
-- occurrence of a package during the initial parent relationship scan.
local function walk(item, parent, visit)
	if not pcall(readable, item) then return end
	local package = link(item)
	if package then
		if visit(item, package, parent) then return end
		parent = package.PackageId
	end
	for _, child in item:GetChildren() do walk(child, parent, visit) end
end

local function scan(ui, selection, request)
	local items = selection:Get()
	local selected = #items == 1 and items[1]
	local root = link(selected)
	snapshot = nil
	if not root or root.Status == "Up To Date" then return {} end
	local instances, parents = {}, {}
	walk(game, nil, function(item, package, parent)
		local id = package.PackageId
		instances[id] = instances[id] or item
		parents[id] = parents[id] or {}
		if parent then parents[id][parent] = true end
	end)
	local id = root.PackageId
	instances[id] = selected
	local state = { token = request, selected = selected, root = id, instances = {}, versions = {}, names = {} }
	snapshot = state
	local nodes = {}
	local function describe(key)
		if nodes[key] then return end
		local info = ui:GetPackageInfo(key:match("%d+"))
		if state ~= snapshot then return end
		state.instances[key], state.names[key] = instances[key], info.PackageAssetName
		state.versions[key] = info.LatestVersionNumber
		local node = {
			name = info.PackageAssetName, editable = info.PermissionLevel.Value >= Enum.PackagePermission.Edit.Value,
			parents = {},
		}
		nodes[key] = node
		for parent in parents[key] do
			if state ~= snapshot then break end
			table.insert(node.parents, parent)
			describe(parent)
		end
	end
	describe(id)
	if state ~= snapshot then return {} end
	return { root = id, nodes = nodes, token = request }
end

local function setVersion(ui, item, version)
	if not link(item) or type(version) ~= "number" then return end
	local ok, new = pcall(ui.SetPackageVersion, ui, item, version)
	if ok and new then return new end
	warn(new)
end

local function cancel(state)
	state.cancelled = true
	for event in state.waiting do event:Fire(false) end
end

-- A sibling may fail while this worker waits for the engine's status event.
-- Release the worker before disposing of the temporary package hierarchy.
local function waitStatus(state, package)
	if not package.Parent then cancel(state) end
	if state.cancelled then return false end
	local event = Instance.new("BindableEvent")
	state.waiting[event] = true
	local changed = package:GetPropertyChangedSignal("Status"):Connect(function() event:Fire(true) end)
	local removed = package.Destroying:Connect(function() cancel(state) end)
	local ok = event.Event:Wait()
	state.waiting[event] = nil
	changed:Disconnect()
	removed:Disconnect()
	event:Destroy()
	return ok and not state.cancelled
end

local function publishOne(ui, state, id, result)
	local previous
	local function status(value, cancel)
		if value == previous and (cancel == nil or cancel == state.canCancel) then return end
		if cancel ~= nil then state.canCancel = cancel end
		previous = value
		result({ id = id, status = value, cancel = cancel })
	end
	local function log(message)
		warn((message .. " {%s, %s}"):format(state.names[id], id))
	end
	local function retry(failures)
		log("Failed to publish package. Retrying...")
		task.wait(2 ^ math.min(failures, 2))
	end
	local function update(item, version, scoped)
		local failures = 0
		while not state.cancelled do
			local new = setVersion(ui, item, version)
			if new then return new end
			if not link(item) or type(version) ~= "number" then return cancel(state) end
			status(previous, failures >= 3)
			if scoped then task.wait(0.5) else retry(failures) end
			failures += 1
		end
	end
	status(nil, false)
	local item = state.instances[id]
	if not item then
		warn("There was an issue getting the latest version of a package. Ending process.")
		cancel(state)
		return
	end
	local copy = item:Clone()
	copy.Parent = state.temp
	if item ~= state.selected then
		copy = update(copy, state.versions[id], false)
		if not copy then return end
		local changed = {}
		walk(copy, nil, function(child, package)
			local key = package.PackageId
			if state.changes[key] and package.VersionNumber == state.versions[key] then
				table.insert(changed, child)
				return true
			end
		end)
		if #changed == 0 then
			log("Package skipped due to no changes detected.")
			copy:Destroy()
			return status(5)
		end
		status(2)
		for _, child in changed do
			if not update(child, state.changes[link(child).PackageId], true) then return end
		end
	end
	local observer = copy:Clone()
	observer.Archivable = false
	observer.Parent = state.temp
	local original, other = link(copy), link(observer)
	if original.Status == "Up To Date" and not waitStatus(state, original) then return end
	local failures = 0
	while not state.cancelled do
		status(1)
		local ok, err = pcall(ui.PublishPackage, ui, copy, false)
		if ok then
			log("Package published!")
			if not other.Status:find("New Version Available") and not waitStatus(state, other) then break end
			state.changes[id] = link(copy).VersionNumber
			status(4)
			break
		end
		warn(err)
		status(3, failures >= 3)
		retry(failures)
		failures += 1
	end
	copy:Destroy()
	observer:Destroy()
end

local function publish(ui, selection, state, levels, result)
	local unthrottled = game:GetFastFlag("TurnOffNPPThrottling")
	local period = game:GetFastInt("PackageUploadThrottleTimeMin", 2) * 60
	local limit = game:GetFastInt("PackageUploadThrottleAllowedPackages", 180)
	local start, sent, running = os.clock(), 0, 0
	local done = Instance.new("BindableEvent")
	for _, level in levels do
		for _, id in level do
			if state.cancelled then break end
			if unthrottled then
				if sent >= limit then
					if os.clock() < start + period then task.wait(start + period - os.clock() + 5) end
					start, sent = os.clock(), 0
				end
			else
				if running >= 5 then done.Event:Wait() end
				local delay = start + (sent + 1) * 2 - os.clock()
				if delay > 0 then task.wait(delay) end
			end
			if state.cancelled then break end
			running += 1
			sent += 1
			task.spawn(function()
				local ok, err = pcall(publishOne, ui, state, id, result)
				if not ok then
					cancel(state)
					warn(err)
				end
				running -= 1
				done:Fire()
			end)
		end
		while running > 0 do done.Event:Wait() end
		if state.cancelled then break end
	end
	done:Destroy()
	if state.cancelled then return warn("Hierarchal Publish Operation cancelled.") end
	local item = state.selected
	local reselect = table.find(selection:Get(), item)
	while item.Parent do
		local parent = item.Parent
		while parent and not link(parent) do parent = parent.Parent end
		if not parent or not link(parent).Status:find("New Version Available") then break end
		item = parent
	end
	local new = setVersion(ui, item, 0)
	if new and reselect then selection:Add({ new }) end
	warn("Hierarchical Publish Operation completed!")
end

function handlers._nestedPackage(request, a, result)
	if a.action == "check" then return result({ allowed = allowed() }) end
	if a.action == "close" then snapshot = nil return send(request, "null", false) end
	if a.action == "cancel" then
		if active and active.token == a.token then cancel(active) end
		return send(request, "null", false)
	end
	if not allowed() then return result({ allowed = false }) end
	local ui = game:GetService("PackageUIService")
	local selection = game:GetService("Selection")
	if a.action == "scan" then return result(scan(ui, selection, request)) end
	local state = snapshot
	local items = selection:Get()
	local root = #items == 1 and link(items[1])
	if active or not state or state.token ~= a.token or items[1] ~= state.selected
		or not root or root.PackageId ~= state.root or root.Status == "Up To Date" then
		return result({ finished = true })
	end
	snapshot = nil
	active = state
	state.canCancel = false
	state.changes = {}
	state.waiting = {}
	state.temp = Instance.new("Folder")
	state.temp.Name = "NPP_Cloned_Instances"
	state.temp.Archivable = false
	state.temp.Parent = game:GetService("ServerStorage")
	local ok, err = pcall(publish, ui, selection, state, a.levels, function(data)
		event(H:JSONEncode({ AssetImported = H:JSONEncode(data) }), request)
	end)
	state.temp:Destroy()
	active = nil
	if not ok then error(err) end
	result({ finished = true })
end
