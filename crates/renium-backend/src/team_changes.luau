-- Roblox ends the Team Create session of an editor that it hasn't heard for a minute, and what that one
-- changed since its line was cut never arrives. So this remembers what changed lately, and all of it while
-- nothing comes from Roblox. When the session ends, it packs that for the driver, which joins again and
-- has it put in here. Every object keeps its UniqueId from one session to the next.
if api.test or api.standalone then return end
local Ids = game:GetService("UniqueIdLookupService")
local Collection = game:GetService("CollectionService")

-- Studio ends a silent session after 60 s or a little later, and stops the place at that moment, often
-- before any script hears of it. So this ends it first.
local LIMIT = 55
-- What was changed less than this long before the last word from Roblox may not have arrived either.
local MARGIN = 3
-- `added` and `removed` have the time for each instance, `changed` for each of its properties. There `*`
-- is all of them, and `#` its tags. Nothing tells when voxel terrain changes, so `cells` is the number of
-- its cells when Roblox was heard last.
local latest, earlier, cells

local function fresh()
	return { changed = {}, added = {}, removed = {} }
end

local function forget()
	while true do
		local heard, silence = api.heard()
		if heard < 2 then
			earlier, latest = latest, fresh()
			cells = workspace.Terrain:CountCells()
		elseif silence > LIMIT and handlers._loseTeam then
			handlers._loseTeam()
		end
		task.wait(if heard < 2 then 2 + MARGIN else 1)
	end
end

local function note(list, inst)
	latest[list][inst] = os.clock()
end

local function change(inst, name)
	local names = latest.changed[inst]
	if not names then
		names = {}
		latest.changed[inst] = names
	end
	names[name] = os.clock()
end

handlers._watchTeam = function()
	if latest or not api.watchAttributes() then return end
	-- The line may be silent from the start.
	latest, earlier, cells = fresh(), fresh(), workspace.Terrain:CountCells()
	task.spawn(forget)
	game.ItemChanged:Connect(change)
	game.DescendantAdded:Connect(function(inst)
		-- One that comes back, as an undo brings it, had no `ItemChanged` while it was away.
		if latest.removed[inst] or earlier.removed[inst] then change(inst, "*") end
		note("added", inst)
	end)
	game.DescendantRemoving:Connect(function(inst) note("removed", inst) end)
	local function tagged(inst) change(inst, "#") end
	local heard = {}
	local function hear(tag)
		if heard[tag] then return end
		heard[tag] = true
		Collection:GetInstanceAddedSignal(tag):Connect(tagged)
		Collection:GetInstanceRemovedSignal(tag):Connect(tagged)
	end
	for _, tag in Collection:GetAllTags() do hear(tag) end
	Collection.TagAdded:Connect(function(tag)
		if heard[tag] then return end
		hear(tag)
		for _, inst in Collection:GetTagged(tag) do tagged(inst) end
	end)
end

local function id(inst)
	return Ids:GetOrCreateUniqueId(inst)
end

-- The properties of a class that can be set. Those that hold another instance are apart.
local classes = {}
local function properties(class)
	local found = classes[class]
	if not found then
		found = { values = {}, instances = {} }
		for _, p in handlers._propertyList(class) do
			if not p.Permits.Write or p.Name == "Parent" or p.Name == "CurrentCamera" then continue end
			local kind = if p.Type.EngineType == "RefType" then found.instances else found.values
			kind[p.Name] = true
		end
		classes[class] = found
	end
	return found
end

local function same(a, b)
	return a == b or a ~= a and b ~= b
end

-- A copy of `inst` without its children, and whether it has its properties too. What nobody can create,
-- such as a service, gets a folder with its attributes and tags.
local function shell(inst)
	local made, copy = pcall(Instance.fromExisting, inst)
	if made and copy then return copy, true end
	copy = Instance.new("Folder")
	for name, value in inst:GetAttributes() do copy:SetAttribute(name, value) end
	for _, tag in inst:GetTags() do copy:AddTag(tag) end
	return copy, false
end

-- About `inst`, whose copy goes along if it is new.
local function entry(parent, inst, copy, about)
	local e = Instance.new("ObjectValue")
	e.Name, e.Value = id(inst), copy
	e:SetAttribute("name", inst:GetFullName())
	for name, value in about or {} do e:SetAttribute(name, value) end
	e.Parent = parent
	return e
end

local function pack(silence)
	local heard = os.clock() - silence
	local since = heard - MARGIN
	local package, lists = Instance.new("Folder"), {}
	for _, name in { "new", "place", "set", "refer", "gone" } do
		local list = Instance.new("Folder")
		list.Name, list.Parent = name, package
		lists[name] = list
	end

	local changed, added, removed = {}, {}, {}
	local function names(inst)
		changed[inst] = changed[inst] or {}
		return changed[inst]
	end
	for _, list in { earlier, latest } do
		for inst, times in list.changed do
			for name, at in times do
				if at > since then names(inst)[name] = true end
			end
		end
		for inst, at in list.added do
			if at > since and handlers._saved(inst) then added[inst] = at end
		end
		for inst, at in list.removed do
			if at > since and not inst:IsDescendantOf(game) then removed[inst] = true end
		end
	end
	if api.attributed() then
		for _, inst in game:GetDescendants() do
			local set = api.attributed(inst, silence + MARGIN)
			if set and set ~= "" then names(inst)["@"] = set end
		end
	end

	-- Roblox cannot know one that came after its last word, unless it had only been away.
	local function unknown(inst)
		return added[inst] and added[inst] > heard and not (changed[inst] and changed[inst]["*"])
	end
	local shells = {}
	for inst in added do shells[inst] = shell(inst) end
	local function place(inst)
		entry(entry(lists.place, inst, shells[inst]), inst.Parent, shells[inst.Parent])
	end
	for inst, copy in shells do
		local parent = inst.Parent
		copy.Parent = shells[parent] or lists.new
		if not unknown(inst) or not unknown(parent) then place(inst) end
	end

	local function refer(inst, name)
		local read, other = pcall(function() return inst[name] end)
		if not read or other == nil and shells[inst] then return end
		local e = entry(lists.refer, inst, shells[inst], { property = name })
		if other then entry(e, other, shells[other]) end
	end
	for inst in shells do
		for name in properties(inst.ClassName).instances do refer(inst, name) end
	end

	for inst, names in changed do
		if unknown(inst) or not inst:IsDescendantOf(game) or not handlers._saved(inst) then continue end
		if names.Parent and not added[inst] then place(inst) end
		local known, set = properties(inst.ClassName), {}
		local copy, whole = shell(inst)
		for name in if names["*"] then known.values else names do
			if known.instances[name] then
				if not added[inst] then refer(inst, name) end
			elseif known.values[name] then
				-- The copy has what a file would have. That goes by names of its own, such as `shape`.
				local read, saved = pcall(function() return if whole then same(copy[name], inst[name]) else handlers._saved(inst, name) end)
				if read and saved then table.insert(set, name) end
			end
		end
		local attributes = if names["*"] then "*" else names["@"]
		local tags = names["*"] or names["#"]
		local mesh = (names["*"] or names.MeshSize or names.MeshId) and inst:IsA("TriangleMeshPart") or nil
		if #set == 0 and not attributes and not tags and not mesh then continue end
		table.sort(set)
		local e = entry(lists.set, inst, shells[inst], {
			properties = table.concat(set, ","), attributes = attributes, tags = tags, mesh = mesh,
		})
		copy.Parent = e
		if whole then continue end
		local values = Instance.new("Folder")
		values.Parent = e
		-- A value that no attribute can hold is missed when it is put in.
		for _, name in set do pcall(values.SetAttribute, values, name, inst[name]) end
	end
	-- What is inside one goes with it.
	for inst in removed do
		if not removed[inst.Parent] then entry(lists.gone, inst) end
	end

	local now = workspace.Terrain:CountCells()
	if now ~= cells then package:SetAttribute("cells", now) end
	local any = now ~= cells
	for name, list in lists do any = any or name ~= "new" and #list:GetChildren() > 0 end
	return if any then game:GetService("StudioAssetService"):SerializeInstances({ package }) else ""
end

-- For the end of a session. One that Roblox or another editor ended had no silence before it.
handlers._packTeam = function()
	local silence = api.heard()
	if not latest or silence < 15 then return end
	local packed, bytes = pcall(pack, silence)
	api.keepChanges(if packed then bytes else "!" .. tostring(bytes))
end

local function real(key)
	return Ids:GetInstanceByRfc4122String(key)
end

-- What `e` says of `inst`. Returns the names of what did not take it.
local function set(inst, e)
	local missing = {}
	local copy, values = table.unpack(e:GetChildren())
	values = if values then values:GetAttributes() else copy
	local names = e:GetAttribute("properties")
	names = if names == "" then {} else string.split(names, ",")
	local method = if inst:IsA("MeshPart") then "ApplyMesh" else "SubstituteGeometry"
	local shaped = not e:GetAttribute("mesh") or pcall(function() inst[method](inst, copy) end)
	-- One can change another, as `BrickColor` does `Color`. The second round finds that.
	for round = 1, 2 do
		table.clear(missing)
		for _, name in names do
			local done, equal = pcall(function()
				local value = values[name]
				if not same(inst[name], value) then inst[name] = value end
				return same(inst[name], value)
			end)
			if not (done and equal) then table.insert(missing, name) end
		end
	end
	if not shaped then table.insert(missing, "MeshSize") end
	local attributes = e:GetAttribute("attributes")
	if attributes == "*" then
		for name in inst:GetAttributes() do
			if copy:GetAttribute(name) == nil then inst:SetAttribute(name, nil) end
		end
		for name, value in copy:GetAttributes() do inst:SetAttribute(name, value) end
	elseif attributes then
		for _, name in string.split(attributes, "\n") do inst:SetAttribute(name, copy:GetAttribute(name)) end
	end
	if e:GetAttribute("tags") then
		for _, tag in inst:GetTags() do
			if not copy:HasTag(tag) then inst:RemoveTag(tag) end
		end
		for _, tag in copy:GetTags() do inst:AddTag(tag) end
	end
	return missing
end

-- Puts in what `pack` packed. A fault names what could not be.
serve("putBack", function(request, _, raw)
	if string.sub(raw, 1, 1) == "!" then
		return reply(request, { Fault = `all of it, which could not be kept ({string.sub(raw, 2)})` }, true)
	end
	local package = game:GetService("SerializationService"):DeserializeInstancesAsync(buffer.fromstring(raw))[1]
	local missing = {}
	local function miss(e, what)
		table.insert(missing, e:GetAttribute("name") .. (if what then "." .. what else ""))
	end
	local recording = History:TryBeginRecording("Changes without a connection")

	-- What Roblox has already stands for its copy.
	local here = {}
	for _, e in package.place:GetChildren() do
		local inst, copy = real(e.Name), e.Value
		if inst and copy then
			here[copy], copy.Parent = inst, nil
		end
	end
	local function find(e)
		return real(e.Name) or here[e.Value] or e.Value
	end
	local todo = {}
	for _, new in { true, false } do
		for _, e in package.place:GetChildren() do
			local inst = find(e)
			-- An old object can go into a new one, so these come first.
			if (inst == e.Value) ~= new or not inst then continue end
			local parent = find(e:GetChildren()[1])
			if parent then table.insert(todo, { e = e, inst = inst, parent = parent }) else miss(e) end
		end
	end
	-- An object can go into one that is still inside it.
	for round = 1, 3 do
		local left = {}
		for _, job in todo do
			if not pcall(function() job.inst.Parent = job.parent end) then table.insert(left, job) end
		end
		todo = left
	end
	for _, job in todo do miss(job.e, "Parent") end

	for _, e in package.set:GetChildren() do
		local inst = find(e)
		if not inst then
			-- Somebody else has removed it.
			miss(e)
			continue
		end
		for _, name in set(inst, e) do miss(e, name) end
	end
	for _, e in package.refer:GetChildren() do
		local inst, name, other = find(e), e:GetAttribute("property"), e:GetChildren()[1]
		other = if other then find(other) else nil
		local done = (other or #e:GetChildren() == 0) and pcall(function()
			if inst[name] ~= other then inst[name] = other end
			assert(inst[name] == other)
		end)
		if not done then miss(e, name) end
	end
	for _, e in package.gone:GetChildren() do
		local inst = real(e.Name)
		if inst and not pcall(function() inst.Parent = nil end) then miss(e) end
	end
	local cells = package:GetAttribute("cells")
	if cells and workspace.Terrain:CountCells() ~= cells then table.insert(missing, "voxel terrain") end
	if recording then History:FinishRecording(recording, Enum.FinishRecordingOperation.Commit) end
	if #missing == 0 then return reply(request, nil, true) end
	local more = if #missing > 20 then ` and {#missing - 20} more` else ""
	reply(request, { Fault = table.concat(missing, ", ", 1, math.min(#missing, 20)) .. more }, true)
end)
