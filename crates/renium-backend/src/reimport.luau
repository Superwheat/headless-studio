-- ReimportPlugin. Only the editing VM owns the source sessions and instance references.
local configKey, attribute = "CIN:ReimportConfigs", "RBX_ReimportId"
local function configId(target)
	local id = target:GetAttribute(attribute)
	return if type(id) == "string" and id ~= "" then id else nil
end
local function configs()
	local raw = plugin:GetSetting(configKey)
	return if raw and raw ~= "" then H:JSONDecode(raw) else {}
end

local function flag(name)
	pcall(game.DefineFastFlag, game, name, false)
	local ok, value = pcall(game.GetFastFlag, game, name)
	return ok and value
end
local enabled = flag("EnableReimport")
local canWatch = enabled and flag("ReimportFileWatcher") and not api.test
local watched, paths, progressByTarget = {}, {}, {}
local function normalize(path)
	return (path:gsub("\\", "/"))
end
local function status(target, value)
	progressByTarget[target] = value
	event(H:JSONEncode({ ExplorerDecoration = { Reimport = {
		id = idOf(target), status = if value then { Progress = value } elseif watched[target] then "Watched" else nil,
	} } }))
end
function handlers._reimportStatus(target)
	return watched[target] ~= nil, progressByTarget[target]
end

-- Lib/FileWatch shares each engine watch between all instances using a path.
local function addWatch(target, path)
	if not paths[path] then
		game:GetService("AssetImportService"):StartSingleFileWatch(path)
		paths[path] = {}
	end
	paths[path][target] = true
	watched[target] = watched[target] or {}
	watched[target][path] = true
end
local function stopWatch(target)
	if not watched[target] then return end
	for path in watched[target] do
		paths[path][target] = nil
		if not next(paths[path]) then
			paths[path] = nil
			game:GetService("AssetImportService"):StopSingleFileWatch(path)
		end
	end
	watched[target] = nil
	status(target, nil)
end
local function changed(target)
	if target:IsDescendantOf(game) and Run:IsEdit() then
		if not progressByTarget[target] then status(target, 0) end
		event(H:JSONEncode({ AutoReimport = idOf(target) }))
	end
end
local listening = false
local function startWatch(target, path)
	if not listening then
		local service = game:GetService("AssetImportService")
		service.SingleFileChanged:Connect(function(file)
			for instance in paths[normalize(file)] or {} do changed(instance) end
		end)
		plugin.Unloading:Connect(function()
			for file in paths do service:StopSingleFileWatch(file) end
			table.clear(paths)
			table.clear(watched)
		end)
		listening = true
	end
	addWatch(target, normalize(path))
	status(target, nil)
	changed(target)
end

function handlers._saveReimport(target, config, id)
	local all = configs()
	local key = id or H:GenerateGUID(false)
	local previous = all[key]
	all[key] = config
	plugin:SetSetting(configKey, H:JSONEncode(all))
	if not id then target:SetAttribute(attribute, key) end
	if previous and previous.filepath and normalize(previous.filepath) ~= normalize(config.filepath) then
		for instance in table.clone(watched) do
			if configId(instance) == key then
				stopWatch(instance)
				startWatch(instance, config.filepath)
			end
		end
		return watched[target] ~= nil
	end
end

local function relativeRoot(part)
	if not part:IsA("MeshPart") then return end
	local parent = part.Parent
	while parent do
		if parent:IsA("Model") and parent:GetAttribute(attribute) ~= nil then return parent end
		parent = parent.Parent
	end
end

function handlers._reimportActions(requested, list)
	if not enabled or not Run:IsEdit() or not requested["Reimport/Configure"] then return end
	local selection = game:GetService("Selection"):Get()
	if #selection ~= 1 then return end
	local target = selection[1]
	local function add(name, checked)
		local id = "Reimport/" .. name
		table.insert(list, { action = id, enabled = true, checked = checked == true, shortcut = "", text = "" })
	end
	if target.ClassName == "Model" or target:IsA("SurfaceAppearance") or target:IsA("Decal") then
		add("Configure")
		add("DoReimport")
	end
	if relativeRoot(target) then add("DoReimportRelativeToThis") end
	local id = configId(target)
	if id then
		add("ClearReimportConfig")
		local config = canWatch and configs()[id]
		if config and config.filepath then add("WatchInstanceFile", watched[target] ~= nil) end
	end
end

-- TreeMerge.instanceListToMap is last-wins. Preserve hand-authored children on removal.
local function children(parent)
	local byName = {}
	for _, child in parent:GetChildren() do
		if byName[child.Name] then
			warn(`Duplicate instance name '{child.Name}' found under parent '{parent:GetFullName()}'. This may cause reimport to behave unexpectedly.`)
		end
		byName[child.Name] = child
	end
	return byName
end

local function matchMesh(part, incoming)
	part.Size = incoming.Size
	part.CFrame = incoming.CFrame
	part.PivotOffset = incoming.PivotOffset
	local texture = part.TextureContent
	if part.MeshContent ~= incoming.MeshContent then
		local collision, render = part.CollisionFidelity, part.RenderFidelity
		part:ApplyMesh(incoming)
		if part.CollisionFidelity ~= collision then part.CollisionFidelity = collision end
		if part.RenderFidelity ~= render then part.RenderFidelity = render end
	end
	if not incoming.TextureContent.Uri and texture.Uri then
		part.TextureContent = texture
	elseif part.TextureContent.Uri ~= incoming.TextureContent.Uri then
		part.TextureContent = incoming.TextureContent
	end
end

local function applyTree(target, incoming, anchor)
	assert(target.ClassName == "Model" and incoming.ClassName == "Model", `applyTree expects both target and incoming roots to be Models, got {target.ClassName} and {incoming.ClassName}`)
	local originalParent = target.Parent
	incoming.Parent = nil
	incoming:ScaleTo(target:GetScale())
	if anchor then
		assert(anchor:IsA("MeshPart"), `Relative target instance must be a MeshPart, got {anchor.ClassName}`)
		local function find(part)
			if part == target then return incoming end
			if not part.Parent or children(part.Parent)[part.Name] ~= part then return end
			local parent = find(part.Parent)
			return parent and children(parent)[part.Name]
		end
		local other = assert(find(anchor), `No match for relative target instance {anchor.Name} found in incoming tree`)
		assert(other:IsA("MeshPart"), `relative Target instance must be a MeshPart, matching instance in incoming tree has class: {other.ClassName}`)
		incoming:PivotTo(incoming:GetPivot() * (anchor:GetPivot() * other:GetPivot():Inverse()))
	else
		incoming:PivotTo(target:GetPivot())
	end
	local fullNames
	local function merge(parent, source)
		local old = children(parent)
		for name, nextChild in children(source) do
			local child = old[name]
			old[name] = nil
			if not child then
				nextChild.Parent = parent
				continue
			end
			if not child:IsA(nextChild.ClassName) then
				child.Parent = nil
				nextChild.Parent = parent
			elseif nextChild:IsA("MeshPart") then
				matchMesh(child, nextChild)
			elseif nextChild:IsA("SurfaceAppearance") then
				for _, field in { "ColorMapContent", "NormalMapContent", "MetalnessMapContent", "RoughnessMapContent" } do
					if child[field] ~= nextChild[field] then child[field] = nextChild[field] end
				end
			elseif nextChild:IsA("Bone") then
				child.CFrame = nextChild.CFrame
				child.Transform = nextChild.Transform
			elseif nextChild:IsA("Motor6D") then
				child.C0 = nextChild.C0
				child.C1 = nextChild.C1
				for _, field in { "Part0", "Part1" } do
					local part = nextChild[field]
					if not part then
						child[field] = nil
					elseif not child[field] or child[field]:GetFullName() ~= part:GetFullName() then
						if not fullNames then
							fullNames = {}
							for _, item in target:GetDescendants() do fullNames[item:GetFullName()] = item end
						end
						local match = fullNames[part:GetFullName()]
						if match and match:IsA("BasePart") then child[field] = match end
					end
				end
			elseif nextChild.ClassName == "WrapTarget" then
				local replacement = nextChild:Clone()
				replacement:ClearAllChildren()
				replacement.Parent = parent
				for _, item in child:GetChildren() do item.Parent = replacement end
				child.Parent = nil
			end
			-- matchChildren continues on the original pair after handleMatch.
			merge(child, nextChild)
		end
		for _, child in old do
			if child.ClassName == "Bone" or child.ClassName == "WrapTarget" then child.Parent = nil end
		end
	end
	merge(target, incoming)
	target.WorldPivot = incoming.WorldPivot
	target.Parent = originalParent
end

local versionModels = flag("ReimportVersionedModels")
local versionImages = flag("ReimportVersionedImageUpload")
local publishDrafts = flag("ReimportPublishDraftAssets")
local decalEmissive = flag("ReimportDecalEmissiveMask")
local mapFields = { Color = "ColorMapContent", Normal = "NormalMapContent", Metal = "MetalnessMapContent",
	Rough = "RoughnessMapContent", Emissive = "EmissiveMaskContent" }
local versionFields = { Color = "DiffuseVersionedAssetId", Normal = "NormalVersionedAssetId",
	Metal = "MetalnessVersionedAssetId", Rough = "RoughnessVersionedAssetId", Emissive = "EmissiveVersionedAssetId" }

-- Only reuse an asset when Develop/V1/Assets confirms the intended creator.
local function assignVersions(items, creator)
	local domain = game:GetService("ContentProvider").BaseUrl:match("://[^.]+%.([^/]+)")
	local creators = {}
	for _, batch in api.importSources(items) do
		local ok, data = pcall(get, "https://develop." .. domain .. "/v1/assets?assetIds=" .. batch)
		assert(ok, "Reimport failed to fetch asset creator ids")
		for _, asset in data.data do
			if asset.creator then creators[asset.id] = asset.creator.targetId end
		end
	end
	for _, item in items do
		if item.assetId and creators[item.assetId] == creator then
			item.node[item.property] = item.assetId
		end
	end
end

local function injectVersions(session, root, target, creator)
	local tree = assert(session:GetPlaceholderInstanceTree(), "Reimport failed to construct model")
	local nodes, items = { [root.Id] = root }, {}
	for _, node in root:GetDescendants() do nodes[node.Id] = node end
	local function add(node, property, content)
		table.insert(items, { node = node, property = property, uri = content.Uri })
	end
	local function visit(old, incoming)
		local node = nodes[incoming:GetAttribute("importNodeId")]
		if node and old:IsA("MeshPart") and incoming:IsA("MeshPart") and node:IsA("MeshImportData") then
			add(node, "VersionedAssetId", old.MeshContent)
			local material = node:FindFirstChildOfClass("MaterialImportData")
			if material and material.IsPbr == false then
				add(material, "DiffuseVersionedAssetId", old.TextureContent)
			end
		elseif node and old:IsA("SurfaceAppearance") and incoming:IsA("SurfaceAppearance") and node:IsA("MaterialImportData") then
			for kind, field in mapFields do add(node, versionFields[kind], old[field]) end
		end
		local existing = children(old)
		for name, child in children(incoming) do
			if existing[name] then visit(existing[name], child) end
		end
	end
	visit(target, tree)
	assignVersions(items, creator)
end

local locks = {}
local function acquire(path, creator)
	if not canWatch then return function() end end
	local key = (creator or 0) .. ":" .. normalize(path)
	local queue = locks[key]
	if queue then
		table.insert(queue, coroutine.running())
		coroutine.yield()
	else
		queue = {}
		locks[key] = queue
	end
	return function()
		if #queue > 0 then task.defer(table.remove(queue, 1)) else locks[key] = nil end
	end
end

local function uploadModel(service, config, progress, _, target)
	local session = assert(service:StartSessionWithPathAsync(config.filepath), "Failed to start import session")
	session.UploadSource = "Reimport"
	local root = assert(session:GetImportTree(), "Import tree is nil")
	progress(0.1)
	root.AddModelToInventory = false
	if config.creatorId then root.PreferredUploadId = config.creatorId end
	local preset = config.preset and service:GetPreset(config.preset)
	if preset then session:ApplyPreset(preset) end
	if root.MergeMeshes then
		session:Cancel()
		error("Reimport does not support merged meshes. Please select a different import preset.", 0)
	end
	if versionModels then injectVersions(session, root, target, config.creatorId or Studio:GetUserId()) end
	local thread = coroutine.running()
	local complete = session.UploadComplete:Once(function(upload) task.defer(thread, upload) end)
	local changed = session.UploadProgress:Connect(function(value) progress(0.2 + 0.6 * value) end)
	local release = acquire(config.filepath, config.creatorId)
	local ok, err = pcall(session.Upload, session)
	if ok then progress(0.2) end
	local upload = if ok then coroutine.yield() else nil
	release()
	changed:Disconnect()
	complete:Disconnect()
	assert(ok, err)
	if not upload.Succeeded then error(H:JSONEncode(upload.ErrorMessages), 0) end
	local incoming = assert(upload.Instance, "No instance returned from upload")
	if publishDrafts then
		assert(handlers._publishImport(upload), "Some assets could not be published or shared with the experience")
	end
	return incoming
end

local function uploadImage(service, path, params, existing)
	local release = acquire(path, params.creatorId)
	local ok, asset, err = pcall(function()
		if versionImages or game:GetEngineFeature("NewUploadApiParity") then
			return service:UploadVersionedAssetFromPathAsync(path, params, existing or 0)
		end
		local id, reason = service:UploadAssetFromPathAsync(path, params)
		return { assetId = id, versionNumber = 1 }, reason
	end)
	release()
	if not ok then return nil, tostring(asset) end
	return asset, err
end

local function uploadMaps(service, config, progress, maps, target)
	local params = {
		assetName = "Image", targetType = Enum.AssetType.Image,
		creatorId = config.creatorId or Studio:GetUserId(),
		creatorType = if config.creatorType == "group" then Enum.AssetCreatorType.Group else Enum.AssetCreatorType.User,
	}
	local uploaded, errors, count, done = {}, {}, 0, 0
	for _ in maps do count += 1 end
	progress(0.1)
	local existing, assets = {}, {}
	if versionImages then
		local items = {}
		for kind in maps do
			if kind ~= "Emissive" or decalEmissive or target:IsA("SurfaceAppearance") then
				table.insert(items, { node = existing, property = kind, uri = target[mapFields[kind]].Uri })
			end
		end
		assignVersions(items, params.creatorId)
	end
	local results, thread, waiting = {}, coroutine.running(), false
	for kind, path in maps do
		task.spawn(function()
			local asset, err = uploadImage(service, path, params, existing[kind])
			if asset and asset.assetId and not publishDrafts then
				pcall(function() plugin:GetPluginComponent("AssetAccessController"):ShareAccessToAssetsAsync({ asset.assetId }) end)
			end
			results[kind] = { asset = asset, err = err }
			done += 1
			progress(0.1 + 0.8 * done / count)
			if waiting and done == count then task.spawn(thread) end
		end)
	end
	if done < count then
		waiting = true
		coroutine.yield()
	end
	for kind, response in results do
		local asset, err = response.asset, response.err
		if asset and asset.assetId then
			local uri = "rbxassetid://" .. asset.assetId
			if versionImages then uri ..= "&version=" .. asset.versionNumber end
			uploaded[kind] = Content.fromUri(uri)
			if publishDrafts then
				table.insert(assets, {
					AssetId = asset.assetId, VersionNumber = asset.versionNumber,
					CreatorType = asset.creatorType, CreatorId = asset.creatorId, IsPublished = asset.isPublished,
				})
			end
		else
			table.insert(errors, `Failed to upload map '{kind}': {err}`)
		end
	end
	if not next(uploaded) then error(table.concat(errors, "\n"), 0) end
	for _, message in errors do warn(message) end
	if publishDrafts then
		assert(handlers._publishImport({ UploadedAssets = assets }), "Some reimported assets could not be published or shared with the experience")
	end
	return uploaded
end

function handlers._reimport(request, a, result)
	assert(enabled and Run:IsEdit())
	local target = assert(objs[a.id], "no instance selected")
	local anchor = a.anchor and objs[a.anchor]
	if a.action == "DoReimportRelativeToThis" then
		anchor = target
		target = assert(relativeRoot(anchor), "No valid reimport root found in target instance ancestry")
	end
	local id = configId(target)
	if a.action == "ClearReimportConfig" then
		stopWatch(target)
		target:SetAttribute(attribute, nil)
		return result({})
	end
	local service = game:GetService("AssetImportService")
	local model = target.ClassName == "Model"
	assert(model or target:IsA("Decal") or target:IsA("SurfaceAppearance"), `Instance class not supported for reimport: '{target.ClassName}'`)
	if a.action == "Pick" then
		local file = if model then service:PickMeshFileWithPrompt() else service:PickImageFileWithPrompt()
		return result({ picked = file or "" })
	end
	local config = a.config or (id and configs()[id])
	if a.action == "WatchInstanceFile" then
		assert(canWatch and config and config.filepath, "No reimport config with filepath found for selected instance")
		if watched[target] then stopWatch(target) else startWatch(target, config.filepath) end
		return result({})
	end
	if (a.auto and not watched[target]) or ((a.auto or a.action == "Run") and
		(not config or not target:IsDescendantOf(game) or (a.anchor and (not anchor or relativeRoot(anchor) ~= target)))) then
		status(target, nil)
		return result({})
	end
	if a.action == "Configure" or not config then
		local presets, groups = { "Studio Default" }, {}
		for name in service:GetAllPresets() do table.insert(presets, name) end
		local ok, data = pcall(get, "https://apis.roblox.com/creator-home-api/v1/groups?surface=StudioAssetManager")
		if ok then
			for _, group in data.groups do
				local creator = tonumber(group.id)
				table.insert(groups, { id = creator, name = group.name })
				if not config and creator == game.CreatorId then config = { creatorId = creator } end
			end
		end
		return result({ id = idOf(target), model = model, presets = presets, groups = groups,
			filepath = config and config.filepath, preset = config and config.preset, creator = config and config.creatorId })
	end
	assert(type(config.filepath) == "string" and config.filepath ~= "", "No reimport config found for selection")
	if canWatch and (a.action == "DoReimport" or a.action == "DoReimportRelativeToThis") then
		if not progressByTarget[target] then status(target, 0) end
		return result({ schedule = idOf(target), anchor = if anchor then a.id else nil })
	end
	if a.config then
		local scheduled = handlers._saveReimport(target, config, id)
		if scheduled or a.action == "Save" then return result({}) end
	end
	if not model and not a.maps then
		local ok, files = pcall(service.GetFilesInDirAsync, service, config.filepath)
		if not ok then
			status(target, nil)
			return result({ id = idOf(target), error = tostring(files) })
		end
		return result({ filepath = config.filepath, files = files, auto = a.auto })
	end
	if watched[target] and a.maps then
		for _, path in a.maps do addWatch(target, normalize(path)) end
	end
	local function progress(value)
		status(target, value)
	end
	progress(0)
	local ok, incoming = pcall(if model then uploadModel else uploadMaps, service, config, progress, a.maps, target)
	progress(nil)
	if not ok then return result({ id = idOf(target), error = tostring(incoming) }) end
	record(request, "Reimport apply instance", function()
		if model then
			applyTree(target, incoming, anchor)
		else
			for kind, content in incoming do
				if kind ~= "Emissive" or decalEmissive or target:IsA("SurfaceAppearance") then
					target[mapFields[kind]] = content
				else
					warn("Reimport: did not apply emissive mask to Decal")
				end
			end
		end
		return { AssetImported = "{}" }
	end)
end
