-- TextDocumentAssetEditor. Keep engine objects, prompts and undo on their owning VM.
local owner = "TextDocumentAssetEditor"
local function flag(name)
	pcall(game.DefineFastFlag, game, name, false)
	return select(2, pcall(game.GetFastFlag, game, name)) == true
end
local function startEditor()
	if not editor or not flag("StudioTextDocumentAssetEditor") then return end
	if flag("ContentMapTextDocumentSupport") then
		handlers._textMapPath = function(content)
			if content and content.SourceType == Enum.ContentSourceType.Uri then
				return api.textMapPath(content.Uri)
			end
		end
	end
	local function open(doc)
		if not doc or not doc:IsA("TextDocument") then return end
		local path = handlers._textMapPath and handlers._textMapPath(doc.TextContent)
		local ok, opened, reason = pcall(function()
			if path then return editor:OpenContentMapTextAsync(path) end
			return editor:OpenTextDocumentAsync(doc)
		end)
		local target = path or doc:GetFullName()
		if not ok then
			warn(`[TextDocumentAssetEditor] The Script Editor would not open {target}: {opened}`)
		elseif not opened then
			warn(`[TextDocumentAssetEditor] The Script Editor declined to open {target}: {reason}`)
		else
			-- TextDocumentDidOpen:GetScript() only identifies source containers.
			local source = if doc.TextContent == Content.none then "" else doc:ReadAsync()
			event(H:JSONEncode({ RawSource = { idOf(doc), doc.Name, doc.ClassName, doc:GetFullName() } }), 0, source)
		end
	end
	handlers._editText = function() open(game:GetService("Selection"):Get()[1]) end
	local function channel(parent, name, class)
		local existing = parent:FindFirstChild(name)
		if existing then return existing end
		local item = Instance.new(class)
		item.Name, item.Parent = name, parent
		return item
	end
	local base = channel(game:GetService("StudioSdkService"), "CrossPluginCommunication", "Folder")
	local namespace = channel(base, "CPC::ContentEdit", "Folder")
	local edit = channel(namespace, "EditInstance::TextDocument", "BindableEvent").Event:Connect(open)
	plugin.Unloading:Connect(function() edit:Disconnect() end)
end

local function latestVersion(id)
	local domain = game:GetService("ContentProvider").BaseUrl:match("://[^.]+%.([^/]+)")
	local thread, success, result
	H:RequestInternal({
		Url = "https://develop." .. domain .. "/v1/assets/latest-versions", Method = "POST",
		Headers = {["Content-Type"] = "application/json"},
		Body = H:JSONEncode({assetIds = {id}, versionStatus = "Any"}),
	}):Start(function(ok, response)
		success, result = ok, response
		if thread then task.spawn(thread) end
	end)
	if success == nil then
		thread = coroutine.running()
		coroutine.yield()
	end
	if not success or type(result) ~= "table" then error("the request failed", 0) end
	if result.StatusCode ~= 200 then error(`HTTP {result.StatusCode}`, 0) end
	return api.latestTextVersion(result.Body, id) or error("the response has no version for it", 0)
end

local function grant(id)
	local controller = plugin:GetPluginComponent("AssetAccessController")
	if not controller then error("AssetAccessController is unavailable", 0) end
	if table.find(controller:ShareAccessToAssetsAsync({id}), id) then error("the share was refused", 0) end
end

local function startUpload()
	if not game:GetEngineFeature("StudioTextDocumentUploadAsset") then return end
	local memory = game:GetService("MemStorageService")
	local requested, changed = owner .. ".PlayDataModelsRequested", owner .. ".PlayDataModelChanged"
	if not Run:IsEdit() then
		local id = H:GenerateGUID(false)
		local function announce() memory:Fire(changed, "started " .. id) end
		local listener = memory:Bind(requested, announce)
		announce()
		plugin.Unloading:Connect(function()
			listener:Disconnect()
			memory:Fire(changed, "ended " .. id)
		end)
		return
	end

	local selection = game:GetService("Selection")
	local actions = plugin:GetPluginComponent("Actions")
	local uri = handlers._explorerUri(owner .. "/UploadToAsset")
	local playing, busy = {}, {}
	local unloaded, desired, sent, sending, warned
	local function selected()
		local list = selection:Get()
		return if #list == 1 and list[1]:IsA("TextDocument") then list[1] else nil
	end
	local function uploadable()
		if unloaded or next(playing) then return nil end
		local doc = selected()
		if not doc then return nil end
		local kind = doc.TextContent.SourceType
		if kind ~= Enum.ContentSourceType.None and kind ~= Enum.ContentSourceType.Uri then return doc end
		return nil
	end
	handlers._uploadableText = uploadable
	local function upload(doc)
		local previous = doc.TextContent
		local group = if game.CreatorType == Enum.CreatorType.Group then game.CreatorId else nil
		local ok, id = pcall(function()
			return game:GetService("StudioAssetService"):PromptSaveInstanceToRobloxAsync(doc, Enum.AssetType.TextDocument, group)
		end)
		if unloaded then return end
		if not ok then
			if id ~= "User cancelled" then warn(`[TextDocumentAssetEditor] Could not upload {doc:GetFullName()}: {id}`) end
			return
		end
		if type(id) ~= "number" then
			warn(`[TextDocumentAssetEditor] Upload of {doc:GetFullName()} returned no asset id`)
			return
		end
		if game.GameId ~= 0 then
			local shared, reason = pcall(grant, id)
			if unloaded then return end
			if not shared then
				warn(`[TextDocumentAssetEditor] Could not grant this experience access to asset {id}, uploaded from {doc:GetFullName()}, so it may not load: {reason}`)
			end
		end
		local pinned, version = pcall(latestVersion, id)
		if unloaded then return end
		if not pinned then
			warn(`[TextDocumentAssetEditor] Could not read the version of asset {id}, uploaded from {doc:GetFullName()}, so it is bound unpinned: {version}`)
		end
		if doc.TextContent ~= previous then
			warn(`[TextDocumentAssetEditor] {doc:GetFullName()} changed while it was being uploaded, so it was left unbound. The upload is asset {id}.`)
			return
		end
		local token = History:TryBeginRecording("UploadToAsset", "Upload to Asset")
		doc.TextContent = if pinned then Content.fromUri(`rbxassetid://{id}&version={version}`) else Content.fromAssetId(id)
		if token then History:FinishRecording(token, Enum.FinishRecordingOperation.Commit) end
	end
	local function activate()
		local doc = uploadable()
		if not doc or busy[doc] then return end
		busy[doc] = true
		local ok, reason = pcall(upload, doc)
		busy[doc] = nil
		if not ok then warn(reason) end
	end
	handlers._uploadText = activate

	local function update(enabled) actions:UpdateAsync({Uri = uri, Enabled = enabled}) end
	local function refresh()
		local enabled = uploadable() ~= nil
		if desired ~= nil and desired ~= enabled then event(H:JSONEncode("ExplorerActionsChanged")) end
		desired = enabled
		if sending or sent == desired then return end
		sending = true
		task.spawn(function()
			while not unloaded and sent ~= desired do
				local value = desired
				local ok, reason = pcall(update, value)
				if not ok then
					if not warned then warn(`[TextDocumentAssetEditor] Could not update the Upload to Asset action: {reason}`) end
					warned = true
					break
				end
				sent = value
			end
			sending = false
		end)
	end
	local property, activated
	local function watch()
		if property then property:Disconnect() end
		local doc = selected()
		property = doc and doc:GetPropertyChangedSignal("TextContent"):Connect(refresh)
		refresh()
	end
	local play = memory:Bind(changed, function(message)
		local state, id = message:match("^(%a+) (.+)$")
		if state == "started" then playing[id] = true
		elseif state == "ended" then playing[id] = nil
		else return end
		refresh()
	end)
	memory:Fire(requested, "")
	local listener = selection.SelectionChanged:Connect(watch)
	watch()
	task.spawn(function()
		local ok, reason = pcall(function()
			local signal = actions:BindToActivatedAsync(uri)
			if not unloaded then activated = signal:Connect(activate) end
		end)
		if not ok then warn(`[TextDocumentAssetEditor] Could not bind the Upload to Asset action: {reason}`) end
	end)
	plugin.Unloading:Connect(function()
		unloaded = true
		listener:Disconnect()
		play:Disconnect()
		if activated then activated:Disconnect() end
		if property then property:Disconnect() end
		task.spawn(pcall, update, false)
	end)
end

if plugin then
	pcall(startUpload)
	pcall(startEditor)
end
