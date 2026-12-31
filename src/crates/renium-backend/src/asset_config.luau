-- The parts of a form with a file in it, as the asset API takes them.
local function multipart(H, meta, file: string, name: string, mime: string): (string, string)
	local boundary = "renium" .. H:GenerateGUID(false)
	return "multipart/form-data; boundary=" .. boundary, table.concat({
		"--" .. boundary,
		'Content-Disposition: form-data; name="request"',
		"Content-Type: application/json",
		"",
		H:JSONEncode(meta),
		"--" .. boundary,
		'Content-Disposition: form-data; name="fileContent"; filename="' .. name .. '"',
		"Content-Type: " .. mime,
		"",
		file,
		"--" .. boundary .. "--",
		"",
	}, "\r\n")
end

-- Toolbox/Bin/main opens Asset Configuration for the engine and for plugins, ConvertToPackage its
-- cut-down copy; one window at a time. What it is about stays here until the shell closes its
-- window, and whoever waits for an answer gets one, however it ends.
local function registerAssetConfig(serve, record, send, event, Studio, H, get, meshBytes, opened)
	local ui = game:GetService("PackageUIService")
	local assets = game:GetService("StudioAssetService")
	local streaming = game:GetEngineFeature("ConvertToPackageStreamingLua")
	local active

	local function open(flow: string, kind: string, name: string?, job)
		if active then return false end
		job.flow, job.kind, job.name = flow, kind, name
		active = job
		opened(true)
		event(H:JSONEncode({ AssetConfig = H:JSONEncode({ flow = flow, kind = kind, name = name or "", id = job.id, test = not game:GetService("RunService"):IsEdit() }) }))
		return true
	end

	-- `answer` hears of the upload once: the asset and its name, or why there is none.
	local function save(instances, kind, group, answer)
		if type(kind) ~= "string" then
			kind = if kind then kind.Name
				elseif #instances == 1 and instances[1]:IsA("AnimationClip") then "Animation"
				else "Model"
		end
		-- The selection may change under the window: it uploads what was chosen.
		local copies = {}
		for _, instance in instances do
			local ok, copy = pcall(instance.Clone, instance)
			if ok and copy then table.insert(copies, copy) end
		end
		return open("Upload", kind, instances[1] and instances[1].Name, { instances = copies, group = group, answer = answer })
	end

	ui.OnOpenConvertToPackagePlugin:Connect(function(instances, name)
		open("Convert", "Model", name, { instances = instances })
	end)
	assets.OnSaveToRoblox:Connect(function(instances, kind)
		save(instances, kind)
	end)
	Studio.OnSaveToRoblox:Connect(function(instances)
		save(instances)
	end)
	Studio.OnPublishAsPlugin:Connect(function(instances)
		save(instances, "Plugin")
	end)
	assets.OnPromptSaveInstanceToRobloxAsync:Connect(function(instance, kind, id, group)
		local function answer(asset, name, message)
			assets:ResolveSaveInstanceToRoblox(id, asset, name, message)
		end
		if not save({ instance }, kind, group, answer) then
			answer(nil, nil, "Asset config dialog already open")
		end
	end)
	Studio.OnImportFromRoblox:Connect(function(kind)
		open("Pick", if kind == "AnimationGraph" then kind else "Animation", nil, {})
	end)
	-- Package Details in the Explorer's menu; the Asset Manager and its plugins fire the other one.
	Studio.OnOpenManagePackagePlugin:Connect(function(_, id)
		open("Edit", "Model", nil, { asset = id })
	end)
	local editing = game:GetService("MemStorageService"):Bind("OpenAssetConfiguration", function(data)
		local asset = H:JSONDecode(data)
		open("Edit", asset.assetType, nil, { asset = asset.id })
	end)

	-- AssetThumbnailPreview.didMount: a script-free copy framed by the image server camera.
	-- AssetThumbnailPreview uses the viewport renderer for materials, textures
	-- and transparency. Keep the geometry path for hosts without snapshots.
	local function snapshot(frame, model, camera, info)
		local screen = Instance.new("ScreenGui")
		screen.Archivable = false
		screen.ScreenInsets = Enum.ScreenInsets.None
		frame.AnchorPoint, frame.Position = Vector2.one, UDim2.fromOffset(1, 1)
		frame.Size, frame.BackgroundTransparency = UDim2.fromOffset(150, 150), 1
		frame.CurrentCamera = camera
		model.Parent, camera.Parent, frame.Parent = frame, frame, screen
		local ok, id = pcall(function()
			screen.Parent = game:GetService("CoreGui")
			game:GetService("RunService").PreRender:Wait()
			return frame:CaptureSnapshotAsync()
		end)
		model.Parent, camera.Parent, frame.Parent = nil, nil, nil
		screen:Destroy()
		if not ok or not id or id == "" then return end
		local image = game:GetService("AssetService"):CreateEditableImageAsync(Content.fromUri(id))
		local size = image.Size
		local read, pixels = pcall(image.ReadPixelsBuffer, image, Vector2.zero, size)
		image:Destroy()
		if read then
			info.pixels = {size.X, size.Y}
			return buffer.tostring(pixels)
		end
	end

	local function hasShowableObject(item)
		if item:IsA("PVInstance") then return true end
		for _, child in item:GetDescendants() do
			if child:IsA("PVInstance") and not child:FindFirstAncestorWhichIsA("LuaSourceContainer") then return true end
		end
		return false
	end

	local function preview(instances, info)
		info.showable = hasShowableObject(instances[1])
		if not info.showable then return "" end
		local model = Instance.new("Model")
		for _, instance in instances do
			if not instance:IsA("LuaSourceContainer") then
				pcall(function()
					local copy = instance:Clone()
					for _, child in copy:GetDescendants() do
						if child:IsA("LuaSourceContainer") then child:Destroy()
						elseif child:IsA("Sound") then child.Playing = false end
					end
					copy.Parent = model
				end)
			end
		end
		local camera = Instance.new("Camera")
		local cf = model:GetModelCFrame()
		camera:SetImageServerView(cf)
		local distance = model:GetExtentsSize().Magnitude / 2 / math.tan(math.rad(camera.FieldOfView) / 2)
		local view = camera.CFrame - camera.CFrame.Position + cf.Position
			+ (camera.CFrame.Position - cf.Position).Unit * distance
		local frame = Instance.new("ViewportFrame")
		camera.CFrame = view
		local captured, pixels = pcall(snapshot, frame, model, camera, info)
		if captured and pixels then
			frame:Destroy()
			camera:Destroy()
			model:Destroy()
			return pixels
		end
		local light = view:VectorToObjectSpace(frame.LightDirection.Unit)
		info.fov, info.direction = camera.FieldOfView, { light.X, light.Y, light.Z }
		info.ambient = { frame.Ambient.R, frame.Ambient.G, frame.Ambient.B }
		info.light = { frame.LightColor.R, frame.LightColor.G, frame.LightColor.B }
		frame:Destroy()
		camera:Destroy()
		local parts = {}
		for _, part in model:GetDescendants() do
			local shape = if part:IsA("Part") then part.Shape.Name
				elseif part:IsA("WedgePart") or part:IsA("CornerWedgePart") then part.ClassName:gsub("Part$", "")
				else nil
			if shape and part.Transparency < 1 then
				local s, c = part.Size, part.Color
				table.insert(parts, { shape = shape, size = { s.X, s.Y, s.Z }, color = { c.R, c.G, c.B },
					cframe = { view:ToObjectSpace(part.CFrame):GetComponents() } })
			end
		end
		info.parts = parts
		local ok, bytes = pcall(meshBytes, model, view)
		model:Destroy()
		return if ok then string.sub(bytes, 5) else ""
	end

	local ASSETS = "https://apis.roblox.com/assets/user-auth/v1/"

	-- What an address of Roblox's answers, or an error in Roblox's words.
	local function fetch(method: string, url: string, kind: string?, body: string?)
		local thread = coroutine.running()
		H:RequestInternal({
			Url = url, Method = method, Body = body,
			Headers = if kind then { ["Content-Type"] = kind } else nil,
		}):Start(function(ok, response) task.defer(thread, ok, response) end)
		local ok, response = coroutine.yield()
		if not ok then error(if typeof(response) == "table" then `HttpError: {response.HttpError.Name}` else tostring(response), 0) end
		local read, data = pcall(H.JSONDecode, H, response.Body)
		if not read then data = {} end
		if response.StatusCode >= 300 or data.code then
			local said = data.message or data.errors and data.errors[1] and data.errors[1].message
			error(if said and said ~= "" then said else `HTTP {response.StatusCode}`, 0)
		end
		return data
	end

	local function post(method: string, url: string, body)
		return fetch(method, url, "application/json", H:JSONEncode(body))
	end

	local function operation(data)
		local path = ASSETS .. "operations/" .. tostring(data.operationId)
		for i = 0, 6 do
			if data.done then return data.response end
			task.wait(if i == 0 then 0 else 2 ^ (i - 2))
			data = fetch("GET", path)
		end
		error("Timeout", 0)
	end

	-- PostUploadAssetRequest, PostUploadAnimationRequest and their overriding siblings: `a.id` is
	-- the asset to overwrite, 0 for a new one. UploadConvertToPackageRequest sends the same.
	local function upload(job, a)
		local bytes = assets:SerializeInstances(job.instances)
		local user = Studio:GetUserId()
		if job.kind == "Animation" then
			local meta = if a.id > 0 then { assetId = string.format("%.0f", a.id) } else {
				assetType = job.kind, displayName = a.name, description = a.description,
				creationContext = { creator = if a.group > 0 then { groupId = a.group } else { userId = user } },
			}
			local kind, body = multipart(H, meta, bytes, "asset.rbxm", "model/x-rbxm")
			local result = operation(if a.id > 0 then fetch("PATCH", ASSETS .. "assets/" .. meta.assetId, kind, body)
				else fetch("POST", ASSETS .. "assets", kind, body))
			local guids = {}
			for _, clip in job.instances do
				if clip:IsA("AnimationClip") and clip.Guid:find("[1-9a-fA-F]") then table.insert(guids, clip.Guid:lower()) end
			end
			game:GetService("MemStorageService"):Fire("AnimationClipPublished", H:JSONEncode({
				assetId = result.assetId, isOverride = a.id > 0, deleteLocal = a.deleteLocal, guids = guids,
			}))
			return { AssetId = tonumber(result.assetId) }
		end
		-- An overwritten asset keeps its name, its description and its owner.
		local name = if a.id > 0 then "" else a.name
		local description = if a.id > 0 then "" elseif a.description == "" then name else a.description
		local group = a.id == 0 and a.group > 0
		local owner = if group then a.group else user
		local ownerKind = if group then Enum.AssetCreatorType.Group else Enum.AssetCreatorType.User
		local service = game:GetService("PublishService")
		if job.kind == "Model" then
			return service:CreateAssetOrAssetVersionAndPollAssetWithTelemetryAsyncWithAddParamErrorJson(bytes, {
				AssetType = job.kind, ContentType = "model/x-rbxm", AssetName = name, Description = description,
				CreatorId = owner, CreatorType = ownerKind, AssetId = a.id, Token = "", ExpectedPrice = 0,
				AdditionalParameters = if job.flow == "Convert" then {} else { PublishAsPackage = false },
			})
		end
		return service:CreateAssetOrAssetVersionAndPollAssetWithTelemetryAsync(
			bytes, ownerKind, owner, job.kind, a.id, name, description, "", "model/x-rbxm", 0)
	end

	local ops = {}

	local names = {}
	local function nameOf(kind: string, id: number): string?
		local key = `{kind}{id}`
		if not names[key] then
			local ok, name = pcall(function()
				return if kind == "Group" then game:GetService("GroupService"):GetGroupInfoAsync(id).Name
					else game:GetService("Players"):GetNameFromUserIdAsync(id)
			end)
			names[key] = ok and name or nil
		end
		return names[key]
	end

	local PACKAGES = "https://apis.roblox.com/packages-api/v1/packages/"
	local PERMISSIONS = "https://apis.roblox.com/asset-permissions-api/v1/assets/"

	-- GetAssetConfigDataRequest, PostPackageMetadataRequest and PostAssetCheckPermissions.
	function ops.asset(job)
		job.id = string.format("%.0f", job.asset)
		local asset = assert(fetch("GET", "https://develop.roblox.com/v1/assets?assetIds=" .. job.id).data[1], "HTTP 404")
		job.copying = asset.isCopyingAllowed
		local owner = asset.creator
		local kind = if owner.type == 2 or owner.type == "Group" then "Group" else "User"
		local rights, package = {}, false
		if job.kind == "Model" then
			local found = post("POST", PACKAGES .. "assets/versions/metadata/get", { { assetId = job.asset, assetVersionNumber = 1 } })
			package = found.data[1] ~= nil and found.data[1].assetId ~= nil
		end
		if package then
			local checked = post("POST", PERMISSIONS .. "check-permissions",
				{ actions = { "Edit", "Use", "GrantAssetPermissions" }, assetIds = { job.asset } })
			for _, right in checked.results do rights[right.action] = right.status == "HasPermission" end
		end
		return {
			id = job.asset, name = asset.name, description = asset.description or "",
			comments = if game:DefineFastFlag("IsAssetCommentDisabled", false) then nil else asset.enableComments == true,
			owner = { kind = kind, id = owner.targetId, name = nameOf(kind, owner.targetId) or tostring(owner.targetId) },
			package = package, edit = rights.Edit == true, grant = rights.GrantAssetPermissions == true,
		}
	end

	-- GetVersionHistoryRequest: a page of the versions, newest first, with the notes on a model's.
	function ops.versions(job, a)
		local data = fetch("GET", `{ASSETS}assets/{job.id}/versions?maxPageSize=50&pageToken={H:UrlEncode(a.page)}`)
		if job.kind == "Model" and a.page == "" then
			job.notes = {}
			-- The versions are of use without their notes, too.
			local ok, notes = pcall(fetch, "GET", `{PACKAGES}assets/{job.id}/versions/notes`)
			for _, note in ok and notes.data or {} do
				job.notes[note.assetVersionNumber] = note.versionDescription
			end
		end
		local items = {}
		for _, version in data.assetVersions or {} do
			local number = tonumber(version.path:match("%d+$"))
			local by = version.creationContext and version.creationContext.creator or {}
			local id = tonumber(by.userId or by.groupId)
			table.insert(items, {
				number = number, created = version.createTime, note = job.notes and job.notes[number] or "",
				by = id and nameOf(if by.userId then "User" else "Group", id) or "",
				restricted = version.moderationResult ~= nil and tostring(version.moderationResult.moderationState):lower():find("reject") ~= nil,
			})
		end
		return { items = items, next = data.nextPageToken or "" }
	end

	-- GetPackageCollaboratorsRequest, and whom the person can share with: friends and groups.
	function ops.people(job)
		local people, others = {}, {}
		for _, row in fetch("GET", `{PERMISSIONS}{job.id}/permissions`).results or {} do
			local kind, id = row.subjectType, tonumber(row.subjectId)
			if (kind == "User" or kind == "Group") and (row.action == "Use" or row.action == "Edit") then
				table.insert(people, { kind = kind, id = id, edit = row.action == "Edit", name = nameOf(kind, id) or tostring(row.subjectId) })
			end
		end
		local user = Studio:GetUserId()
		pcall(function()
			local pages = game:GetService("Players"):GetFriendsAsync(user)
			while true do
				for _, friend in pages:GetCurrentPage() do
					table.insert(others, { kind = "User", id = friend.Id, name = friend.Username })
				end
				if pages.IsFinished then break end
				pages:AdvanceToNextPageAsync()
			end
		end)
		pcall(function()
			for _, group in game:GetService("GroupService"):GetGroupsAsync(user) do
				table.insert(others, { kind = "Group", id = group.Id, name = group.Name })
			end
		end)
		return { people = people, others = others }
	end

	-- What was changed, each part on its own: one that fails keeps none of the others back.
	function ops.save(job, a)
		local failed = {}
		local function try(part: string, change)
			local ok, message = pcall(change)
			if not ok then table.insert(failed, { part = part, message = tostring(message) }) end
		end
		if a.name then
			try("General", function()
				post("PATCH", "https://develop.roblox.com/v1/assets/" .. job.id, {
					name = a.name, description = a.description, enableComments = a.comments, isCopyingAllowed = job.copying,
				})
			end)
		end
		for method, requests in { PATCH = a.grant, DELETE = a.revoke } do
			if #requests > 0 then
				try("Permissions", function() post(method, `{PERMISSIONS}{job.id}/permissions`, { requests = requests }) end)
			end
		end
		if a.restore then
			try("Versions", function()
				post("POST", `{ASSETS}assets/{job.id}/versions:rollback`, { assetVersion = `assets/{job.id}/versions/{a.restore}` })
			end)
		end
		for _, note in a.notes do
			try("Versions", function()
				post("POST", `{PACKAGES}version-note/{job.id}/versions/{note.version}`, { message = note.text })
			end)
		end
		return { failed = failed }
	end

	-- The group a new asset goes to unless the person says otherwise, 0 for the person.
	local function groupOf(job): number
		return job.group or if game.CreatorType == Enum.CreatorType.Group then game.CreatorId else 0
	end

	function ops.prepare(job)
		local info = { user = Studio:GetUserId(), group = groupOf(job) }
		info.id_limit = game:GetFastInt("ModelPublishFailAssetIdCountLimit")
		local ok, picture = false, nil
		if job.instances and job.instances[1] and job.kind ~= "Animation" then
			ok, picture = pcall(preview, job.instances, info)
		end
		local loaded, data = pcall(get, "https://apis.roblox.com/creator-home-api/v1/groups?surface="
			.. (if job.flow == "Convert" then "StudioConvertToPackage" else "StudioAssetCreation"))
		info.groups = if loaded then data.groups else {}
		return info, if ok then picture else nil
	end

	-- GetOverrideAssetRequest: what the person or the group has made of this kind.
	function ops.list(job, a)
		-- The inventory knows a graph as an animation with a subtype; ordinary ones have none.
		local graph, animation = job.kind == "AnimationGraph", job.kind:find("^Animation")
		local data = get(string.format(
			"https://apis.roblox.com/creator-inventory-api/v1/-/creator-inventory-items:search?query=&filter=assetTypes=%s;%s=%.0f&maxPageSize=50&pageToken=%s",
			if graph then "Animation" else job.kind, if a.group > 0 then "groupids" else "userids", if a.group > 0 then a.group else Studio:GetUserId(), H:UrlEncode(a.page)))
		local items = {}
		for _, item in data.items or {} do
			local asset = item.assetItem.asset
			if not animation or asset.assetSubType == (if graph then job.kind else nil) then
				table.insert(items, { id = tonumber(asset.assetId or asset.id), name = asset.displayName or asset.name })
			end
		end
		return { items = items, next = data.nextPageToken or "" }
	end

	-- ValidateAnimationRequest, for an id typed by hand.
	function ops.check(_, a)
		local ok, data = pcall(fetch, "GET", string.format("%sassets/%.0f", ASSETS, a.id))
		return { valid = ok and data.assetType == "Animation" }
	end

	-- Headless says only what is to be unlike the window's first state.
	function ops.submit(job, a)
		a.id, a.group = a.id or 0, a.group or groupOf(job)
		a.name, a.description = a.name or job.name or "", a.description or ""
		local ok, result = pcall(upload, job, a)
		if job.answer then
			if ok then job.answer(result.AssetId, a.name) else job.answer(nil, nil, tostring(result)) end
			job.answer = nil
		end
		return if ok then { id = result.AssetId, issues = result.NonBlockingDependencyIssues } else { error = tostring(result) }
	end

	function ops.close(job, a)
		active = nil
		opened(false)
		if job.flow == "Edit" then return {} end
		if job.flow == "Convert" then
			if streaming then ui:ConvertToPackageClosedCallback(job.instances[1]) end
			return {}
		end
		if job.answer then job.answer(nil, nil, "User cancelled") end
		-- 0 for nothing chosen, as Studio also says after every other use of its window.
		Studio:AnimationIdSelected(a.id or 0)
		assets:FireOnUGCSubmitCompleted(a.discarded == true)
		return {}
	end

	serve("assetConfig", function(request, a)
		if a.op == "edit" then
			open("Edit", a.kind, nil, { asset = a.id })
			return send(request, '"AssetResult"', false, "{}\n")
		end
		local job = assert(active, "no asset window is open")
		if a.op == "convert" then
			-- The uploaded package takes the place of what it was made from.
			local result = upload(job, a)
			return record(request, "Convert to Package", function()
				assets:UpdatePublishedPackage(result, job.instances[1], true, true)
				return "Committed"
			end)
		end
		local data, bytes = ops[a.op](job, a)
		send(request, '"AssetResult"', false, H:JSONEncode(data) .. "\n" .. (bytes or ""))
	end)
end
