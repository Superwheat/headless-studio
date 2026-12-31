-- AnimatedImageImporter ImportContext. The shell slices and encodes the RGBA data.
local function flag(name)
	pcall(game.DefineFastFlag, game, name, false)
	return select(2, pcall(game.GetFastFlag, game, name)) == true
end
local enabled = not api.test and Run:IsEdit() and flag("AnimatedImageImporter")
	and game:GetEngineFeature("EnableAnimationPlayer")
	and game:GetEngineFeature("AssetImportServicePickAnimatedImageFileWithPrompt")
local pending, loading
if enabled then
	local menu = flag("AmrEnableAnimatedImage3")
	event(H:JSONEncode({ AnimatedImageImporter = { menu = menu, open = false } }))
	pcall(function()
		local connection = game:GetService("MemStorageService"):Bind("OpenAnimatedImageImporterWithAssets", function(payload)
			if loading then return end
			local assets = H:JSONDecode(payload).Assets
			assert(type(assets) == "table", "Asset Manager sent no assets to import")
			for _, asset in assets do
				assert(type(asset) == "table" and type(asset.Id) == "number", "Asset Manager sent an asset without an ID")
			end
			pending = assets
			event(H:JSONEncode({ AnimatedImageImporter = { menu = menu, open = true } }))
		end)
		plugin.Unloading:Connect(function() connection:Disconnect() end)
	end)
end

local function pixels(source)
	local image = game:GetService("AssetService"):CreateEditableImageAsync(source.content)
	local size = image.Size
	local ok, data = pcall(image.ReadPixelsBuffer, image, Vector2.zero, size)
	image:Destroy()
	if not ok then error(data, 0) end
	return string.pack("<I4I4s4", size.X, size.Y, source.name) .. buffer.tostring(data)
end

-- getStartScreenAsync caps concurrent asset reads at eight and keeps the
-- original order even when a later download completes first.
local function readImages(sources, limit)
	local chunks = table.create(#sources, "")
	local remaining = math.min(limit, #sources)
	local index, thread, waiting = 0, coroutine.running(), false
	local function worker()
		while index < #sources do
			index += 1
			local i = index
			local ok, data = pcall(pixels, sources[i])
			if ok then chunks[i] = data
			else warn(("Error looking at imported image %s: %s"):format(sources[i].name, tostring(data))) end
		end
		remaining -= 1
		if waiting and remaining == 0 then task.spawn(thread) end
	end
	for _ = 1, remaining do task.spawn(worker) end
	if remaining > 0 then
		waiting = true
		coroutine.yield()
	end
	return table.concat(chunks)
end

function handlers._animationImport(request, a, raw, result)
	local service = game:GetService("AssetImportService")
	if a.action == "open" then
		return result({ enabled = enabled, gif = game:GetEngineFeature("AssetImportServicePickAnimatedImageFileAllowGif") })
	end
	if a.action == "images" or a.action == "assets" then
		local sources, external = {}, a.action == "assets"
		if external then
			local assets = a.assets or pending
			pending = nil
			for _, asset in assets do
				local name = if type(asset.Name) == "string" and asset.Name ~= "" then asset.Name else tostring(asset.Id)
				table.insert(sources, { name = name, content = Content.fromAssetId(asset.Id) })
			end
		else
			for _, file in Studio:PromptImportFilesAsync({ "png", "jpg", "jpeg" }) do
				table.insert(sources, { name = file.Name, content = Content.fromUri(file:GetTemporaryId()) })
			end
		end
		table.sort(sources, function(x, y) return x.name < y.name end)
		loading = external
		local data = readImages(sources, if external then 8 else 1)
		loading = false
		if data == "" then data = if #sources == 0 and not external then "cancel" else "empty" end
		return send(request, '"AssetResult"', false, data)
	end
	local path
	if a.action == "file" then
		path = service:PickAnimatedImageFileWithPromptAsync()
		if not path or path == "" then return result({ cancelled = true }) end
		a.title = path:match("([^/\\]+)%.[^%./\\]+$") or "AnimatedImage"
	end
	local group = game.CreatorType == Enum.CreatorType.Group
	local params = {
		assetName = a.title, targetType = Enum.AssetType.AnimatedImage,
		creatorId = if group then game.CreatorId else Studio:GetUserId(),
		creatorType = if group then Enum.AssetCreatorType.Group else Enum.AssetCreatorType.User,
	}
	local uploaded, problem
	if path then
		uploaded, problem = service:UploadVersionedAssetFromPathAsync(path, params)
	else
		uploaded, problem = service:UploadVersionedAssetFromContentAsync(raw, params)
	end
	if not uploaded then return result({ problem = tostring(problem) }) end
	local id = uploaded.assetId
	local memory = game:GetService("MemStorageService")
	memory:Fire("AssetsUploaded", H:JSONEncode({ Source = "Import", AssetIds = { id } }))
	memory:Fire("OpenAssetManagerFromExternalTrigger", H:JSONEncode({
		Source = "AnimatedImageImporter", ScopeType = "RecentUploads",
		Selection = { { Id = id, Type = "AnimatedImage" } },
	}))
	result({ id = id })
end
