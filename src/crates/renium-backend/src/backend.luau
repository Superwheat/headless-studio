--!optimize 2
-- Renium backend services: accounts, notifications, Toolbox, scripting, debugging and cloud.
-- Compiled once per document VM by the engine's own `loadstring` and run with that VM's
-- RobloxScript capability. Requests arrive as (request, JSON); every handler runs on its own
-- task so engine calls may yield. Replies are JSON values `send` converts to wire messages.
local api = ...
local send, event, titles, idOf, compile, objs = api.send, api.event, api.titles, api.id, api.compile, api.objs

local Http = game:GetService("HttpRbxApiService")
local Studio = game:GetService("StudioService")
local History = game:GetService("ChangeHistoryService")
local Reflection = game:GetService("ReflectionService")
local Run = game:GetService("RunService")

-- Studio's own UI loads these fonts before a plugin reads its first TextBounds.
-- Include a fallback glyph for synchronous GetTextSize calls in other scripts.
if api.standalone and api.headless then
	local function loadFonts()
		local p = Instance.new("GetTextBoundsParams")
		p.Text = "語"
		for _, font in { Enum.Font.Legacy, Enum.Font.BuilderSans } do
			p.Font = Font.fromEnum(font)
			game:GetService("TextService"):GetTextBoundsAsync(p)
		end
	end
	local waiting = true
	local function ready(why)
		if why then api.trace(why) end
		if waiting then
			waiting = false
			api.fontsReady()
		end
	end
	task.defer(function()
		local ok, err = pcall(loadFonts)
		ready(if ok then nil else tostring(err))
	end)
	-- No place waits longer for them than this.
	task.delay(10, function()
		if waiting then ready("the fonts have not come") end
	end)
end

local function reply(request: number, value: any, afterDeltas: boolean?)
	send(request, if value == nil then "null" else H:JSONEncode(value), afterDeltas == true)
end

local function acknowledge(request)
	send(request, "null", true)
end

local function get(url: string): any
	return H:JSONDecode(Http:GetAsyncFullUrl(url))
end

-- Image metadata is independent of the primary request. A thumbnail outage
-- must not prevent signing in or browsing the resulting assets.
local function withThumbnails(url: string, thumbnailUrl: string, lazy: boolean?)
	local images, waiting
	task.spawn(function()
		local ok, response = pcall(get, thumbnailUrl)
		images = if ok then response.data or {} else {}
		if waiting then
			task.spawn(waiting)
		end
	end)
	local response = get(url)
	if not images and not lazy then
		waiting = coroutine.running()
		coroutine.yield()
	end
	return response, images or {}
end

-- Integral ids beyond 2^31 without exponent notation.
local function int(n: number): string
	return string.format("%.0f", n)
end

local handlers = {}
-- A phone's picture covers its whole screen; ViewportSize, rays and every AbsolutePosition
-- count from the safe area beside its notch.
function handlers._screen(): Rect
	return game:GetService("GuiService"):GetInsetArea(Enum.ScreenInsets.None)
end
function handlers._point(x: number, y: number, w: number, h: number): (number, number)
	local r = handlers._screen()
	return r.Min.X + x * r.Width / w, r.Min.Y + y * r.Height / h
end
-- A viewport point as shares of the picture, which is how the shell places things on it.
function handlers._share(p: Vector2 | Vector3): (number, number)
	local r = handlers._screen()
	return (p.X - r.Min.X) / r.Width, (p.Y - r.Min.Y) / r.Height
end
-- Runs the jobs at once, and returns what pcall says of each.
function handlers._all(jobs: { () -> any }): { any }
	local out, left, thread, waiting = {}, #jobs, coroutine.running(), false
	for i, job in jobs do
		task.spawn(function()
			out[i] = { pcall(job) }
			left -= 1
			if left == 0 and waiting then
				task.spawn(thread)
			end
		end)
	end
	if left > 0 then
		waiting = true
		coroutine.yield()
	end
	return out
end
local function invoke(f, request, args, raw)
	f(request, H:JSONDecode(args), raw)
end
local function dispatch(f, request, args, raw)
	local ok, err = pcall(invoke, f, request, args, raw)
	if not ok then reply(request, { Fault = tostring(err) }) end
end
local function serve(name: string, f: (number, any, string) -> ())
	handlers[name] = function(request: number, args: string, raw: string)
		task.spawn(dispatch, f, request, args, raw)
	end
end

local function observe(name, f)
	serve(name, function(request, args)
		f(request, args)
		send(request, "null", false)
	end)
end

-- FlagEditor/Src/Util/canUseFlagEditor and Packages/FlagEditor/Settings.
-- Recheck permission in the same VM before reading or writing any overrides.
local function flagEditorAllowed()
	local internal, allowed = pcall(function() return Studio:HasInternalPermission() end)
	if internal and allowed then return true end
	local debugFlag, enabled = pcall(game.GetFastFlag, game, "DebugStudioAllowFlagEditor")
	if debugFlag and enabled then return true end
	local ok, value = pcall(function() return settings().Studio["Enable Flag Editor"] end)
	return ok and value == true
end

pcall(function()
	-- A test DataModel (`api.test`) leaves application and place bindings to the document's.
	if api.test then return end
	settings().Studio:GetPropertyChangedSignal("Enable Flag Editor"):Connect(function()
		event(H:JSONEncode({ CanEditFlags = flagEditorAllowed() }))
	end)
	settings().Studio.ThemeChanged:Connect(function()
		event(H:JSONEncode({ StudioTheme = settings().Studio.Theme.Name }))
	end)
end)

serve("flags", function(request, a, raw)
	local allowed = flagEditorAllowed()
	if a.check or not allowed then
		reply(request, { CanEditFlags = allowed })
		return
	end
	if a.apply ~= nil then
		local config = settings()
		if a.apply then
			local ok, applied = pcall(config.SetFFlagOverrides, config, raw, true)
			if ok then
				assert(applied, "SetFFlagOverrides returned false")
				reply(request, { FlagsSaved = true })
				return
			end
		end
		assert(config:SetFFlagOverrides(raw), "SetFFlagOverrides returned false")
		reply(request, { FlagsSaved = false })
		return
	end
	local canOpen, files = pcall(game.GetService, game, "FileManagerService")
	if a.reveal then
		local folder = Enum.EngineFolder.ClientSettings
		if not pcall(function() files:RevealFileInFolder(folder, "ClientAppSettings.json") end) then
			files:OpenFolder(folder)
		end
		reply(request, { CanEditFlags = true })
		return
	end
	local config = settings()
	-- Use Studio's decoder for its settings format before framing the snapshot.
	local overrides = config:GetFFlagOverrides()
	local snapshot = {
		flags = H:JSONDecode(config:GetFFlags()),
		overrides = if overrides == "" then {} else H:JSONDecode(overrides),
		can_open = canOpen,
	}
	send(request, '"FlagSnapshot"', false, H:JSONEncode(snapshot))
end)

-- Queries/*/RpcCall: a failed or empty getter answers with the package's
-- fallback tree; the memory views warn about the failure.
local sceneMocks = {
	ScriptMemory = { Name = "Mock ScriptMemory", Size = 5, Id = 1, Children = {} },
	AudioMemory = { Name = "Mock Audio", SizeMB = 5, AssetId = "54321", Id = 1, Children = {} },
	AnimationMemory = { Name = "Mock Animation", Size = 10, AssetId = "12345", IsPlaying = true, Id = 1, Children = {} },
}
local sceneWarns = { AudioMemory = true, AnimationMemory = true, CollisionGeometryMemory = true }

-- SceneQuery is a closed set of SceneAnalysisService getters. Keep the tree on
-- the raw payload path so large snapshots only need to be parsed by the shell.
serve("scene", function(request, a)
	local service = game:GetService("SceneAnalysisService")
	local ok, tree = pcall(service["Get" .. a.query .. "Async"], service)
	if not ok and sceneWarns[a.query] then
		warn("SceneAnalysisService returned error:", tree)
	end
	if not ok or not tree then
		tree = { Id = 0, Name = "Root", Size = 0, Children = { sceneMocks[a.query] } }
	end
	-- Geometry owners can be Instances, which JSONEncode would emit as null.
	if a.query == "CollisionGeometryMemory" or a.query == "AnimationMemory" then
		local function paths(node)
			for i, owner in node.Owners or {} do
				if typeof(owner) == "Instance" then
					node.Owners[i] = { Name = owner:GetFullName(), ClassName = owner.ClassName }
				end
			end
			for _, child in node.Children or {} do paths(child) end
		end
		paths(tree)
	end
	send(request, '"SceneSnapshot"', false, H:JSONEncode(tree))
end)

-- SceneAnalysis/Src/Queries/*/RpcCall: composition selects classes within
-- the editor services, whereas memory queries select owners by full path.
serve("selectScene", function(request, a)
	local result = {}
	if a.query == "InstanceComposition" then
		for _, name in { "Workspace", "Players", "Lighting", "MaterialService", "ReplicatedFirst",
			"ReplicatedStorage", "ServerScriptService", "ServerStorage", "StarterGui", "StarterPack",
			"StarterPlayer", "Teams", "SoundService", "TextChatService" } do
			local service = game:FindService(name)
			if service then
				for _, obj in service:GetDescendants() do
					for _, class in a.keys do
						if obj:IsA(class) then
							table.insert(result, obj)
							break
						end
					end
				end
			end
		end
	else
		for _, path in a.keys do
			local obj = game
			for _, name in string.split(path, ".") do
				obj = obj:FindFirstChild(name)
				if not obj then break end
			end
			if obj then table.insert(result, obj) end
		end
	end
	game:GetService("Selection"):Set(result)
	acknowledge(request)
end)

-- The shell keeps Studio's first plugin connection out of its next undo step.
-- Headless plugins need to see ServiceAdded on first use, as in Studio.
if not api.test and not api.noShell then game:GetService("PluginConnectionService") end

-- Run `edit` as one undoable step. Its deltas reach the client before the reply.
local function record(request: number, label: string, edit: () -> any, displayName: string?, cancelled: (() -> boolean)?)
	-- A running test DataModel keeps no undo history.
	if not Run:IsEdit() then
		local ok, result = pcall(edit)
		return reply(request, if ok then result or "Committed" else { Fault = tostring(result) }, true)
	end
	api.prepareRecording(History)
	-- None while a plugin has a recording open. Studio's own edits then set their waypoint too.
	local recording = History:TryBeginRecording(label, displayName)
	local ok, result = pcall(edit)
	local commit = ok and not (cancelled and cancelled())
	if recording then
		local operation = if commit then Enum.FinishRecordingOperation.Commit else Enum.FinishRecordingOperation.Cancel
		-- OnRecordingFinished has an empty table for a command from Studio's command bar.
		History:FinishRecording(recording, operation, if label == "Command Bar Run" then {} else nil)
	end
	if not recording or not commit then
		-- Cancel leaves the reverted edit redoable; a waypoint truncates it.
		History:SetWaypoint(label)
	end
	-- Headless Edit already tracks the changes Studio saves. Running a
	-- command by itself is no change, so just acknowledge a successful read.
	if not commit or (api.noShell and label == "Command Bar Run") then
		return reply(request, if ok then result else { Fault = tostring(result) }, true)
	end
	reply(request, result or "Committed", true)
end

bindAvatarSettings(serve, reply, record, event, H)

-- Resolve the description and create the model before taking the document recording.
serve("insertRig", function(request, a)
	local players = game:GetService("Players")
	local desc
	if a.outfit == nil then
		desc = players:GetHumanoidDescriptionFromUserId(Studio:GetUserId())
	elseif a.outfit == 0 then
		desc = Instance.new("HumanoidDescription")
		desc.BodyTypeScale, desc.ProportionScale = 0, 0
	else
		desc = players:GetHumanoidDescriptionFromOutfitId(a.outfit)
	end
	for _, action in { "Climb", "Fall", "Idle", "Jump", "Mood", "Run", "Swim", "Walk" } do
		desc[action .. "Animation"] = 0
	end
	if a.outfit ~= nil then
		for _, part in { "Head", "LeftArm", "LeftLeg", "RightArm", "RightLeg", "Torso" } do
			desc[part .. "Color"] = Color3.new(0.5, 0.5, 0.5)
		end
	end
	local rig = players:CreateHumanoidModelFromDescription(desc, if a.r6 then Enum.HumanoidRigType.R6 else Enum.HumanoidRigType.R15)
	for _, part in rig:GetDescendants() do
		if part:IsA("BasePart") then part.Locked = false end
	end
	rig.Name = "Rig"
	local humanoid = assert(rig:FindFirstChildWhichIsA("Humanoid"), "Generated rig did not have Humanoid")
	local root = assert(rig:FindFirstChild("HumanoidRootPart"), "Generated rig did not have HumanoidRootPart")
	local primary = assert(rig.PrimaryPart, "Generated rig does not have PrimaryPart")
	local camera = workspace.CurrentCamera
	local center = camera.ViewportSize / 2
	local ray = camera:ViewportPointToRay(center.X, center.Y, 0)
	local hit = workspace:Raycast(ray.Origin, ray.Direction * 25)
	local offset = if a.r6 then root.Size.Y + 2 else humanoid.HipHeight
	primary.PivotOffset = CFrame.new(0, -primary.Size.Y / 2 - offset, 0)
	rig:PivotTo(CFrame.new(if hit then hit.Position else ray.Origin + ray.Direction * 25))
	record(request, "Insert Rig", function()
		rig.Parent = workspace
		game:GetService("Selection"):Set({ rig })
	end, "Inserting Rig")
end)

-- M5: accounts and notifications ----------------------------------------------------------

local function account(id: number)
	local user, images = withThumbnails(
		"https://users.roblox.com/v1/users/" .. int(id),
		"https://thumbnails.roblox.com/v1/users/avatar-headshot?size=150x150&format=Png&userIds=" .. int(id)
	)
	local thumb = images[1]
	return {
		user_id = id,
		username = user.name,
		display_name = user.displayName,
		avatar_url = thumb and thumb.imageUrl or "",
	}
end

-- `saved` is Studio's own account store, which the bridge reads.
local function accounts(request: number, saved: any)
	local id = Studio:GetUserId()
	reply(request, { Accounts = { active = if id > 0 then account(id) else nil, saved = saved } })
end

serve("accounts", function(request, a)
	accounts(request, a.saved)
end)

serve("switch", function(request, a)
	if Studio:GetUserId() == a.user_id then
		return accounts(request, a.saved)
	end
	reply(request, { Switch = a.user_id })
end)

serve("signOut", function(request)
	game:GetService("LoginService"):Logout()
	reply(request, { Accounts = { active = nil, saved = {} } })
end)

local STREAM = "https://notifications.roblox.com/v2/stream-notifications/"

local function notifications(request: number)
	local unread = get(STREAM .. "unread-count").unreadNotifications
	local items = {}
	for _, n in get(STREAM .. "get-recent?startIndex=0&maxRows=10") do
		local content = n.content or {}
		local state = (content.states or {})[content.currentState or "default"] or {}
		local visual = state.visualItems or {}
		local body = {}
		for _, b in visual.textBody or {} do
			table.insert(body, b.label and b.label.text or "")
		end
		table.insert(items, {
			id = n.id,
			title = visual.title and visual.title.text or n.notificationSourceType,
			body = table.concat(body, "\n"),
			timestamp_ms = DateTime.fromIsoDate(n.eventDate).UnixTimestampMillis,
			read = n.isInteracted,
			category = n.notificationSourceType,
		})
	end
	reply(request, { Notifications = { unread_count = unread, items = items } })
end

serve("notifications", notifications)

serve("markRead", function(request, a)
	Http:PostAsyncFullUrl(STREAM .. "mark-interacted", H:JSONEncode({ eventId = a.id }))
	notifications(request)
end)

-- M6: Toolbox and insertion ---------------------------------------------------------------

do
local TYPE = {
	Model = 10, Audio = 3, Mesh = 40, Decal = 13, Plugin = 38, Font = 73, Video = 62,
	Animation = 24, Package = Enum.AssetType.Package.Value,
}
local KIND = {}
for k, v in TYPE do
	KIND[v] = k
end
local TOOLBOX = "https://apis.roblox.com/toolbox-service/v1/"

local function assetDate(iso)
	local date = iso and DateTime.fromIsoDate(iso)
	return if date then date:FormatLocalTime("MMM D, YYYY", "en-us") else "---"
end

serve("toolbox", function(request, a)
	local query = "?limit=" .. a.limit .. (if a.cursor then "&cursor=" .. H:UrlEncode(a.cursor) else "")
	local keyword = H:UrlEncode(a.query)
	local ids, page, items = {}, nil, {}
	-- GetToolboxItems dispatches the tutorial ids directly to the details request.
	local limits = handlers._tourLimits
	if limits and limits.assetIds then
		page = {}
		for _, id in limits.assetIds do
			table.insert(ids, int(id))
		end
	elseif a.tab == "Creations" then
		-- GetAssetsRequest uses the Toolbox service for development assets and
		-- item configuration for avatar assets. CreatorInventory is for overrides.
		local target = a.inventory and a.inventory.creators[1]
		local group = target and target.Group
		if type(a.kind) == "table" then
			local url = "https://itemconfiguration.roblox.com/v1/items/by-creator"
			page = get(url .. query .. "&assetType=" .. int(a.kind.Avatar) .. (if group then "&groupId=" .. int(group) else ""))
			local name
			for _, d in page.items do
				local creator = d.creator
				local user = creator and creator.KindCase == 1 and creator.User
				local owner = user and user.UserId or creator and creator.KindCase == 2 and creator.Group and creator.Group.GroupId
				local asset = d.marketplaceItemDetails and d.marketplaceItemDetails.assetDetails
				if not (owner and asset and asset.assetType and d.id and d.name and d.createdTime
					and d.description and d.moderationStatus and d.saleStatus) then continue end
				if not name then
					local lookup = if user then "https://users.roblox.com/v1/users/" else "https://groups.roblox.com/v0/groups/"
					local info = get(lookup .. int(tonumber(owner)))
					name = if user then info.name else info.Name
				end
				table.insert(items, {
					asset_id = tonumber(d.id), kind = a.kind, name = d.name, creator = name, creator_verified = false,
					description = d.description, thumbnail_url = "", vote_up = 0, vote_down = 0,
					updated = assetDate(d.updatedTime or d.createdTime), created = assetDate(d.createdTime),
				})
			end
		else
			local kind = Enum.AssetType:FromValue(TYPE[a.kind]).Name
			local owner = if group then "group/" .. int(group) else "user/" .. int(Studio:GetUserId())
			page = get(TOOLBOX .. "creations/" .. owner .. "/" .. kind .. query .. (if group then "" else "&separateModelsAndPackages=true"))
			for _, d in page.data do
				table.insert(ids, int(d.id or d.assetId))
			end
		end
	else
		-- Category.API_NAMES and Urls.constructGetToolboxItemsUrl use names
		-- for both user routes. Only marketplace takes an asset type id.
		local name = if a.kind == "Mesh" then "meshpart"
			elseif a.kind == "Font" then "fontFamily" else string.lower(a.kind)
		local url = if a.tab == "Marketplace" then "marketplace/" .. TYPE[a.kind]
			else string.lower(a.tab) .. "/user/" .. int(Studio:GetUserId()) .. "/" .. name
		if a.tab == "Inventory" then
			local filters = a.inventory or {}
			if filters.creator_target_id then query ..= "&creatorTargetId=" .. int(filters.creator_target_id) end
			for _, target in filters.creators or {} do
				local key = if target.Group then "groupTargetIds" else "creatorTargetIds"
				query ..= "&" .. key .. "=" .. int(target.Group or target.User)
			end
			query ..= "&uiSortIntent=" .. (filters.order or "Relevance")
				.. "&includeOnlyVerifiedCreators=" .. tostring(not filters.unverified)
			if filters.exclude_groups ~= nil then query ..= "&excludeGroupCreations=" .. tostring(filters.exclude_groups) end
		end
		page = get(TOOLBOX .. url .. query .. "&keyword=" .. keyword .. "&sortType=" .. a.sort)
		for _, d in page.data do
			table.insert(ids, int(d.id))
		end
	end
	if #ids > 0 then
		local list = table.concat(ids, ",")
		-- The native asset list can fill in missing thumbnails for visible
		-- rows. Do not hold up an Inventory or Creations page for the CDN.
		local details, images = withThumbnails(TOOLBOX .. "items/details?assetIds=" .. list,
			"https://thumbnails.roblox.com/v1/assets?size=150x150&format=Png&assetIds=" .. list, a.tab ~= "Marketplace")
		local thumbs, byId = {}, {}
		for _, t in images do
			thumbs[t.targetId] = t.imageUrl
		end
		for _, d in details.data do
			byId[int(d.asset.id)] = d
		end
		for _, id in ids do
			local d = byId[id]
			if not d then continue end
			local product, voting = d.product or {}, d.voting or {}
			table.insert(items, {
				asset_id = d.asset.id,
				name = d.asset.name,
				creator = d.creator.name,
				creator_id = if a.tab ~= "Inventory" then nil
					elseif d.creator.type == 2 then { Group = d.creator.id }
					elseif d.creator.type == 1 then { User = d.creator.id } else nil,
				creator_verified = d.creator.isVerifiedCreator == true,
				description = if a.tab == "Inventory" then d.asset.description else nil,
				genres = if a.tab == "Inventory" and d.asset.assetGenres
					then table.concat(d.asset.assetGenres, ",") else nil,
				kind = KIND[d.asset.typeId] or a.kind,
				price_robux = if product.isForSale and (product.price or 0) > 0 then product.price else nil,
				vote_up = voting.upVotes or 0,
				vote_down = voting.downVotes or 0,
				thumbnail_url = thumbs[d.asset.id] or "",
				updated = assetDate(d.asset.updatedUtc),
				created = assetDate(d.asset.createdUtc),
			})
		end
	end
	local cursor = page.nextPageCursor or page.nextCursor or page.nextPageToken
	reply(request, { Toolbox = { next = if cursor ~= "" then cursor else nil, total = page.totalResults or #items, items = items } })
end)

-- A save writes InsertService.InsertionHash into the step before it. Undo and Redo select all a
-- step changed, that value with it, which Explorer does not show.
function handlers._deselectHash()
	local selection = game:GetService("Selection")
	local items = selection:Get()
	local i = table.find(items, game:GetService("InsertService"):FindFirstChild("InsertionHash"))
	if i then
		table.remove(items, i)
		selection:Set(items)
	end
end

-- The place changed while the engine wrote it. Once the file is there Studio counts the place as
-- saved all the same (0x1cb08e0), and closes it without a question. Written once more, the value
-- makes it a changed one again.
function handlers.changedMeanwhile()
	game:GetService("InsertService").InsertionHash.Value = H:GenerateGUID()
end

-- InsertObjectUtils puts a new part where the middle of the view meets the world (0x7b50b70), and
-- there again until the camera moves. In empty space that is the ground, or 512 studs away.
local placedFrom, placedAt
function handlers._placeNew(object)
	if not (object:IsA("BasePart") or object:IsA("ProceduralModel")) then return end
	local camera = workspace.CurrentCamera
	local eye = camera.CFrame
	if not (placedFrom and placedFrom:FuzzyEq(eye, 1e-5)) then
		local middle = camera.ViewportSize / 2
		local ray = camera:ViewportPointToRay(middle.X, middle.Y)
		local params = RaycastParams.new()
		params.BruteForceAllSlow = true
		local hit = workspace:Raycast(ray.Origin, ray.Direction * 2048, params)
		if hit then
			placedAt = hit.Position
		else
			local far = -ray.Origin.Y / ray.Direction.Y
			placedAt = eye.Position + ray.Direction * (if far >= 0 and far < 512 then far else 512)
		end
		placedFrom = eye
	end
	local position = placedAt + Vector3.yAxis * object.Size.Y / 2
	if object:IsA("Model") then return object:PivotTo(CFrame.new(position)) end
	-- To whole studs (0x1237b80). MoveTo lifts it above what is there already.
	position = (position + Vector3.one / 2):Floor()
	local model = Instance.new("Model")
	object.Parent, model.Parent = model, workspace
	model:MoveTo(position)
	object.Parent = nil
	model:Destroy()
end
end

-- Toolbox/Src/Util/InsertAsset.getInsertPosition and moveModelAndCameraToPosition.
-- Move the group once so a multi-root model keeps its relative transforms.
local function placeObjects(objects, parent, frame, stay, position)
	local camera = workspace.CurrentCamera
	local model
	if parent == workspace and camera and not stay and not position then
		local middle = camera.ViewportSize / 2
		local ray = camera:ViewportPointToRay(middle.X, middle.Y, 0)
		local params = RaycastParams.new()
		params.BruteForceAllSlow = true
		local hit = workspace:Raycast(ray.Origin, ray.Direction * 2048, params)
		position = if hit then hit.Position else camera.CFrame.Position + ray.Direction * 64
	end
	for _, obj in objects do
		if obj:IsA("Sky") or obj:IsA("Atmosphere") then
			obj.Parent = game:GetService("Lighting")
		elseif position and (obj:IsA("PVInstance") or obj:IsA("Folder")) then
			if not model then
				model = Instance.new("Model")
				model.Name = "ToolboxTemporaryInsertModel"
			end
			obj.Parent = model
		else
			obj.Parent = parent
		end
	end
	if not model then return end
	model.Parent = workspace
	model:MoveTo(position)
	-- moveModelAndCameraToPosition then backs the camera off along the line from the model to it
	-- and leaves it level, often looking over the model, or below the ground when the model came
	-- to stand on another. This one steps back in the direction it looks.
	local box, size = model:GetBoundingBox()
	if frame and size.Magnitude > 0 then
		local eye = camera.CFrame
		camera.CFrame = eye.Rotation + box.Position - eye.LookVector * size.Magnitude * 1.2
		camera.Focus = CFrame.new(box.Position)
	end
	for _, obj in model:GetChildren() do obj.Parent = parent end
	model:Destroy()
end

-- Toolbox InsertAsset's doInsertAsset names the step with its "After insert asset" waypoint.
local function toolboxInsert(request: number, id: number, insert: () -> { Instance })
	record(request, "After insert asset " .. int(id), function()
		local ids = {}
		for _, o in insert() do
			table.insert(ids, idOf(o))
		end
		return { Inserted = { asset_id = id, ids = ids } }
	end)
end

serve("insert", function(request, a)
	local limits = handlers._tourLimits
	local objects = game:GetObjects("rbxassetid://" .. int(a.asset_id))
	local parent = if a.parent then objs[a.parent] else workspace
	toolboxInsert(request, a.asset_id, function()
		placeObjects(objects, parent, true, nil, limits and limits.positionOverride)
		return objects
	end)
end)

-- Gives the open universe Use on the asset, so that it also works in the published game. It yields
-- until Roblox answered, whatever that is. Properties asks for it too (0x7bf9e50).
function handlers._grantAsset(id)
	if game.GameId == 0 then return end
	local thread = coroutine.running()
	local known, timeout = pcall(game.GetFastInt, game, "ToolboxGrantUniverseAudioPermissionsTimeoutInMS")
	H:RequestInternal({
		Url = "https://apis.roblox.com/asset-permissions-api/v1/assets/" .. int(id) .. "/permissions",
		Method = "PATCH",
		Timeout = if known then timeout else nil,
		Headers = { ["Content-Type"] = "application/json" },
		Body = H:JSONEncode({ requests = { { action = "Use", subjectId = game.GameId, subjectType = "Universe" } } }),
	}):Start(function()
		task.defer(thread)
	end)
	coroutine.yield()
end

-- insertAudio and insertVideo first grant the asset, then select the new Sound or VideoFrame in the
-- first selected instance or Workspace. With the audio API by default, SoundService inserts the
-- asset instead.
serve("insertMedia", function(request, a)
	local url = "rbxassetid://" .. int(a.asset_id)
	handlers._grantAsset(a.asset_id)
	local selection, sounds = game:GetService("Selection"), game:GetService("SoundService")
	toolboxInsert(request, a.asset_id, function()
		local items
		if a.kind == "Audio" and sounds:GetAudioApiByDefault() then
			items = sounds:InsertAsset(url, a.name, true)
		else
			local item = Instance.new(if a.kind == "Audio" then "Sound" else "VideoFrame")
			item.SourceAssetId = a.asset_id
			if a.kind == "Audio" then
				item.SoundId = url
			else
				item.Video = url
				item.Size = UDim2.fromScale(1, 1)
			end
			item.Name = a.name
			item.Parent = selection:Get()[1] or workspace
			items = { item }
		end
		selection:Set(items)
		return items
	end)
end)

-- M7: scripts, Command Bar and debugger ---------------------------------------------------

-- The server and client peers also run these services, without an editor.
local editor = Run:IsEdit() and game:GetService("ScriptEditorService")
-- Studio's own, hidden editor comes a moment after the place, and whoever asked before it hears nothing more.
local function editorThere()
	while not api.scriptEditor(editor) do
		task.wait()
	end
end
local analysis
local function scriptRules()
	local studio = settings().Studio
	analysis = studio["Enable Script Analysis"]
	api.scriptRules(editor, analysis, studio.LargeFileThreshold, studio.LargeFileLineCountThreshold)
end
if editor then
	scriptRules()
	for _, name in { "Enable Script Analysis", "LargeFileThreshold", "LargeFileLineCountThreshold" } do
		settings().Studio:GetPropertyChangedSignal(name):Connect(scriptRules)
	end
end

-- Breakpoints belong to the document's scripts, as Studio's script editor sets them: the
-- debugger service makes each a MetaBreakpoint that every session applies by script GUID.
-- The standalone debugger (debugger.luau) reports stops here, where frames resolve.
-- A server or client process of a test sets them in its own scripts, as its own window does in Studio.
local debuggerService = not (api.standalone or api.test) and game:GetService("ScriptDebuggerService")
local breakpoints = {}
local stack, cursor = {}, nil

local function sendBreakpoints(script)
	for line in breakpoints[script] or {} do
		event(H:JSONEncode({ Breakpoint = { id = idOf(script), line = line, enabled = true } }))
	end
end

-- A path from another DataModel or a truncated debug path, resolved in the document.
local function scriptAt(path)
	local suffix = string.gsub(path, "^%.%.%.", "")
	local name = string.match(suffix, "([^%.]+)$")
	local partial, leaf
	for _, s in game:GetDescendants() do
		if s:IsA("LuaSourceContainer") then
			local full = s:GetFullName()
			if full == path then return s end
			if not partial and string.sub(full, -#suffix) == suffix then partial = s end
			if not leaf and s.Name == name then leaf = s end
		end
	end
	return partial or leaf
end

-- The scripts open in the shell, by its id: the name Studio's script service has for each, its GUID
-- and the kind of its DataModel.
local uris = {}
-- Made with the first script: it holds the types of the whole API and a copy of the place's tree.
local language
-- What waits until the shell has a script open.
local opening = {}
-- The scripts that Studio's own, hidden editor has for a moment.
local foreign = {}

-- Studio opens a package's script read-only until something in the package is changed (0x800c150).
local function tellLock(script)
	local link, at = nil, script
	while at and not link do
		link = at:FindFirstChildOfClass("PackageLink")
		at = at.Parent
	end
	if not link or link.ModifiedState == 1 or not Run:IsEdit() then return end
	event(H:JSONEncode({ ScriptLocked = { idOf(script), true } }))
	local seen
	seen = link:GetPropertyChangedSignal("ModifiedState"):Connect(function()
		if link.ModifiedState ~= 1 then return end
		seen:Disconnect()
		event(H:JSONEncode({ ScriptLocked = { idOf(script), false } }))
	end)
end

local function showScript(script)
	event(H:JSONEncode({ RawSource = { idOf(script), script.Name, script.ClassName, script:GetFullName() } }), 0, editor:GetEditorSource(script))
	sendBreakpoints(script)
	handlers._watchSource(script)
	tellLock(script)
end

-- Without a window Studio's own editor, which is hidden, keeps what plugins open.
if editor and not api.test and not api.headless then
	task.spawn(editorThere)
	-- plugin:OpenScript goes past the service. The shell takes over what Studio's editor opened.
	editor.TextDocumentDidOpen:Connect(function(document)
		-- Closed again by now, it answers nothing but with an error.
		if not table.find(editor:GetScriptDocuments(), document) or document:IsCommandBar() then
			return
		end
		local script = document:GetScript()
		if not script then
			-- An older version, out of a script's history. CloseAsync refuses it, so it comes only once.
			event(H:JSONEncode({ RawSource = { 0, "", "ScriptVersion", "" } }), 0, document:GetText())
			return
		end
		local id = idOf(script)
		if uris[id] then
			return
		end
		foreign[id] = true
		showScript(script)
		-- It goes to the line a moment later.
		for _ = 1, 20 do
			if document:GetSelection() ~= 1 then break end
			task.wait()
		end
		event(H:JSONEncode({ ScriptSelection = { id, { document:GetSelection() } } }))
		document:CloseAsync()
		foreign[id] = nil
	end)
end

-- With Drafts Mode the place keeps its text until the draft is committed. The draft of an open script
-- takes every text the service hears of; the service writes the one of another script itself.
local versions = game:GetService("VersionControlService")
local draftsService = not (api.test and api.noShell) and game:GetService("DraftsService")
local function drafting()
	return versions.ScriptCollabEnabled and api.inTeam()
end

-- By number the scripts with a draft: one that the place does not have any more loses its own.
local draftScripts = {}
-- Until the service knows the drafts, it takes one question at a time.
local asked = false
local function getDrafts()
	while asked do
		task.wait()
	end
	asked = true
	local ok, list = pcall(draftsService.GetDrafts, draftsService)
	asked = false
	for _, script in assert(ok and list, list) do
		draftScripts[idOf(script)] = script
	end
	return list
end

if editor and not api.test then
	draftsService.DraftAdded:Connect(function(script)
		draftScripts[idOf(script)] = script
	end)
	-- For an open script the service only knows the text it was opened with. Now another one counts.
	local function reopen(script)
		local id = idOf(script)
		if uris[id] then
			handlers["closeScript"](0, tostring(id))
			event(H:JSONEncode({ RawSourceStream = id }), 0, editor:GetEditorSource(script))
		end
	end
	draftsService.DraftRemoved:Connect(reopen)
	draftsService.UpdateStatusChanged:Connect(reopen)
	task.spawn(function()
		if not game:IsLoaded() then game.Loaded:Wait() end
		if not drafting() then return end
		if #getDrafts() == 0 then draftsService.DraftAdded:Wait() end
		event('"DraftsFound"')
	end)
end

handlers._setSource = function(script, text)
	if not drafting() then
		script.Source = text
	elseif editor:GetEditorSource(script) ~= text then
		local id = idOf(script)
		if uris[id] then
			api.scriptText(editor, language, 0, id, uris[id], script, text)
		else
			task.spawn(editor.UpdateSourceAsync, editor, script, function() return text end)
		end
		event(H:JSONEncode({ RawSourceStream = id }), 0, text)
	end
end

-- What a plugin asks of a script through ScriptEditorService, whose editor is the shell.
serve("scriptWish", function(_, a)
	local function done(fault)
		api.scriptDone(editor, a.kind, a.request, fault)
	end
	local guid = string.match(a.uri, "^(.*)_")
	local script = game:GetService("ScriptRegistrationService"):GetSourceContainerByScriptGuid(guid)
	if not script then
		-- Its tab went with it, which is all that a close asks for.
		return done(if a.kind == 25 then nil else "The script is gone")
	end
	local id = idOf(script)
	if a.kind == 24 then
		showScript(script)
		if uris[id] then
			done()
		else
			opening[id] = opening[id] or {}
			table.insert(opening[id], done)
		end
	elseif a.kind == 22 then
		for i, at in a.detail do
			a.detail[i] = at + 1
		end
		event(H:JSONEncode({ ScriptSelection = { id, a.detail } }))
		done()
	else
		local text = editor:GetEditorSource(script)
		if a.kind == 20 then
			local function offset(line, col)
				local at = 1
				for _ = 1, line do
					local stop = string.find(text, "\n", at, true)
					if not stop then return #text + 1 end
					at = stop + 1
				end
				return math.min(at + col, string.find(text, "\n", at, true) or #text + 1)
			end
			local edits = {}
			for i, edit in a.detail do
				local line, col, lastLine, lastCol = unpack(edit[1])
				edits[i] = { offset(line, col), offset(lastLine, lastCol), edit[2] }
			end
			table.sort(edits, function(x, y) return x[1] > y[1] end)
			for _, edit in edits do
				text = string.sub(text, 1, edit[1] - 1) .. edit[3] .. string.sub(text, edit[2])
			end
		end
		-- The shell hears of the new Source.
		local ok, fault = pcall(handlers._setSource, script, text)
		if ok and a.kind == 25 then
			event(H:JSONEncode({ ScriptGone = id }))
			handlers["closeScript"](0, tostring(id))
		end
		done(if ok then nil else fault)
	end
end)

-- The callback's script name can be a truncated debug path. Resolve it in
-- the editable document so the existing script tab and breakpoints apply.
serve("collectionScript", function(request, a)
	local script = assert(scriptAt(a.path), string.format("[CollectionDebugger] could not find script '%s' to open", a.path))
	reply(request, { CollectionScript = { id = idOf(script), line = a.line } })
end)

-- During Play the Explorer shows a test's DataModel. Its scripts open as the place's own, whose
-- edits stay after Stop; one that only the test has opens as it is there.
handlers["testScript"] = function(request: number, args: string)
	local script = objs[tonumber(args)]
	if not script then
		return reply(request, { Fault = "The script is gone" })
	end
	api.post("placeScript", H:JSONEncode({
		id = tonumber(args), name = script.Name, class = script.ClassName, path = script:GetFullName(), source = script.Source,
		guid = game:GetService("UGCValidationService"):GetPropertyValue(script, "ScriptGuid"),
	}), request)
end

serve("placeScript", function(request, a)
	local script = game:GetService("ScriptRegistrationService"):GetSourceContainerByScriptGuid(a.guid)
	if not (script and script:IsDescendantOf(game)) then
		script = scriptAt(a.path)
		if script and script:GetFullName() ~= a.path then script = nil end
	end
	if script then
		return handlers["read"](request, tostring(idOf(script)))
	end
	send(request, H:JSONEncode({ RawSource = { a.id, a.name, a.class, a.path } }), false, a.source)
end)

-- An open tab and Find in All Scripts show the place's own text, also when Undo, a plugin or the
-- command bar sets it. The tab closes when its script leaves the place.
do
	-- By script the id the shell knows it by, which one that is gone has no longer.
	local watched = {}
	handlers._watchSource = function(script)
		local known = watched[script]
		watched[script] = idOf(script)
		if known then return end
		script:GetPropertyChangedSignal("Source"):Connect(function()
			-- Somebody else's text is not the draft's.
			if drafting() and table.find(getDrafts(), script) then return end
			event(H:JSONEncode({ RawSourceStream = watched[script] }), 0, script.Source)
		end)
		-- The Explorer hears only of the rows it has.
		script:GetPropertyChangedSignal("Name"):Connect(function()
			event(H:JSONEncode({ ScriptName = { watched[script], script.Name } }))
		end)
		script.AncestryChanged:Connect(function()
			if not script:IsDescendantOf(game) then
				event(H:JSONEncode({ ScriptGone = watched[script] }))
			end
		end)
	end
end

handlers["read"] = function(request: number, args: string)
	local script = objs[tonumber(args)]
	if not script then
		return api.post("testScript", args, request)
	end
	if script.ClassName == "TextDocument" then
		task.spawn(function()
			local ok, err = pcall(function()
				local text = if script.TextContent == Content.none then "" else script:ReadAsync()
				send(request, H:JSONEncode({ RawSource = { tonumber(args), script.Name, script.ClassName, script:GetFullName() } }), false, text)
			end)
			if not ok then
				reply(request, { Fault = tostring(err) })
			end
		end)
		return
	end
	local text = if editor then editor:GetEditorSource(script) else script.Source
	-- With its names and class: the shell has no node for a script outside its fetched branches, such as
	-- one a stop opens while the Explorer shows the test DataModel.
	send(request, H:JSONEncode({ RawSource = { tonumber(args), script.Name, script.ClassName, script:GetFullName() } }), false, text)
	if editor then
		pcall(sendBreakpoints, script)
		handlers._watchSource(script)
		tellLock(script)
	end
end

handlers["readScripts"] = function(request: number, args: string)
	for s in string.gmatch(args, "%d+") do
		local script = objs[tonumber(s)]
		local text = ""
		if script and script.ClassName ~= "TextDocument" then
			local ok, src = pcall(function()
				return if editor then editor:GetEditorSource(script) else script.Source
			end)
			if ok and type(src) == "string" then
				text = src
			end
		end
		send(request, '{"RawSourceStream":' .. s .. '}', false, text)
	end
	send(request, '"RawSourceDone"', false)
end

serve("write", function(request, a)
	local script = assert(objs[a.id], "This script exists only in the running test")
	if script:IsA("TextDocument") then
		-- A mapped edit targets the shared path. Keep every subscriber bound to it.
		local previous = script.TextContent
		local path = handlers._textMapPath and handlers._textMapPath(previous)
		local project = path and game:GetService("ProjectService")
		local resolved = project and project:ResolveContent(path)
		local content = game:GetService("AssetService"):CreateTextContentAsync(a.source)
		if script.TextContent ~= previous or (project and project:ResolveContent(path) ~= resolved) then
			return reply(request, { Fault = "TextDocument changed while saving" })
		end
		return record(request, "Edit TextDocument", function()
			if project then project:SetContent(path, content) else script.TextContent = content end
		end)
	end
	-- Not a recording: Undo never touches a script's text, however it was written.
	handlers._setSource(script, a.source)
	reply(request, "Committed", true)
end)

-- What a test has of the script, here or in this process, starts anew. A path is the place's.
observe("reload", function(_, a)
	local script = objs[a.id] or a.path ~= "" and scriptAt(a.path)
	if script and (a.path == "" or script:GetFullName() == a.path) then
		api.restart(game:GetService("UGCValidationService"):GetPropertyValue(script, "ScriptGuid"), a.source)
	end
end)

local function diagnostics(id, source)
	local f, err = compile(source, "=" .. id)
	local items = {}
	if not f then
		local line, message = string.match(err, ":(%d+): (.*)$")
		local n = tonumber(line) or 1
		local text = string.split(source, "\n")[n] or ""
		table.insert(items, {
			line = n,
			col = string.find(text, "%S") or 1,
			end_line = n,
			end_col = #text + 1,
			severity = "Error",
			message = message or err,
		})
	end
	return items
end

local function scriptUri(script)
	local validation = game:GetService("UGCValidationService")
	return `{validation:GetPropertyValue(script, "ScriptGuid")}_{Enum.StudioDataModelType.Edit.Value}`
end

serve("analyze", function(request, id, source)
	while foreign[id] do
		task.wait()
	end
	if editor then editorThere() end
	local opened = not uris[id]
	local uri = editor and objs[id] and (uris[id] or scriptUri(objs[id]))
	if uri and opened then uris[id] = uri end
	language = language or editor and game:GetService("LanguageService")
	-- A draft takes only what changes after its script was opened.
	if uri and opened and drafting() then
		api.scriptText(editor, language, 0, id, uri, objs[id], editor:GetEditorSource(objs[id]))
	end
	if not uri or not api.scriptText(editor, language, request, id, uri, objs[id], source) then
		return reply(request, { Diagnostics = { id = id, items = diagnostics(id, source) } })
	end
	for _, done in opening[id] or {} do
		done()
	end
	opening[id] = nil
	-- The engine steps until the diagnostics are out, or this long when there are none.
	if analysis then task.wait(2) end
	send(request, "null", false)
end)

-- The language server found a declaration in a script that no tab has open.
serve("declared", function(request, a)
	local guid = string.match(a.uri, "^[^_]*")
	local script = game:GetService("ScriptRegistrationService"):GetSourceContainerByScriptGuid(guid)
	reply(request, { ScriptDeclaration = { if script then idOf(script) else 0, a.line, a.col } })
end)

local front
observe("scriptSelection", function(_, a)
	if not editor then return end
	editorThere()
	local script = objs[a.id]
	local first, last = unpack(a.view)
	api.scriptCaret(editor, uris[a.id] or "", game:GetService("StudioService"), script, first, last, unpack(a.span))
	-- The engine has only its address.
	front = script
end)

observe("closeScript", function(request, id)
	if uris[id] then
		api.scriptText(editor, language, request, id, uris[id])
		uris[id] = nil
	end
end)

-- Studio's command bar has globals of its own: no `script` or `plugin`, and a global one
-- command sets is there for the next.
local globals = api.globals()
local commandGlobals = setmetatable({}, {
	__index = function(_, name)
		if name ~= "script" and name ~= "plugin" then
			return globals[name]
		end
	end,
})

serve("run", function(request, echo, code)
	if api.waitForSlider then api.waitForSlider() end
	-- LogService's script execution echoes the command into the DataModel's own log first. The log
	-- arrives a step later, so an error waits for it.
	if echo then api.echo("> " .. code) end
	local f, err = compile(code, "=CommandBar")
	if not f then
		return reply(request, { Fault = err }, true)
	end
	-- Only the user's function sees the command bar's globals.
	local command = if echo then setfenv(f, commandGlobals) else function() f(commandGlobals, api.commandResult) end
	-- What the engine worked out after the last step, such as a text's bounds, goes into the next
	-- one, so a command that changes nothing would leave a step in the shell's undo list.
	if echo and not api.noShell and Run:IsEdit() then
		api.prepareRecording(History)
		local _, last = History:GetCanUndo()
		local rest = History:TryBeginRecording((last or "") .. "\u{200B}")
		if rest then
			History:FinishRecording(rest, Enum.FinishRecordingOperation.Commit)
		end
	end
	-- Studio's recording (0x469c4d0) is over when the command returns, errors or first waits. What
	-- it changed before an error stays.
	record(request, "Command Bar Run", function()
		local ok, fault = api.command(coroutine.create(command))
		return if ok then nil else { Fault = tostring(fault) }
	end)
end)

-- Studio's ColorPickerWidget chunk (0x68462a0): "return " and the arguments, run with nothing
-- in scope; each of its first three results that is a number or a numeric string.
serve("color3", function(request, a)
	local f = compile("return " .. a.args, "=ColorPickerWidget")
	local r = if f then { pcall(setfenv(f, {})) } else {}
	local values = {}
	for i = 2, 4 do
		local n = r[1] and tonumber(r[i])
		values[i - 1] = if n then tostring(n) else ""
	end
	reply(request, { Color3Args = table.concat(values, ",") })
end)

-- Completion: resolve the member chain before the cursor against the live DataModel.
local PROP_SPECS = {
	{ "GetPropertiesOfClass", "Property" },
	{ "GetEventsOfClass", "Event" },
}
local propsByClass, methodsByClass = {}, {}
local function collectMembers(class: string, specs: { { string } })
	local out = {}
	local n = 0
	for _, spec in specs do
		local ok, list = pcall(Reflection[spec[1]], Reflection, class)
		if ok and list then
			local kind = spec[2]
			for _, m in list do
				local name = m.Name
				n += 1
				out[n] = {
					item = { label = name, detail = class, insert_text = name, kind = kind },
					lower = string.lower(name),
				}
			end
		end
	end
	return out
end

local METHOD_SPECS = { { "GetMethodsOfClass", "Method" } }
local function membersOf(class: string, wantMethod: boolean)
	if wantMethod then
		local cached = methodsByClass[class]
		if not cached then
			cached = collectMembers(class, METHOD_SPECS)
			methodsByClass[class] = cached
		end
		return cached
	end
	local cached = propsByClass[class]
	if not cached then
		cached = collectMembers(class, PROP_SPECS)
		propsByClass[class] = cached
	end
	return cached
end

local cachedEnums = nil
local function allEnums()
	if not cachedEnums then
		local out = {}
		local n = 0
		for _, e in Enum:GetEnums() do
			local name = tostring(e)
			n += 1
			out[n] = {
				item = { label = name, detail = "Enum", insert_text = name, kind = "Enum" },
				lower = string.lower(name),
			}
		end
		cachedEnums = out
	end
	return cachedEnums
end

local ROOTS = { game = game, workspace = workspace, Enum = Enum }

-- `game:GetService("X").Child`, `script.Parent`, `Enum.Material`: each step indexes as
-- Luau does (property, then child) or calls GetService.
local function resolve(chain: string, script: Instance?): any
	local value: any, pos = nil, 1
	while pos <= #chain do
		local name, after = string.match(chain, "^[%.:]?([%w_]+)()", pos)
		if not name then
			return nil
		end
		local args = string.match(chain, "^%b()", after)
		pos = after + (if args then #args else 0)
		if value == nil then
			value = if name == "script" then script else ROOTS[name]
		elseif name == "GetService" and args then
			value = game:GetService(string.sub(args, 3, -3))
		elseif args == nil then
			local ok, v = pcall(function()
				return value[name]
			end)
			value = if ok and (typeof(v) == "Instance" or typeof(v) == "Enum") then v else nil
		else
			return nil
		end
		if value == nil then
			return nil
		end
	end
	return value
end

serve("ask", function(request, a)
	if api.noShell then
		local script = Studio.ActiveScript
		local doc = script and editor and editor:FindScriptDocument(script)
		if not doc then error("Open a script in Edit before asking for completions", 0) end
		local line, col = doc:GetSelectionStart()
		if not api.scriptAsk(editor, request, scriptUri(script), "Complete", line, col) then error("The editor is unavailable", 0) end
		return
	end
	local uri = uris[a.id]
	local trigger = if a.ask == "Signature" then a.before else string.match(a.before, "[%.:\"'/]$")
	if uri and api.scriptAsk(editor, request, uri, a.ask, a.line, a.col, trigger) then return end
	if a.ask == "Declaration" then
		return reply(request, { ScriptDeclaration = { id = 0, line = 1, col = 1, link = "" } })
	elseif a.ask ~= "Complete" then
		return send(request, "null", false)
	end
	local before = a.before
	local items = {}
	local n = 0
	local service = string.match(before, "GetService%([\"']([%w]*)$")
	if service then
		local slen = #service
		service = string.lower(service)
		for _, s in game:GetChildren() do
			local cn = s.ClassName
			if slen == 0 or string.lower(string.sub(cn, 1, slen)) == service then
				n += 1
				items[n] = { label = cn, detail = "Service", insert_text = cn, kind = "Service" }
			end
		end
		return reply(request, { Completions = items })
	end
	local chain, sep, partial = string.match(before, "([%w_%.:%(%)\"']*[%w_%)])([%.:])([%w_]*)$")
	local target = chain and resolve(chain, objs[a.id])
	if not target then
		return reply(request, { Completions = items })
	end
	local plen = #partial
	local plower = string.lower(partial)
	if typeof(target) == "Instance" then
		local function addMembers(methods: boolean)
			for _, m in membersOf(target.ClassName, methods) do
				if plen == 0 or string.sub(m.lower, 1, plen) == plower then
					n += 1
					items[n] = m.item
				end
			end
		end
		if sep == "." then
			addMembers(false)
			for _, c in target:GetChildren() do
				local cname = c.Name
				if plen == 0 or string.sub(string.lower(cname), 1, plen) == plower then
					n += 1
					items[n] = { label = cname, detail = c.ClassName, insert_text = cname, kind = "Variable" }
				end
			end
		end
		-- A method offered after a dot replaces the operator at acceptance.
		addMembers(true)
	elseif target == Enum then
		for _, e in allEnums() do
			if plen == 0 or string.sub(e.lower, 1, plen) == plower then
				n += 1
				items[n] = e.item
			end
		end
	elseif typeof(target) == "Enum" then
		local detail = tostring(target)
		for _, item in target:GetEnumItems() do
			local iname = item.Name
			if plen == 0 or string.sub(string.lower(iname), 1, plen) == plower then
				n += 1
				items[n] = { label = iname, detail = detail, insert_text = iname, kind = "Enum" }
			end
		end
	end
	reply(request, { Completions = items })
end)

-- PerformanceTools/Bin/Asset. The bridge is optional and its getters fail independently.
serve("sceneMonitor", function(request, a)
	local stats = game:GetService("Stats")
	local edit = plugin and plugin.HostDataModelType == Enum.StudioDataModelType.Edit
	local key = if edit then "EditQualityLevel" else "QualityLevel"
	local rendering = settings().Rendering
	local level = tonumber(a.query:match("^" .. key .. "=(%d+)$") or "")
	if level and level <= 21 then
		rendering[key] = if level == 0 then Enum.QualityLevel.Automatic else Enum.QualityLevel[string.format("Level%02d", level)]
	end
	local bridge = plugin and plugin:GetPluginComponent("PerformanceToolsBridge")
	local function read(method)
		if bridge then
			local ok, value = pcall(function() return bridge[method](bridge) end)
			if ok then return value end
		end
		return 0
	end
	local manager = stats:FindFirstChild("FrameRateManager")
	local cells = {
		int(stats.SceneTriangleCount), int(stats.SceneDrawcallCount),
		tostring(if manager then manager.RenderThreadAverage:GetValue() else 0),
		tostring(read("GetTaskTimeAsync")), key, tostring(rendering[key].Value),
		tostring(read("GetGraphicsQualityLevelAsync")),
	}
	reply(request, { ScriptRows = { { id = 0, line = 0, cells = cells } } })
end)

-- The scripts Script Analysis has listed and their ids there, by uri. One that is taken out and
-- put back has another id.
local analysed = {}
-- Return data only. The native script windows own interaction, filtering and layout.
serve("scriptWindow", function(request, a)
	local rows = {}
	local function add(script, line, ...)
		table.insert(rows, { id = if script then idOf(script) else 0, line = line or 0, cells = { ... } })
	end
	if a.kind == "TaskScheduler" then
		local jobs = game:GetJobsInfo()
		for i = 2, #jobs do
			local job = jobs[i]
			add(nil, nil, job[1], string.format("%.1f%%", job[2] * 100), string.format("%.1f/s", job[3]), string.format("%.3fms", job[4] * 1000))
		end
		table.sort(rows, function(a, b) return a.cells[1] < b.cells[1] end)
	elseif a.kind == "ObjectBrowser" then
		if a.query == "" then
			for _, class in Reflection:GetClasses() do
				add(nil, nil, class.Name, class.Superclass or "")
			end
		else
			for _, method in { "GetPropertiesOfClass", "GetMethodsOfClass", "GetEventsOfClass" } do
				for _, member in Reflection[method](Reflection, a.query) or {} do
					local valueType = member.Type or member.ReturnType
					add(nil, nil, member.Name, if valueType then valueType.EnumType or valueType.ScriptType or valueType.EngineType or "" else "", member.Owner or "")
				end
			end
		end
	elseif a.kind == "Analysis" then
		if a.query == "close" then
			api.scriptIssues()
			return acknowledge(request)
		elseif a.query == "changed" then
			task.wait(0.2)
		end
		editorThere()
		local registration = game:GetService("ScriptRegistrationService")
		local scripts = {}
		for uri in string.gmatch(api.scriptIssues(editor, request), "[^\n]+") do
			-- A script's is its GUID and the kind of its DataModel.
			local guid, of = string.match(uri, "^(.*)_(%d+)$")
			local known = analysed[uri] or {}
			local script = known.script
			if not script and of == tostring(Enum.StudioDataModelType.Edit.Value) then
				script = registration:GetSourceContainerByScriptGuid(guid)
				analysed[uri], known.script = known, script
				local function moved() api.scriptIssues(uri) end
				if script then script.AncestryChanged:Connect(moved) end
				local object = script
				while object and object ~= game do
					object:GetPropertyChangedSignal("Name"):Connect(moved)
					object = object.Parent
				end
			end
			if script then
				local id = if script:IsDescendantOf(game) then idOf(script) else nil
				if known.id and known.id ~= id then table.insert(scripts, { uri, known.id, "" }) end
				if id then table.insert(scripts, { uri, id, script:GetFullName() }) end
				known.id = id
			end
		end
		return api.scriptIssues(request, H:JSONEncode(scripts))
	elseif a.kind == "Breakpoints" then
		for script, lines in breakpoints do
			local source = {}
			local missing = false
			if a.query == "SourceLine" then
				for _, point in lines do
					if point.source == nil then
						missing = true
						break
					end
				end
			end
			if missing then
				local ok, text = pcall(editor.GetEditorSource, editor, script)
				if ok then
					local i = 0
					for content in string.gmatch(text .. "\n", "([^\n]*)\n") do
						i += 1
						if lines[i] then
							source[i] = string.gsub(content, "\r$", "")
						end
					end
				end
			end
			for line, point in lines do
				add(script, line, tostring(point.enabled), point.name or script:GetFullName(), tostring(line), point.source or source[line] or "")
			end
		end
	elseif a.kind == "CallStack" then
		-- CallstackComponent expands only the current thread.
		for _, thread in stack.threads or {} do
			table.insert(rows, { id = thread.id, line = 0, cells = { thread.name } })
			if thread.id == stack.thread then
				for i, f in ipairs(stack) do
					add(f.script, f.line, tostring(i), f.path, f.name, tostring(f.line or ""))
				end
			end
		end
	end
	reply(request, { ScriptRows = rows })
end)

local function addBreakpoint(script, line)
	local function add() return debuggerService:AddBreakpoint(script, { Line = line }) end
	if editor then return add() end
	if not api.holds then error("Scripts of a server and client test do not stop at breakpoints with this Studio.", 0) end
	-- In a test process one that is set with the rights of these services stops no script of the game.
	return select(2, api.command(coroutine.create(add)))
end

serve("breakpoint", function(request, a)
	local script = objs[a.id]
	if a.enabled then
		local result = addBreakpoint(script, a.line)
		assert(result.Verified, result.Message)
	else
		debuggerService:RemoveBreakpoint(script, a.line)
	end
	local lines = breakpoints[script] or {}
	lines[a.line] = if a.enabled then { enabled = true, insert = a.insert } else nil
	breakpoints[script] = if next(lines) then lines else nil
	reply(request, { Breakpoint = { id = a.id, line = a.line, enabled = a.enabled } })
end)

-- Neither the debugger service nor MetaBreakpoint:SetLine moves a breakpoint. It is set again on
-- its new line, with the options it had.
serve("moveBreakpoints", function(request, a)
	local script = objs[a.id]
	local lines, moved = breakpoints[script] or {}, {}
	for _, move in a.moves do
		local point = lines[move[1]]
		if point then
			debuggerService:RemoveBreakpoint(script, move[1])
			lines[move[1]] = nil
			moved[move[2]] = point.insert or {
				enabled = point.enabled, contexts = point.contexts, condition = point.condition or "",
				log_message = point.log_message or "", continue_execution = point.continue_execution or false,
				remove_on_hit = point.remove_on_hit or false,
			}
		end
	end
	for line, insert in moved do
		if not lines[line] then
			addBreakpoint(script, line)
			lines[line] = { enabled = true, insert = insert }
		end
	end
	reply(request, "Committed")
end)

local copies = {}
serve("breakpointInfo", function(_, a)
	local registry = game:GetService("ScriptRegistrationService")
	local script = registry:GetSourceContainerByScriptGuid(a.guid)
	-- In a test the engine keeps the breakpoint of a copy, like one in PlayerScripts, at the script
	-- it was copied from. Here it belongs to the copy it was set in.
	for _, child in a.children or {} do
		local copy = registry:GetSourceContainerByScriptGuid(child.guid)
		if copy ~= script and (breakpoints[copy] or {})[a.line] then
			copies[a.meta] = copy
		end
	end
	script = copies[a.meta] or script
	local lines = breakpoints[script]
	local point = lines and lines[a.line]
	-- A Run to Cursor point isn't part of the document. Ignore stale removals
	-- too, e.g. if the same line was immediately toggled back on.
	if not point then
		return
	end
	if a.source ~= nil then
		-- The engine's watcher can still have the text from before the edit that moved the line.
		local ok, text = pcall(function() return editor:GetEditorSource(script) end)
		local line = ok and string.split(text, "\n")[a.line] or a.source
		line = string.gsub(line, "\r$", "")
		if point.source ~= line then
			point.source = line
			if point.meta then event(H:JSONEncode({ BreakpointDetails = point })) end
		end
	elseif a.removed then
		if point.meta == a.meta then
			lines[a.line] = nil
			breakpoints[script] = if next(lines) then lines else nil
			event(H:JSONEncode({ Breakpoint = { id = idOf(script), line = a.line, enabled = false } }))
		end
	else
		a.id = idOf(script)
		if copies[a.meta] or not a.name or a.name == "" then a.name = script:GetFullName() end
		a.source = point.source
		for _, child in a.children do
			local target = registry:GetSourceContainerByScriptGuid(child.guid)
			if target then
				child.script = idOf(target)
				if child.name == "" then child.name = target:GetFullName() end
			end
		end
		lines[a.line] = a
		-- The insertion options go to the manager once, when it supplies the new id. Until it has
		-- them the shell hears of the point with them, so that its marker does not change its look.
		if point.insert and not a.inserted then
			a.insert = point.insert
			for key, value in point.insert do a[key] = value end
			a.logpoint = a.log_message ~= ""
			if not point.meta then
				api.post("step", H:JSONEncode({ action = {
					EditBreakpoint = { meta = a.meta, edit = { Insert = point.insert } },
				} }))
			end
		end
		event(H:JSONEncode({ BreakpointDetails = a }))
	end
end)

-- Exception modes, and Run to Cursor: a breakpoint that lasts until the next stop.
serve("debug", function(request, a)
	local at = type(a.action) == "table" and a.action.RunToCursor
	local edit = type(a.action) == "table" and (a.action.SetBreakpointFlag or a.action.EditBreakpoint)
	if a.action == "DeleteAllBreakpoints" or (type(a.action) == "table" and a.action.SetAllBreakpoints ~= nil) then
		-- Limit the bulk action to this document's points, excluding Run to Cursor.
		a.ids = {}
		for _, lines in breakpoints do
			for _, point in lines do
				if point.meta then
					table.insert(a.ids, point.meta)
				end
			end
		end
		api.post("step", H:JSONEncode(a))
	elseif edit then
		local point = (breakpoints[objs[edit.id]] or {})[edit.line]
		if point and point.meta then
			edit.meta = point.meta
			api.post("step", H:JSONEncode(a))
		end
	elseif at then
		local script = objs[at.id]
		if not (breakpoints[script] or {})[at.line] then
			addBreakpoint(script, at.line)
			cursor = { script, at.line }
		end
		api.post("step", '{"action":"Resume"}')
	else
		debuggerService:SetExceptionBreakMode(Enum.DebugBreakModeType[a.action])
	end
	reply(request, "Committed")
end)

-- A session stopped (frames, innermost first) or resumed.
serve("debugStopped", function(_, a)
	stack = { threads = a.threads, thread = a.thread }
	local frames = {}
	for _, f in a.frames do
		-- Native frames (e.g. coroutine.resume) have a negative line. Keep their
		-- frame index, with a blank Line cell and no unsigned source location.
		local line = if f.line >= 0 then f.line else nil
		local script = if not line then nil
			elseif editor then scriptAt(f.path)
			else game:GetService("ScriptRegistrationService"):GetSourceContainerByScriptGuid(f.guid)
		if script and f.path == "" then f.path = script:GetFullName() end
		table.insert(stack, { script = script, path = f.path, name = f.name, line = line })
		table.insert(frames, { script_id = script and idOf(script), name = f.name, line = line or 0 })
	end
	if a.paused and cursor then
		debuggerService:RemoveBreakpoint(cursor[1], cursor[2])
		cursor = nil
	end
	event(H:JSONEncode({ Debug = { paused = a.paused, script_id = frames[1] and frames[1].script_id, line = if frames[1] then frames[1].line else 0, stack = frames, exception = a.exception } }))
end)

-- M10: cloud --------------------------------------------------------------------------------

-- One request on Studio's own authenticated session; the bridge allowlisted the host.
local function cloud(request: number, method: string, url: string, contentType: string, body: string)
    local headers = if contentType ~= "" then { ["Content-Type"] = contentType } else nil
    if method == "GET" and contentType == "application/x-protobuf" then
        headers = { Accept = contentType, ["X-Roblox-Form-Template-Capability"] = "1" }
    end
	H:RequestInternal({
		Url = url,
		Method = method,
        Headers = headers,
		Body = if body ~= "" then body else nil,
	}):Start(function(ok, response)
        -- EarlyTesterController classifies a sensitive-role challenge by its error text.
        if typeof(response) == "table" and response.StatusCode == 403
            and url:match("^https://groups%.roblox%.com/v1/groups/%d+/roles/%d+/users/%d+$") then
            send(request, '{"Cloud":403}', false, H:JSONEncode(response.Body or ""))
        elseif ok then
			send(request, '{"Cloud":' .. response.StatusCode .. "}", false, response.Body)
		else
			reply(request, { Fault = "HTTP " .. tostring(if typeof(response) == "table" then response.HttpError else response) })
		end
	end)
end

serve("cloud", function(request, a, body)
    if a.url == "https://apis.roblox.com/experience-guidelines-service/v1beta1/multi-creator-eligibility" then
        local creators = H:JSONDecode(body)
        creators.locale = Studio.StudioLocaleId
        body = H:JSONEncode(creators)
    end
	cloud(request, string.upper(a.method), a.url, a.content_type, body)
end)

do
local cancelCheck
serve("manageCollaborators", function(request, a)
    local action = a.action
    if action == "CancelCheck" or (type(action) == "table" and action.Check) then
        if cancelCheck then cancelCheck() end
        if action == "CancelCheck" then return reply(request, "Committed") end
        local function flag(name)
            pcall(game.DefineFastFlag, game, name, false)
            return select(2, pcall(game.GetFastFlag, game, name)) == true
        end
        local country = flag("ManageCollaboratorsOwnerCountryBlocked")
        local age = flag("ManageCollaboratorsOwnerAgeVerificationBanner2")
        local label = flag("ManageCollaboratorsActionNeededLabel3")
        local outside = flag("ManageCollaboratorsOutsideAgeBucketAlert")
        local blocking = flag("ManageCollaboratorsEditorBlockingBanner")
        local result = {
            country = country, age = age, hub = flag("ORGS254_ViewAllPermissionsInCreatorHub"),
            filterMember = flag("ManageCollaboratorsFilterDefaultMemberRoleset"),
            testers = flag("ORGS272_GroupGameEarlyTesters"), users = {},
            uniqueName = flag("ORGS288_EarlyTesterRoleNameUniverseId"),
        }
        if result.testers then
            local key = "ManageCollaboratorsChallengeRequiredMessage"
            pcall(game.DefineFastString, game, key, "Challenge is required to authorize the request")
            local ok, challenge = pcall(game.GetFastString, game, key)
            if ok then result.challenge = challenge end
        end
        local check
        local function finish()
            if check then check:Disconnect(); cancelCheck = nil end
            send(request, '{"Cloud":200}', false, H:JSONEncode(result))
        end
        if not (country or age or label or outside or blocking or result.testers) then return finish() end
        local viewer = Studio:GetUserId()
        local service = game:GetService("CollaboratorsService")
        check = service.MultiGetCanCollaborateRetrieved:Connect(function(_, rows)
            for _, row in rows or {} do
                if not row.UserId then continue end
                local err = tostring(row.Error):match("[^.]+$")
                local item = {
                    id = row.UserId, country = country and err == "AgeVerificationCountryBlocked",
                    age = (age or result.testers) and err == "NotAgeVerified",
                    action = label and row.CanCollaborate == false,
                    outside = outside and (err == "OutsideAgeBucket" or err == "OutsideAgeBucketTcPc"),
                }
                if blocking and type(row.RequiresTrustedConnection) == "table" then
                    for _, user in row.RequiresTrustedConnection do
                        if user.UserId == viewer then item.blocking = true; break end
                    end
                end
                table.insert(result.users, item)
            end
            finish()
        end)
        cancelCheck = finish
        if not pcall(function() service:MultiGetCanCollaborate(table.concat(action.Check, ",")) end) then finish() end
        return
    end
    if action == "Save" then
        if not a.isolated and not api.inTeam() then
            game:GetService("StudioPublishService"):PublishThenTurnOnTeamCreate()
        end
        return reply(request, "Committed")
    end
    local players = game:GetService("Players")
    local data = {}
    if action.Exact then
        -- GamePermissionsController.searchUsers #20 protects the whole directory fallback.
        pcall(function()
            local id = players:GetUserIdFromNameAsync(action.Exact)
            local name = players:GetNameFromUserIdAsync(id)
            local info = game:GetService("UserService"):GetUserInfosByUserIdsAsync({id})[0]
            data[1] = {id = id, name = name, displayName = info.DisplayName}
        end)
    else
        pcall(game.DefineFastFlag, game, "CallNewFriendsAPI2", false)
        if select(2, pcall(game.GetFastFlag, game, "CallNewFriendsAPI2")) ~= true then
            return cloud(request, "GET", "https://friends.roblox.com/v1/users/" .. int(action.Friends) .. "/friends", "", "")
        end
        local pages = players:GetFriendsAsync(action.Friends)
        while true do
            for _, friend in pages:GetCurrentPage() do table.insert(data, {id = friend.Id}) end
            if pages.IsFinished then break end
            pages:AdvanceToNextPageAsync()
        end
    end
    send(request, '{"Cloud":200}', false, H:JSONEncode({data = data}))
end)
end

-- Multipart `request` JSON + `fileContent`, as the asset API takes it.
serve("upload", function(request, a, file)
	local creator = if a.group_id then { groupId = int(a.group_id) } else { userId = int(Studio:GetUserId()) }
	local kind, body = multipart(H, {
		assetType = a.kind,
		displayName = a.name,
		description = a.description or "",
		creationContext = { creator = creator },
	}, file, a.file, a.mime)
	cloud(request, "POST", "https://apis.roblox.com/assets/user-auth/v1/assets", kind, body)
end)

-- Whose the experience is that the open place was published to: the DataModel keeps its old creator.
local owner

local lost, switching = false, false
local function cloudStateData()
	local to = if owner and owner.universe == game.GameId then owner else nil
	return {
		universe_id = game.GameId,
		place_id = game.PlaceId,
		place_version = game.PlaceVersion,
		creator_id = if to then to.id else game.CreatorId,
		creator_is_group = if to then to.group else game.CreatorType == Enum.CreatorType.Group,
		team_create = api.inTeam() and not lost,
		lost = lost,
	}
end

local lastCloudStateKey = ""
local function cloudStateKey(s)
	return table.concat({
		tostring(s.universe_id),
		tostring(s.place_id),
		tostring(s.place_version),
		tostring(s.creator_id),
		tostring(s.creator_is_group),
		tostring(s.team_create),
	}, ":")
end

local function cloudState(request: number)
	local s = cloudStateData()
	lastCloudStateKey = cloudStateKey(s)
	reply(request, { CloudState = s })
end

local function emitCloudState()
	local s = cloudStateData()
	if s.team_create and handlers._watchTeam and game:IsLoaded() then handlers._watchTeam() end
	local key = cloudStateKey(s)
	if key ~= lastCloudStateKey then
		lastCloudStateKey = key
		event(H:JSONEncode({ CloudState = s }))
	end
end

pcall(function()
	if api.test then return end
	for _, prop in { "GameId", "PlaceId", "PlaceVersion", "CreatorId", "CreatorType" } do
		game:GetPropertyChangedSignal(prop):Connect(emitCloudState)
	end
	game.Loaded:Connect(emitCloudState)
	-- GameMetadataController asks Roblox for the creator too.
	game:GetPropertyChangedSignal("GameId"):Connect(function()
		local id = game.GameId
		if id == 0 then return end
		H:RequestInternal({ Url = "https://develop.roblox.com/v1/universes/" .. int(id), Method = "GET" }):Start(function(ok, response)
			if not ok or response.StatusCode ~= 200 then return end
			local got = H:JSONDecode(response.Body)
			owner = { universe = id, id = got.creatorTargetId, group = got.creatorType == "Group" }
			emitCloudState()
		end)
	end)
	local service = game:GetService("CollaboratorsService")
	service.CollaboratorInstanceCreatedSignal:Connect(emitCloudState)
	service.CollaboratorInstanceDestroyedSignal:Connect(emitCloudState)
	-- An editor that lost its Team Create session keeps the place open, and Studio's window says so.
	-- The place stops soon after.
	if api.noShell and not Run:IsServer() then
		handlers._loseTeam = function()
			if lost then return end
			lost = not switching
			if lost and handlers._packTeam then handlers._packTeam() end
			emitCloudState()
		end
		game:GetService("NetworkClient").ChildRemoved:Connect(handlers._loseTeam)
	end
	-- PublishPlaceAs main: the engine asks for the publish window, as when a new place is saved
	-- while it closes. The shell closes again after the upload, so this close ends here.
	local publish = game:GetService("StudioPublishService")
	publish.OnSaveOrPublishPlaceToRoblox:Connect(function(_, publishing)
		publish:SaveOrPublishPlaceToRobloxIsCanceled()
		event(H:JSONEncode({ UploadAsked = publishing }))
	end)
end)

-- The installed plugins listen for these requests on the active DataModel.
-- Only service data crosses the pipe. Both dialogs are rendered in the shell.
local function cloudEvent(data)
	event(H:JSONEncode({ CloudEvent = H:JSONEncode(data) }))
end

-- Assistant/Bin/Common/setup is independent of the lazy chat service.
do
	local function flag(key)
		return select(2, pcall(game.GetFastFlag, game, key)) == true
	end
	serve("state", function()
		emitCloudState()
		if api.test then return end
		local policy = {}
		if flag("AssistantEnablePolicyChecker") then
			local ok, value = pcall(function()
				return game:GetService("PluginPolicyService"):getPluginPolicy("Assistant")
			end)
			if ok and type(value) == "table" then policy = value end
		end
		local features = {
			enabled = not flag("IsLuobuBuild") and policy.Enabled ~= false,
			raised = select(2, pcall(game.GetEngineFeature, game, "RaiseAssistantVisibility")) == true,
			buildName = flag("AssistantBuildName"),
		}
		cloudEvent({ assistantFeatures = features })
	end)

	-- ImageAttachmentUtils uses AssistantApplication for the file picker and size limit.
	local function pickImage()
		local app = plugin:GetPluginComponent("AssistantApplication")
		local key = "imageAttachmentInitDirectory"
		local dir = app:GetUserSettingsAsync(key)
		local path = app:OpenFileDialogAsync({"jpg", "jpeg", "png"}, "Select an image", if type(dir) == "string" then dir else ".")
		if not path or path == "" then return {} end
		local folder, name = path:match("^(.*)[/\\]([^/\\]*)$")
		app:SetUserSettingsAsync(key, folder or "")
		local bytes = app:ImportFileBinaryAsync(path, 5242880)
		if not bytes or bytes == "" then error("File is empty or could not be read: " .. path, 0) end
		local ext = (name or path):lower():match("%.([^.]*)$") or ""
		local mime = ({jpg = "image/jpeg", jpeg = "image/jpeg", png = "image/png"})[ext]
		if not mime then error('Unsupported image file extension ".' .. ext .. '". Supported: jpg, jpeg, png.', 0) end
		local service = game:GetService("EncodingService")
		local ok, encoded = pcall(service.Base64Encode, service, buffer.fromstring(bytes))
		if not ok then error("Failed to encode image to base64, reason: " .. tostring(encoded), 0) end
		if not encoded then error("Failed to encode image to base64.", 0) end
		return {type = "image", data = buffer.tostring(encoded), mimeType = mime}
	end
	serve("selectAssistantImage", function(request)
		local ok, result = pcall(pickImage)
		send(request, '{"Cloud":200}', false, if ok then H:JSONEncode(result) else H:JSONEncode({error = tostring(result)}))
	end)

	-- StudioEventLogger #26/27. Only explicit ratings reach this path.
	local feedbackSession
	local function rate(data)
		local telemetry = game:GetService("TelemetryService")
		local vote = if data.up then "Up" else "Down"
		local fields = data.feedback
		feedbackSession = feedbackSession or H:GenerateGUID(false)
		fields.conversationId = feedbackSession
		fields.timestampMilliseconds = DateTime.now().UnixTimestampMillis
		local standard = Enum.TelemetryStandardizedField
		telemetry:LogEvent({
			eventName = "CAPUserFeedbackThumbs" .. vote,
			backends = {Enum.TelemetryBackend.EventIngest, Enum.TelemetryBackend.Points},
			description = "User feedback thumbs " .. vote:lower() .. " event with message context.",
			lastUpdated = {25, 7, 25}, throttlingPercentage = 10000,
		}, {
			customFields = fields,
			standardizedFields = {standard.AddPlaceId, standard.AddUniverseId, standard.AddPlaceInstanceId, standard.AddSessionInfo},
		})
		telemetry:LogCounter({
			eventName = "StudioAssistantThumbs" .. vote, backends = {Enum.TelemetryBackend.RobloxTelemetryCounter},
			description = "Incrementing count of thumbs " .. vote:lower() .. " events.", lastUpdated = {25, 7, 21},
		}, {customFields = {}}, 1)
	end

	-- StudioPersistence/CloudIO. Finish pending saves even if the dock closes.
	-- Serialize by thread so a late header cannot undo a rename or removal.
	local pending
	observe("saveAssistant", function(_, data)
		if data.assistantMode == "Agent" or data.assistantMode == "Plan" then
			pcall(function()
				plugin:GetPluginComponent("AssistantApplication"):SetUserSettingsAsync("AssistantMode", data.assistantMode)
			end)
			return
		end
		if data.feedback then
			if data.place == game.PlaceId then pcall(rate, data) end
			return
		end
		if game.GameId == 0 or game.PlaceId == 0 or game.PlaceId ~= data.place then return end
		local id = data.id
		pending = pending or {}
		if pending[id] then
			table.insert(pending[id], data)
			return
		end
		local queue = {data}
		pending[id] = queue
		local base = "https://apis.roblox.com/studio-assistant/v1/threads"
		local path = base .. "/" .. H:UrlEncode(id)
		local function save(item)
			if item.delete then
				H:RequestInternal({Method = "DELETE", Url = path}):Start(function(ok, response)
					if not ok or response.StatusCode >= 300 then warn("[Assistant] Failed to remove chat " .. id) end
				end)
				return
			end
			Http:PostAsyncFullUrl(base .. "?placeId=" .. int(item.place), H:JSONEncode({threads = {item.thread}}))
			if item.messages then
				local body = H:JSONEncode({messages = item.messages})
				for attempt = 1, 3 do
					local ok, err = pcall(Http.PostAsyncFullUrl, Http, path, body)
					if ok then return end
					if attempt == 3 then error(err, 0) end
					task.wait(1)
				end
			end
		end
		local i = 1
		while queue[i] do
			local ok, err = pcall(save, queue[i])
			if not ok then warn(`[Assistant] Failed to persist chat {id}: {err}`) end
			i += 1
		end
		pending[id] = nil
		if not next(pending) then pending = nil end
	end)

	local watch, connection, notifications
	observe("watchAssistant", function(request, open)
		watch, feedbackSession = request, nil
		if notifications then
			notifications:Disconnect()
			notifications = nil
		end
		if connection then
			connection:Disconnect()
			connection = nil
		end
		if not open then return end
		local internal = select(2, pcall(function() return Studio:HasInternalPermission() end)) == true
		local ok, layer = pcall(function() return game:GetFastString("NewAssistantExperimentLayer") end)
		local ready, vars = pcall(function()
			return game:GetService("IXPService"):GetCreatorLayerVariables(if ok then layer else "Creator.Assistant.MCPAssistant.CreatorId")
		end)
		if watch ~= request then return end
		-- AssistantUI/Flags versions the Studio flag, not the IXP feature name.
		local function gate(name, force, key)
			return flag(key or name) or (force and internal and flag(force))
				or (flag(name .. "Exp") and ready and type(vars) == "table" and (vars[name] == true or vars[name] == "true"))
		end
		local service = game:GetService("NotificationService")
		local connected = not game:GetEngineFeature("NotificationServiceIsConnectedAvailable") or service.IsConnected
		local okDelay, delay = pcall(function() return game:GetFastInt("AssistantDisconnectDelaySeconds") end)
		local function setting(getter, name, fallback)
			local ok, value = pcall(getter, game, name)
			return if ok and value ~= "" then value else fallback
		end
		notifications = service.RobloxEventReceived:Connect(function(packet)
			if packet.namespace == "AssistantPlugin" then
				cloudEvent({ assistantWatch = request, detail = packet.detail })
			end
		end)
		connection = service.RobloxConnectionChanged:Connect(function(_, state)
			local value = state == Enum.ConnectionState.Connected
			if value ~= connected then
				connected = value
				cloudEvent({ assistantWatch = request, connected = value })
			end
		end)
		local build = gate("AssistantBuildParityUX", "AssistantForceBuildParityUXForInternal")
		local remote = gate("AssistantUseRemoteService", "AssistantForceRemoteServiceForInternal", "AssistantUseRemoteService2")
		local metering = flag("AssistantCreditMetering3")
		local localCredits = metering and gate("AssistantCreditMeteringLocalBackend")
		local plan = not build and not remote and select(2, pcall(function()
			return plugin:GetPluginComponent("AssistantApplication"):GetUserSettingsAsync("AssistantMode")
		end)) == "Plan"
		if watch ~= request then return end
		-- MarkdownCore Language uses the running engine's enum names.
		local enums = {}
		for i, enum in Enum:GetEnums() do enums[i] = tostring(enum) end
		cloudEvent({
			assistantWatch = request,
			enums = table.concat(enums, " "),
			connected = connected,
			delay = if okDelay then delay else 3,
			prompt = {
				plan = plan,
				system = setting(game.GetFastString, "DebugAssistantStudioSystemMessage", nil),
				model = setting(game.GetFastString, "MCPAssistantCustomModelName", "auto"),
				thinking = setting(game.GetFastString, "MCPAssistantThinkingMode", "auto"),
				tokens = setting(game.GetFastInt, "ConvAIAssistantMaxTokens", 16000),
				maxTools = setting(game.GetFastInt, "MCPAssistantMaxToolCalls", 20),
				creditLocal = localCredits,
				toolLimit = setting(game.GetFastInt, "AssistantMaxToolInputStringLen", 2000),
				limit = setting(game.GetFastInt, "MCPAssistantInputAreaCharLimit", 4000),
				display = if flag("AssistantACPFixPendingToolCall2")
					then math.clamp(setting(game.GetFastInt, "AssistantMaxDisplayTextChars", 100000), 0, 199999) else nil,
				history = setting(game.GetFastInt, "MCPAssistantMaxPromptHistory", 20),
				qualityTitle = flag("AssistantQualityChangeWidgetTitle"),
				warning = setting(game.GetFastInt, "MCPAssistantGenerationIndicatorWarningTime", 10),
				timeWarning = flag("AssistantDisableGenerationIndicatorStillWorkingText"),
				timeout = setting(game.GetFastInt, "AssistantProcessEventTimeoutMS", 60000),
				gap = if flag("AssistantLLMNotificationGapRecovery")
					then setting(game.GetFastInt, "AssistantLLMNotificationGapRecoverySeconds", 20) else nil,
				throttle = flag("MCPAssistantTooManyRequestLog"),
			},
			buildParity = build,
			remote = remote,
			meter = if metering and (remote or localCredits) then {
				additional = setting(game.GetFastFlag, "AssistantCreditMeteringAdditionalUsage", true),
				infer = flag("AssistantCreditMeteringInferBlockReason"),
				period = flag("AssistantCreditMeteringResetPeriod"),
				free = setting(game.GetFastInt, "MinimumAssistantFreeTrialRemaining", 1),
				balance = setting(game.GetFastInt, "MinimumAssistantRobuxBalance", 100),
				buffer = setting(game.GetFastInt, "AssistantCreditResetRefreshBufferSeconds", 5),
			} else nil,
		})
	end)
end

-- GameSettingsPlugin/Bin/loader also opens from StudioService (e.g. the private
-- experience's ShareModal/GameSettings button invokes LuaGamePermissionsAction).
if not api.test then
	Studio.OnOpenGameSettings:Connect(function(page)
		cloudEvent({ openGameSettings = page })
	end)
end

-- ToolboxUtilities / IXPContext. Keep the account policy and unrelated layer
-- variables in the engine. Only the UI inputs cross the pipe.
do
	local watch, connection
	local function experiments(ixp)
		if ixp:GetUserLayerLoadingStatus() ~= Enum.IXPLoadingStatus.Initialized then return false, false end
		local list, exact
		for _, layer in { "CreatorMarketplace", "StudioMarketplace", "Studio.Toolbox.Usage",
			"CreatorContent.Music.Studio", "Studio.Toolbox.AssetQuality.Exposure" } do
			local variables = ixp:GetUserLayerVariables(layer)
			if not variables then continue end
			if variables.MarketplaceModelsListView ~= nil then list = variables.MarketplaceModelsListView end
			if variables.MarketplaceExactSearch ~= nil then exact = variables.MarketplaceExactSearch end
		end
		return list and list.MarketplaceModelsListViewEnabled, exact and exact.MarketplaceExactSearchEnabled
	end

	observe("watchToolbox", function(request, a)
		if connection then connection:Disconnect() end
		watch, connection = nil, nil
		if not a.open then return end
		watch = request
		local ok, policy = pcall(function() return game:GetService("PluginPolicyService"):GetPluginPolicy("Toolbox") end)
		if watch ~= request then return end
		if not ok or not policy then policy = {} end
		local data = {
			watch = request,
			disableMarketplace = policy.DisableMarketplaceAndRecents,
			showRoblox = policy.ShowRobloxCreatedAssets,
			hideBadges = policy.HideVerifiedCreatorBadges,
			verificationUrl = policy.VerificationDocumentationUrl,
		}
		if not policy.DisableAutocomplete then
			local enabled, limit = pcall(function() return game:GetFastInt("ToolboxAutocompleteDropdownSize") end)
			if enabled then data.autocompleteLimit = limit end
		end
		local ixp = game:GetService("IXPService")
		local function update()
			local ready, list, exact = pcall(experiments, ixp)
            list = a.allUsers == true or (a.allUsers == false and ready and not not list)
            exact = ready and not not exact
			if watch ~= request or (data.listView == list and data.exactSearch == exact) then return end
			data.listView = list
			data.exactSearch = exact
			data.combined = list and a.action ~= nil
			cloudEvent({ toolboxPolicy = data })
			if not a.action or data.allowedTypes then return end
			-- GetRolesRequest: item types for TargetType.Asset. Resolve names
			-- against this engine, including the two legacy T-shirt spellings.
			data.allowedTypes = {}
			local success, roles = pcall(get, "https://itemconfiguration.roblox.com/v1/permissions/item-types?action="
				.. a.action .. "&targetTypes=0")
			if not success or not roles or watch ~= request then return end
			local allowed = {}
			for _, name in roles.allowedAssetTypes or {} do
				local valid, item = pcall(function()
					return Enum.AssetType[(string.gsub(name, "^Tshirt", "TShirt"))]
				end)
				if valid and item then allowed[item.Name] = item.Value end
			end
			-- Category.getCategories iterates the type-name map twice (user, group).
			for name, id in allowed do
				table.insert(data.allowedTypes, { name = name, id = id })
			end
			if #data.allowedTypes > 0 then cloudEvent({ toolboxPolicy = data }) end
		end
		connection = ixp.OnUserLayerLoadingStatusChanged:Connect(update)
		update()
	end)
end

-- AssetManager IxpController. Default to Control until the panel's own layer settles.
do
    local layer, registered, wait, active = "Studio.AssetManager.General", false
    observe("watchAssetSearch", function(_, token)
        active = token
        if wait then wait:Disconnect(); wait = nil end
        if token == 0 then return end
        pcall(game.DefineFastFlag, game, "AmrEnableOmnisearch2", false)
        if select(2, pcall(game.GetFastFlag, game, "AmrEnableOmnisearch2")) ~= true then return end
        local ixp = game:GetService("IXPService")
        local loading = Enum.IXPLoadingStatus
        if not registered then
            registered = pcall(ixp.RegisterUserLayers, ixp, layer)
            if not registered then return end
            if ixp:GetUserStatusForLayer(layer) == loading.None then
                local user = game:GetService("StudioService"):GetUserId()
                if user and user > 0 then pcall(ixp.InitializeUserLayers, ixp, user) end
            end
        end
        if active ~= token then return end
        local function update()
            if active ~= token then return end
            local status = ixp:GetUserStatusForLayer(layer)
            if status == loading.None or status == loading.Pending then return end
            if wait then wait:Disconnect(); wait = nil end
            if status == loading.Initialized then
                local vars = ixp:GetUserLayerVariables(layer)
                if type(vars) == "table" and vars.Omnisearch == "experiment" then
                    cloudEvent({ assetSearch = token })
                end
            end
        end
        wait = ixp.OnUserLayerLoadingStatusChanged:Connect(update)
        update()
    end)
end

-- Toolbox/Src/Components/SoundPreviewComponent keeps the playhead on pause.
-- CoreGui keeps it outside Workspace and the document's recording.
local preview
serve("previewAudio", function(request, a)
	local uri = a.id and "rbxassetid://" .. int(a.id)
	local function state(sound)
		if not sound then return { audioPlaying = 0 } end
		return { audioPlaying = a.id, playing = sound.Playing, loaded = sound.IsLoaded,
			elapsed = sound.TimePosition, total = sound.TimeLength }
	end
	if preview and preview.SoundId == uri then
		preview.Playing = not preview.Playing
	elseif uri then
		if preview then preview:Destroy() end
		local sound = Instance.new("Sound")
		sound.SoundId = uri
		sound.UsageContextPermission = Enum.UsageContext.Preview
		sound.Parent = game:GetService("CoreGui")
		preview = sound
		local function loaded()
			if preview == sound and sound.IsLoaded then cloudEvent(state(sound)) end
		end
		sound.Loaded:Once(loaded)
		sound:GetPropertyChangedSignal("TimeLength"):Connect(loaded)
		sound.Ended:Once(function()
			if preview ~= sound then return end
			preview = nil
			sound:Destroy()
			cloudEvent({ audioEnded = a.id })
		end)
		sound:Play()
	elseif preview then
		preview:Destroy()
		preview = nil
	end
	send(request, '{"Cloud":200}', false, H:JSONEncode(state(preview)))
end)

-- ConnectionIndicator/Bin/Asset/asset exits before accessing TeamCreateService
-- when the engine does not expose the plugin-dialog feature.
local flagOk, enabled = pcall(game.GetFastFlag, game, "StudioConnectionIndicatorPluginDialog")
local _, reason = pcall(function()
	if api.test or not flagOk or not enabled then return "disabled" end
	local team = game:GetService("TeamCreateService")
	team.ConnectionIndicatorDialogRequested:Connect(function(status, link)
		cloudEvent({ connection = status, docs = link or "" })
	end)
	team:GetPropertyChangedSignal("ConnectionIndicatorStatus"):Connect(function()
		cloudEvent({ connection = team.ConnectionIndicatorStatus })
	end)
	return "connected"
end)

local access
local accessible = pcall(function()
	if api.test then return end
	access = plugin:GetPluginComponent("AssetAccessController")
	local function load(ids, append)
		cloudEvent({ inaccessible = ids, append = append })
		local ok, metadata = pcall(function() return access:GetAssetMetadataAsync(ids) end)
		local items = {}
		if ok then
			for _, m in metadata do
				local public = m.visibility == "Public"
				table.insert(items, {
					id = m.id, private = not public, name = if public then m.name else nil,
					owner = if public then m.owner else nil, kind = if public then m.type.Name else nil,
				})
			end
		end
		cloudEvent({ hydrated = ids, items = items, failed = not ok })
	end
	access.ShowShareDialog:Connect(function(ids) load(ids, false) end)
	access.NewInaccessibleAsset:Connect(function(id) load({ id }, true) end)
end)
local versionBridge
local versionReady = pcall(function()
	if api.test then return end
	versionBridge = plugin:GetPluginComponent("PlaceVersionHistory")
	versionBridge.OnHeartbeatRequest:Connect(function()
		versionBridge:RespondHeartbeatAsync()
	end)
end)
if not api.test then
	event(H:JSONEncode({ CloudBindings = { connection = tostring(reason), access = accessible, history = versionReady } }))
end
serve("shareAccess", function(request, ids)
	local failed = access:ShareAccessToInaccessibleAssetsAsync(ids)
	send(request, '{"Cloud":200}', false, H:JSONEncode(failed))
end)

-- AssetManager/Src/Asset/Util/publishDraftAssets returns failed asset ids.
serve("publishAsset", function(request, version)
	local failed = access:PublishAssetVersionsAndWaitAsync({version})
	assert(not next(failed), "Some items could not be published.")
	send(request, '{"Cloud":200}', false, "{}")
end)

local function settingUri(key)
	local owner, item = key:match("^([^/]+)/(.+)$")
	return { DataModel = "Standalone", PluginId = owner, Category = "Settings", ItemId = item }
end

local PREFIX = { Local = "user_", Cloud = "cloud_" }
local ribbonSignals = { sources = {} }
local function ribbonSetting(key, setting, states)
	if not setting then return end
	local options, selected = {}, ""
	-- TestingModesHelper uses the unfiltered Values index. Keep the stable Id
	-- when SelectInputControl skips hidden entries (e.g. TeamTest).
	if key == "RunTools/TestMode" or key == "BuilderTools/DraggerMode" then
		for index, value in setting.Values or {} do
			if value.Visible ~= false then table.insert(options, value.Id) end
			if setting.Value == index - 1 then selected = value.Id end
		end
		if selected == "" then return end
		local visible = setting.Visible ~= false
		table.insert(states, { uri = key, enabled = setting.Enabled ~= false, visible = visible, ribbon = visible })
		return { key = key, selected = selected, options = options }
	end
	local targets
	local current = if type(setting.Value) == "number" then setting.Value else 0
	for index, value in setting.Values or {} do
		local action = type(value) == "table" and value.Action
		if action then
			local uri = handlers._studioRef(action)
			if not PREFIX[action.PluginType] then
				targets = targets or {}
				targets[uri] = action
			end
			table.insert(options, uri)
			if current == index - 1 then selected = uri end
		end
	end
	local bound = targets or ribbonSignals.sources[key]
	if bound then ribbonSignals.source(key, targets) end
	-- AddClients is both a split setting and the Add action inside it.
	if key == "RunTools/AddClients" then
		return { key = key, selected = selected, options = options }
	end
	local range = (key == "RunTools/AddPlayer" or key == "RunTools/PlayersMode") and setting.Range
	if bound or range or type(setting.Value) == "boolean" then
		local visible = setting.Visible ~= false
		table.insert(states, { uri = key, enabled = setting.Enabled ~= false, visible = visible, ribbon = visible })
	end
	if #options == 0 and (type(setting.Value) == "boolean" or type(setting.Value) == "number") then
		selected = tostring(setting.Value)
	end
	if #options > 0 or selected ~= "" then
		return { key = key, selected = selected, options = options,
			range = if range then {range.Increment, range.Minimum or 0, range.Maximum, range.Precision} else nil }
	end
end

-- AddToolsView lists actions once on opening. Read only the metadata here.
-- The native ribbon owns placement, filters and command dispatch.
-- StudioUri.equals includes the DataModel. QAction names also lose the
-- PluginId/ItemId boundary, so retain its byte offset in custom tabs.
function handlers._pluginRef(u, name)
	local owner = PREFIX[u.PluginType] .. u.PluginId
	name = name or owner .. "_" .. u.ItemId
	return if u.DataModel then name .. "\31" .. #owner .. ":" .. u.DataModel else name
end
-- Built-in controls bind Standalone. Custom actions can also identify an
-- Edit, PlayClient or PlayServer action with the same PluginId and ItemId.
function handlers._studioRef(u)
	local key = u.PluginId .. "/" .. u.ItemId
	return if u.DataModel and u.DataModel ~= "Standalone" then key .. "\31" .. u.DataModel else key
end
local bindAudioSettings
-- Only IconButtonControl in a custom tab prefers VisibleOnRibbon.
function ribbonSignals.state(key, st)
	local exists, ribbon = st.Exists ~= false, st.VisibleOnRibbon
	if ribbon == nil then ribbon = st.Visible end
	return {
		uri = key,
		enabled = st.Enabled ~= false,
		checkable = st.Checkable == true,
		checked = st.Checked == true,
		nonexistent = not exists or nil,
		visible = exists and st.Visible ~= false,
		ribbon = exists and ribbon ~= false,
	}
end

function ribbonSignals.disconnect(watch)
	for _, connection in watch.links do connection:Disconnect() end
	watch.links = nil
end

-- ControlSignalStore receives complete values. Keep changes ahead of a
-- racing GetAsync, even while the other catalogue requests are pending.
function ribbonSignals.bind(watch, component, targets, category)
	local setting = category == "Settings"
	local signals = if setting then component:MultiBindAsync(targets)
		else component:MultiBindToChangedAsync(targets, true)
	if not watch.links then return end
	local function changed(st)
		if not watch.links then return end
		local key = handlers._studioRef(st.Uri)
		if watch[category] then
			watch[category][key] = st
			return
		end
		local settings, states = {}, {}
		if setting then
			settings[1] = ribbonSetting(key, st, states)
			if not settings[1] then return end
		else
			states[1] = ribbonSignals.state(key, st)
			states[1].presentation =
				{ st.Text or "", st.Tooltip or "", tostring((st.Shortcuts or {})[1] or ""), st.Icon or "" }
		end
		event(H:JSONEncode({ RibbonCatalog = { actions = {}, settings = settings, states = states } }))
		-- TeamCreateConnectionIndicator changes its QAction icon in place.
		if not setting and key == "ConnectionIndicator/Toggle" and states[1].visible and st.Icon then
			handlers.actionIcon(0, H:JSONEncode({ uri = key, icon = st.Icon }), "")
		end
	end
	for _, signal in signals do table.insert(watch.links, signal:Connect(changed)) end
	local initial = watch[category]
	for _, st in component:GetAsync(targets) do
		local key = handlers._studioRef(st.Uri)
		if not initial[key] or not setting and initial[key].Exists == false then initial[key] = st end
	end
end

serve("ribbon", function(request, a)
	local actionsComponent = plugin:GetPluginComponent("Actions")
	local actions, settings, uris, states = {}, {}, {}, {}
	for i, key in a.settings do
		uris[i] = settingUri(key)
	end
	local function fillActions(list, watch)
		local tools = {}
		if not watch then
			-- ToolTreeHelpers collects Tools by PluginType and PluginId, last URI wins.
			for _, u in plugin:GetPluginComponent("Tools"):ListAsync() do
				local prefix = PREFIX[u.PluginType]
				if prefix then tools[prefix .. u.PluginId] = u end
			end
		end
		for _, entry in list do
			local u = entry.Uri
			local st = entry
			local prefix = PREFIX[u.PluginType]
			local owner, uri
			if prefix then
				if watch then continue end
				uri = handlers._pluginRef(u)
				local tool = tools[prefix .. u.PluginId]
				owner = {
					source = u.PluginType, id = u.PluginId,
					tool = if tool then { tool.ItemId, tool.DataModel } else nil,
				}
			else
				uri = u.PluginId .. "/" .. u.ItemId
				local key = if u.DataModel == "Standalone" then uri else handlers._studioRef(u)
				-- The bound value also owns Text, Tooltip and Shortcuts. ListAsync
				-- can finish before a changed signal or after the initial GetAsync.
				local bound = watch and watch.Actions[key]
				if bound and bound.Exists ~= false then st = bound end
				if not st.Text or st.Text == "" then continue end
				if u.DataModel ~= "Standalone" or st.Exists == false then
					local primary, extra = ribbonSignals.primary, ribbonSignals.extra
					if watch then
						watch.Actions[key] = bound or st
					elseif not (extra and extra.keys[key] or primary and primary.keys[key]) then
						table.insert(states, ribbonSignals.state(key, st))
					end
				end
			end
			table.insert(actions, {
				uri = uri,
				model = u.DataModel,
				text = st.Text or "",
				tooltip = st.Tooltip or "",
				icon = st.Icon or "",
				shortcut = tostring((st.Shortcuts or {})[1] or ""),
				plugin = owner,
			})
		end
		handlers._gen3dActions(actions)
	end
	-- ControlSignalStore binds before reading the initial values. Reopening
	-- Add Tools refreshes the action catalogue without resetting local choices.
	if not ribbonSignals.primary and (#uris > 0 or #a.actions > 0) then
		local watch = { links = {}, keys = {}, Actions = {}, Settings = {} }
		ribbonSignals.primary = watch
		local actionUris = {}
		for i, key in a.actions do
			watch.keys[key] = true
			local owner, item = key:match("^([^/]+)/(.+)$")
			actionUris[i] = { DataModel = "Standalone", PluginId = owner, Category = "Actions", ItemId = item }
		end
		local pending = (if #uris > 0 then 2 else 0) + (if #actionUris > 0 then 1 else 0)
		local main, waiting, firstErr = coroutine.running(), false, nil
		local function runBranch(fn)
			task.spawn(function()
				local ok, err = pcall(fn)
				if not ok and not firstErr then firstErr = err end
				pending -= 1
				if pending == 0 and waiting then task.spawn(main) end
			end)
		end
		local list
		if #uris > 0 then
			runBranch(function() list = actionsComponent:ListAsync() end)
			runBranch(function()
				bindAudioSettings(a.settings)
				ribbonSignals.bind(watch, plugin:GetPluginComponent("Settings"), uris, "Settings")
			end)
		end
		if #actionUris > 0 then
			runBranch(function()
				ribbonSignals.bind(watch, actionsComponent, actionUris, "Actions")
			end)
		end
		if pending > 0 then
			waiting = true
			coroutine.yield()
		end
		if firstErr then
			ribbonSignals.disconnect(watch)
			ribbonSignals.primary = nil
			error(firstErr)
		end
		if list then fillActions(list, watch) end
		for _, key in a.settings do
			settings[#settings + 1] = ribbonSetting(key, watch.Settings[key], states)
		end
		local extra = ribbonSignals.extra
		for key, st in watch.Actions do
			if not (extra and extra.keys[key]) then table.insert(states, ribbonSignals.state(key, st)) end
		end
		watch.Settings, watch.Actions = nil, nil
		return reply(request, { RibbonCatalog = { actions = actions, settings = settings, states = states } })
	end
	if #uris > 0 or #a.actions == 0 then fillActions(actionsComponent:ListAsync(), nil) end
	reply(request, { RibbonCatalog = { actions = actions, settings = settings, states = states } })
end)

-- Ribbon/Src/Hooks/useUpdateState, with UpdateStatusButtonV2's GetCanAutoUpdateAsync.
do
	local bridge
	serve("updateStatus", function(request)
		local function status()
			return { UpdateStatus = { bridge:GetUpdateStateAsync().Name, bridge:GetCanAutoUpdateAsync() } }
		end
		if not bridge then
			bridge = plugin:GetPluginComponent("UpdateManagerBridge")
			local function changed()
				event(H:JSONEncode(status()))
			end
			bridge.UpdateStateChanged:Connect(changed)
			bridge.CanAutoUpdateNotification:Connect(changed)
		end
		reply(request, status())
	end)
end

-- Ribbon/IconHelper shows Studio's rendered rbxtemp icon; prep finds most of them on disk.
serve("actionIcon", function(request, a)
	local image = game:GetService("AssetService"):CreateEditableImageAsync(Content.fromUri(a.icon))
	local size = image.Size
	local ok, pixels = pcall(image.ReadPixelsBuffer, image, Vector2.zero, size)
	image:Destroy()
	if not ok then error(pixels) end
	local header = H:JSONEncode({ ActionIcon = { uri = a.uri, size = { size.X, size.Y } } })
	if request == 0 then
		event(header, 0, buffer.tostring(pixels))
	else
		send(request, header, false, buffer.tostring(pixels))
	end
end)

do
-- PluginManagement/ManagementApp: installed cloud plugins (StudioService, develop.roblox.com and
-- MarketplaceService) and file-synced local plugins, with the permissions and file access grants
-- PermissionsService holds for each. Keep subscriptions and grants only while open.
local Permissions = game:GetService("PermissionsService")
local management
serve("pluginManagement", function(request, a)
	local function finish(data)
		if request ~= 0 then
			reply(request, { PluginManagement = if data then H:JSONEncode(data) else "null" })
		elseif data then
			event(H:JSONEncode({ PluginManagement = H:JSONEncode(data) }))
		end
	end
	if a.action then return finish(managePlugin(a)) end
	if a.op == "close" then
		if not management then return finish() end
		for _, hook in management.hooks do hook:Disconnect() end
		for _, job in management.creators do
			if type(job) == "thread" then task.cancel(job) end
		end
		management = nil
		return finish()
	end
	local vfs = game:GetEngineFeature("VirtualFileSystem")
	if not management then
		if request == 0 then return end
		local function refresh() handlers.pluginManagement(0, '{"op":"list"}', "") end
		local hooks = {
			Studio.OnPluginInstalledFromToolbox:Connect(refresh),
			Studio:GetPropertyChangedSignal("InstalledPluginData"):Connect(refresh),
		}
		if vfs then
			hooks[3] = Permissions.PermissionsChanged:Connect(function()
				handlers.pluginManagement(0, '{"op":"permissions"}', "")
			end)
		end
		management = { creators = {}, revision = 0, hooks = hooks }
	end
	local state = management
	local pending = state.creators
	if a.op == "enable" then
		Studio:SetPluginEnabled(a.asset, a.enabled)
	elseif a.op == "uninstall" then
		Studio:UninstallPlugin(a.asset)
	elseif a.op == "folder" then
		plugin:GetPluginComponent("Actions"):ActivateAsync({ DataModel = "Standalone", PluginId = "PluginManagement", Category = "Actions", ItemId = "OpenLocalPluginsFolder" })
	elseif a.op == "autoUpdate" then
		game:GetService("PluginManagementService"):SetAutoUpdate(a.asset, a.enabled)
	elseif a.op == "permission" then
		-- SetPluginPermission: flip one entry of GetPermissions and write the list back.
		local id = tostring(a.asset)
		local list = Permissions:GetPermissions(id)
		local p = list[a.index]
		list[a.index] = { Type = p.Type, Data = { Allowed = not (p.Data and p.Data.Allowed), Domain = p.Data and p.Data.Domain } }
		Permissions:SetPermissions(id, list)
	elseif a.op == "revoke" then
		local ok, result = pcall(Permissions.RemoveFileAccessGrantAsync, Permissions, a.plugin, a.path)
		if not ok then
			warn(`Failed to remove plugin file access grant: {result}`)
			return finish()
		end
	end
	for _, p in a.plugins or {} do
		-- UpdateAllPlugins dispatches UpdatePlugin separately for each pending asset.
		-- Its pcall contains just that install, so one error leaves the others running.
		local asset, version = p[1], p[2]
		if Studio:IsPluginUpToDate(asset, version) then continue end
		local function status(value, current)
			local change = { asset = asset, version = version, status = value, current = current }
			event(H:JSONEncode({ PluginManagement = H:JSONEncode(change) }))
		end
		status("Updating", false)
		local ok = pcall(Studio.TryInstallPlugin, Studio, asset, version)
		status(if ok then "Success" else "Error", Studio:IsPluginUpToDate(asset, version))
	end
	if management ~= state then return finish() end
	-- PermissionsChanged only reloads grants and permissions. Do not lose a pending
	-- MultiGetPluginInfoRequest to a newer permission notification.
	local permissionsOnly = a.op == "permissions" or a.op == "permission" or a.op == "revoke"
	if permissionsOnly and state.loading then
		state.dirty = true
		return finish()
	end
	state.loading, state.dirty = not permissionsOnly, false
	state.revision += 1
	local revision = state.revision
	local function stale() return management ~= state or state.revision ~= revision end
	local grants, locals, cloud, ids = {}, {}, {}, {}
	if vfs then
		-- GetAllFileAccessGrants ignores superseded responses and retains the last success.
		local ok, result = pcall(Permissions.GetFileAccessGrantsAsync, Permissions)
		if stale() then return finish() end
		if ok then state.grants = result else warn(`Failed to load plugin file access grants: {result}`) end
		for _, g in state.grants or {} do
			local asset = tonumber(g.AssetId)
			local key = if asset == -2 then g.PluginId else tostring(asset)
			if not grants[key] then
				grants[key] = {}
				if asset == -2 then
					local path = string.gsub(if string.sub(g.PluginId, 1, 5) == "user_" then string.sub(g.PluginId, 6) else g.PluginId, "\\", "/")
					table.insert(locals, { id = g.PluginId, name = string.match(path, "([^/]+)$") or g.PluginId, grants = grants[key] })
				end
			end
			table.insert(grants[key], { plugin = g.PluginId, path = g.Path, real = g.RealPath, mode = g.AccessMode.Name })
		end
	end
	for id, d in H:JSONDecode(Studio.InstalledPluginData) do
		local permissions = {}
		for _, p in Permissions:GetPermissions(id) do
			table.insert(permissions, { type = p.Type, allowed = p.Data ~= nil and p.Data.Allowed == true, domain = p.Data and p.Data.Domain })
		end
		cloud[id] = { id = tonumber(id), enabled = d.Enabled ~= false, moderated = d.Moderated == true, autoUpdate = d.AutoUpdate == true, permissions = permissions, grants = grants[id] or {} }
		if not permissionsOnly then table.insert(ids, id) end
	end
	local dates
	local function loadPage(batch)
		local ok, page = pcall(get, "https://develop.roblox.com/v1/plugins?pluginIds=" .. table.concat(batch, ","))
		for _, info in if ok then page.data else {} do
			local p = cloud[tostring(info.id)]
			p.name, p.description, p.latest = info.name, info.description, info.versionId
			p.current = Studio:IsPluginUpToDate(p.id, info.versionId)
			if not dates then
				local t = Instance.new("LocalizationTable")
				t:SetEntryValue("date", "", "", "en-us", "{date:shortdate}")
				dates = t:GetTranslator(Studio.StudioLocaleId)
			end
			local stamp = DateTime.fromIsoDate((string.gsub(info.updated, "%.%d+", "")))
			p.updated = stamp and dates:FormatByKey("date", { date = stamp.UnixTimestamp })
		end
	end
	-- MultiGetPluginInfoRequest removes the tail down to index 50 inclusive.
	if #ids > 50 then
		while #ids >= 50 and not stale() do
			local batch = {}
			for _ = #ids, math.max(50, #ids - 49), -1 do table.insert(batch, table.remove(ids)) end
			loadPage(batch)
		end
	end
	if #ids > 0 and not stale() then loadPage(ids) end
	if stale() then return finish() end
	local list = {}
	for _, p in cloud do
		table.insert(list, p)
	end
	local data = { vfs = vfs, cloud = list, ["local"] = locals }
	data.asset_creation = game:GetEngineFeature("EnableCreateAssetAsyncPluginPermissions")
	if #list > 0 and not permissionsOnly then
		data.base = game:GetService("ContentProvider").BaseUrl
		local ok, policy = pcall(function() return game:GetService("PluginPolicyService"):GetPluginPolicy("Toolbox") end)
		if ok and policy then data.marketplace = policy.CreatorMarketplaceWebUrl end
	end
	if stale() then return finish() end
	state.loading = false
	finish(data)
	if state.dirty then handlers.pluginManagement(0, '{"op":"permissions"}', "") end
	if permissionsOnly then return end
	-- FetchMarketplaceAssetInfo starts creator lookups independently of displaying the list.
	local function fetch(id)
		local market = game:GetService("MarketplaceService")
		for attempt = 1, 8 do
			local ok, product = pcall(market.GetProductInfoAsync, market, id)
			if ok and product and product.Creator then
				pending[id] = true
				local creator = { asset = id, creator = product.Creator.Name, creatorId = product.Creator.Id }
				event(H:JSONEncode({ PluginManagement = H:JSONEncode(creator) }))
				return
			end
			if attempt < 8 then task.wait(0.5 + 2 * attempt + (2 * math.random() - 1)) end
		end
		pending[id] = nil
	end
	for id, job in pending do
		if not cloud[tostring(id)] then
			if type(job) == "thread" then task.cancel(job) end
			pending[id] = nil
		end
	end
	for _, p in list do
		if p.latest and not pending[p.id] then pending[p.id] = task.defer(fetch, p.id) end
	end
end)

-- Ribbon/useWindowTitle: the title bar shows WindowChromeController's title.
task.spawn(function()
	-- Headless knows the file from Open and Save As. The title can also name an open script.
	if api.headless or api.test or not plugin then return end
	local chrome = plugin:GetPluginComponent("WindowChromeController")
	local last
	local function title(value)
		if value == last then return end
		last = value
		event(H:JSONEncode({ WindowTitle = value }))
	end
	chrome.WindowTitleChanged:Connect(title)
	local initial = chrome:GetWindowTitleAsync()
	if last == nil then title(initial) end
end)

-- Ribbon/Components/ControlsView writes a choice back by its index in Values, and a
-- checkbox or spinbox as its value.
serve("ribbonSet", function(request, a)
	local uri = settingUri(a.key)
	local settings = plugin:GetPluginComponent("Settings")
	local setting = settings:GetAsync({ uri })[1]
	local values = setting.Values
	for index, value in values or {} do
		local action = type(value) == "table" and value.Action
		local chosen = if a.key == "RunTools/TestMode" or a.key == "BuilderTools/DraggerMode" then
			setting.Enabled ~= false and setting.Visible ~= false and value.Visible ~= false and value.Id == a.option
		else action and handlers._studioRef(action) == a.option
		if chosen then
			settings:SetNumberAsync(uri, index - 1)
			break
		end
	end
	if values then
	elseif a.option == "true" or a.option == "false" then
		settings:SetBoolAsync(uri, a.option == "true")
	elseif tonumber(a.option) then
		settings:SetNumberAsync(uri, tonumber(a.option))
	end
	local states = {}
	local changed = ribbonSetting(a.key, settings:GetAsync({ uri })[1], states)
	reply(request, { RibbonCatalog = { actions = {}, settings = { changed }, states = states } })
end)

-- McpPermissionsPage owns all six subscriptions until the page unmounts. Its two tabs
-- stay mounted together, even when only one is visible.
-- SetUpMCPServerAsync is not called: it rewrites %LOCALAPPDATA%\Roblox\mcp.bat to start StudioMCP.exe
-- from the running exe's folder. Its answer is the exe's fixed table (rva 0x258a350), shown as
-- resolveCodeBlocks shows it: JsonEncodeAsync with the indent halved, and extractCommand.
do
	local active
	-- getConfigFilePathAsync: the first indicator that exists names the config file (else itself).
	local function config(app, e)
		for _, p in e[4] do
			local found, yes = pcall(function()
				return app:QuickConnectFileExistsAsync(p[1])
			end)
			if found and yes == true then
				return p[2] or p[1]
			end
		end
		return nil
	end
	-- McpPermissionsPage: PermissionsBridge's getters, run together as its limited(8)
	-- promises are. `load` reads what useAgentPermissions loads for a creator ("user" adds
	-- Default and account grants); `universe` is readExperience. Each `accepted` joins the
	-- scopes' GetAccepted* lists; `seq` comes back so a superseded load is dropped.
	local bridge
	local all = handlers._all
	local function grant(accepted, domains, preset)
		local scopes = { "open-cloud", "script-capability" }
		if game:GetEngineFeature("StudioAssistantPermissionsForFeatures") then
			table.insert(scopes, "feature-permission")
		end
		local jobs = { domains, preset }
		for _, scope in scopes do
			table.insert(jobs, function()
				return accepted(scope)
			end)
		end
		local r, keys = all(jobs), {}
		for i, v in r do
			if not v[1] then
				error(v[2], 0)
			end
			if i > 2 then
				table.move(v[2], 1, #v[2], #keys + 1, keys)
			end
		end
		return { accepted = keys, domains = r[1][2], preset = r[2][2] }
	end
	local function readRequests()
		local ok, allowed = pcall(function()
			return bridge:GetAllowPermissionRequestsAsync()
		end)
		if not ok then
			warn(("Background agents permissions failed to load the permission requests setting: %s"):format(tostring(allowed)))
			return nil
		end
		return allowed
	end
	-- useAgentPermissions.runPlan waits for both account-wide writes before
	-- starting the experience and request changes. False means not persisted.
	local function persist(jobs)
		local saved = true
		for first = 1, #jobs, 8 do
			local batch = table.move(jobs, first, math.min(first + 7, #jobs), 1, {})
			for _, result in all(batch) do
				if not result[1] or not result[2] then
					saved = false
				end
			end
		end
		return saved
	end
	local function savePermissions(plan)
		local jobs = {}
		if plan.account then
			table.insert(jobs, function()
				return bridge:SavePermissionsForAccountAsync(plan.account.keys, {})
			end)
		end
		if plan.default then
			table.insert(jobs, function()
				return bridge:SavePermissionsForDefaultAsync(plan.default.keys, plan.default.domains or {})
			end)
		end
		if not persist(jobs) then
			return false
		end
		table.clear(jobs)
		for _, entry in plan.writes do
			local id, change = entry[1], entry[2]
			table.insert(jobs, function()
				return bridge:SavePermissionsForUniverseAsync(id, change.keys, change.domains or {})
			end)
		end
		for _, id in plan.resets do
			table.insert(jobs, function()
				return bridge:ResetPermissionsForUniverseAsync(id)
			end)
		end
		if plan.requests ~= nil then
			table.insert(jobs, function()
				return bridge:SetAllowPermissionRequestsAsync(plan.requests)
			end)
		end
		return persist(jobs)
	end
	-- useAgentFileAccess uses PermissionsService grants, independently of Save.
	-- Only StudioService prompts can add access, and they choose the real path.
	local function fileAccess(request, op)
		local hooks = active
		local out = { session = op.session, read = op.read, remove = op.remove, add = op.add }
		local ok, err = pcall(function()
			assert(game:GetEngineFeature("VirtualFileSystemAgentGrants"))
			if op.read then
				if not hooks.files then
					pcall(function()
						hooks.files = Permissions.PermissionsChanged:Connect(function()
							if hooks == active then
								event(H:JSONEncode({ Mcp = { perms = { fileAccess = { changed = true } } } }))
							end
						end)
					end)
				end
				out.grants = {}
				for _, g in Permissions:GetAgentFileAccessGrantsAsync() do
					table.insert(out.grants, { path = g.Path, real = g.RealPath, plugin = g.PluginId })
				end
			elseif op.remove then
				out.persisted = Permissions:RemoveFileAccessGrantAsync(op.plugin, op.remove)
			elseif op.add then
				assert(game:GetEngineFeature("VirtualFileSystemAgentGrantsStartPage"))
				local mode = Enum.VirtualFileAccessMode.ReadWrite
				local id = H:GenerateGUID(false)
				if op.add == "files" then
					out.accepted = Studio:PromptAccessFilesAsync(op.reason, "Files/" .. id, { AccessMode = mode, Multiselect = true }) ~= nil
				elseif op.add == "directory" then
					out.accepted = Studio:PromptAccessDirectoryAsync(op.reason, "Directories/" .. id, { AccessMode = mode }) ~= nil
				end
			end
		end)
		if not ok then
			out.failed = true
			out.error = tostring(err)
		end
		reply(request, { Mcp = { perms = { fileAccess = out } } })
	end
	local function perms(request, p)
		if p.fileAccess then
			return fileAccess(request, p.fileAccess)
		end
		bridge = bridge or plugin:GetPluginComponent("AssistantPermissionsBridge")
		if p.save then
			local saved = savePermissions(p.save)
			return reply(request, { Mcp = { perms = { saved = saved, seq = p.seq } } })
		end
		if p.requests then
			return reply(request, { Mcp = { perms = { retry = true, seq = p.seq, requests = readRequests() } } })
		end
		if p.universe then
			local id = p.universe
			local ok, out = pcall(function()
				if not (p.owned or bridge:CanManageUniverseAsync(id)) then
					return { canManage = false }
				elseif not bridge:HasOwnPermissionsForUniverseAsync(id) then
					return { canManage = true }
				end
				return {
					canManage = true,
					grant = grant(function(scope)
						return bridge:GetAcceptedPermissionsForUniverseAsync(id, scope)
					end, function()
						return bridge:GetAllowedHttpDomainsForUniverseAsync(id)
					end, function()
						return bridge:GetSelectedPresetForUniverseAsync(id)
					end),
				}
			end)
			if not ok then
				warn(("Background agents permissions failed to load experience %s: %s"):format(tostring(id), tostring(out)))
				out = {}
			end
			out.universe, out.status = id, if ok then "ready" else "failed"
			out.seq, out.version = p.seq, p.version
			return reply(request, { Mcp = { perms = out } })
		end
		local hooks = active
		if not hooks.grants then
			pcall(function()
				-- useAgentPermissions accumulates scopes until its deferred flush.
				local pending
				hooks.grants = bridge.PermissionsChanged:Connect(function(scope, id)
					if not pending then
						pending = {}
						task.defer(function()
							if hooks == active then
								event(H:JSONEncode({ Mcp = { perms = { changed = pending } } }))
							end
							pending = nil
						end)
					end
					if scope == "default" or scope == "account" or scope == "permissionRequests" then
						pending[scope] = true
					elseif scope == "universe" and type(id) == "number" and id > 0 then
						pending[tostring(id)] = true
					else
						pending.all = true
					end
				end)
			end)
		end
		local refresh = p.refresh
		local out = { seq = p.seq, refresh = refresh }
		local jobs = {}
		if not refresh then
			out.hideNetwork = select(2, pcall(game.DefineFastFlag, game, "StudioAssistantPermissionsHideNetwork", false)) == true
			out.files = game:GetEngineFeature("VirtualFileSystemAgentGrants")
			out.addFiles = game:GetEngineFeature("VirtualFileSystemAgentGrantsStartPage")
			out.presets = {}
			table.insert(jobs, function()
				out.available = bridge:GetAvailablePermissionsForDefaultAsync()
			end)
			for level, id in { readonly = "safe", balanced = "balanced", permissive = "full-access" } do
				table.insert(jobs, function()
					out.presets[level] = bridge:GetPresetPermissionsForDefaultAsync(id)
				end)
			end
		end
		if p.load == "user" or (refresh and refresh.default) then
			table.insert(jobs, function()
				out.default = grant(function(scope)
					return bridge:GetAcceptedPermissionsForDefaultAsync(scope)
				end, function()
					return bridge:GetAllowedHttpDomainsForDefaultAsync()
				end, function()
					return bridge:GetSelectedPresetForDefaultAsync()
				end)
			end)
		end
		if p.load == "user" or (refresh and refresh.account) then
			table.insert(jobs, function()
				out.account = grant(function(scope)
					return bridge:GetAcceptedPermissionsForAccountAsync(scope)
				end, function()
					return {}
				end, function()
					return nil
				end)
			end)
		end
		if not refresh or refresh.permissionRequests then
			table.insert(jobs, function()
				out.requests = readRequests()
			end)
		end
		for _, v in all(jobs) do
			if not v[1] then
				warn(("Background agents permissions failed to load: %s"):format(tostring(v[2])))
				out.failed = true
			end
		end
		reply(request, { Mcp = { perms = out } })
	end
	serve("mcp", function(request, a)
		if a.close then
			local old = active
			active = nil
			if old then
				for _, connection in old do
					connection:Disconnect()
				end
			end
			return reply(request, { Mcp = {} })
		end
		active = active or {}
		local hooks = active
		if a.perms then
			return perms(request, a.perms)
		end
		local settings = plugin:GetPluginComponent("Settings")
		local function setting(item, v)
			return { Mcp = { settings = { [item] = if v then { Value = v.Value, Enabled = v.Enabled, Tooltip = v.Tooltip } else false } } }
		end
		local function read(uri)
			local ok, v = pcall(function()
				return settings:GetAsync({ uri })[1]
			end)
			return if ok then v else nil
		end
		if a.set then
			local ok, err = pcall(function()
				settings:SetBoolAsync(settingUri("Assistant/" .. a.set), a.value)
			end)
			if not ok then
				local what = if a.set == "MCPServerEnabled" then "the Studio MCP server" else "MCP data access"
				warn(("Couldn't turn %s %s: %s"):format(what, if a.value then "on" else "off", tostring(err)))
			end
			return reply(request, { Mcp = { failed = if ok or hooks ~= active then nil else a.set } })
		elseif a.read then
			local value = read(settingUri("Assistant/" .. a.read))
			return reply(request, if hooks == active then setting(a.read, value) else { Mcp = {} })
		end
		-- useMcpServer.subscribe: bind before the first read, which loses to a newer signal.
		local function subscribe(item)
			local uri = settingUri("Assistant/" .. item)
			local updated = false
			local function publish(value)
				if hooks == active then
					event(H:JSONEncode(setting(item, value)))
				end
			end
			local ok = pcall(function()
				local signal = settings:BindAsync(uri)
				if hooks == active then
					hooks[item] = signal:Connect(function(value)
						updated = true
						publish(value)
					end)
				end
			end)
			if ok and hooks == active then
				local value = read(uri)
				if not updated then
					publish(value)
				end
			end
		end
		for _, item in { "MCPStatus", "MCPActiveClientCount", "MCPServerEnabled", "MCPDataAccessEnabled" } do
			task.spawn(subscribe, item)
		end
		local docs = if pcall(game.DefineFastString, game, "MCPDocsUrl", a.open) then game:GetFastString("MCPDocsUrl") else a.open
		reply(request, { Mcp = { docs = docs } })
		-- The Roblox_Studio server of SetUpMCPServerAsync's table, and QuickConnectConfig's entries by
		-- label: id, label, where a config names the server (a JSON key, codex's TOML header, or
		-- "command" for Claude Code's command row) and each indicator path with its config file.
		local args = { "/c", "cd /d %LOCALAPPDATA%\\Roblox && .\\mcp.bat" }
		local clients = {
			{ "antigravity", "Antigravity", "mcpServers", { { "~/.gemini/config/mcp_config.json" } } },
			{ "codex", "ChatGPT (codex)", "toml", { { "~/.codex/tmp", "~/.codex/config.toml" }, { "%CODEX_HOME%\\tmp", "%CODEX_HOME%\\config.toml" } } },
			{ "claude_code", "Claude Code CLI", "command", { { "~/.claude.json" }, { "%CLAUDE_CONFIG_DIR%\\.claude.json" } } },
			{ "claude_desktop", "Claude Desktop", "mcpServers", {
				{ "~/Library/Application Support/Claude/claude_desktop_config.json" },
				{ "%LOCALAPPDATA%\\Packages\\Claude_*\\LocalCache\\Roaming\\Claude\\claude_desktop_config.json" },
			} },
			{ "cursor", "Cursor", "mcpServers", { { "~/.cursor", "~/.cursor/mcp.json" } } },
			{ "vscode", "Visual Studio Code", "servers", {
				{ "~/Library/Application Support/Code/User", "~/Library/Application Support/Code/User/mcp.json" },
				{ "%APPDATA%\\Code\\User", "%APPDATA%\\Code\\User\\mcp.json" },
			} },
		}
		api.trace("mcp encode")
		local app = plugin:GetPluginComponent("AssistantApplication")
		local ok, json = pcall(function()
			return app:JsonEncodeAsync({ mcpServers = { Roblox_Studio = { command = "cmd.exe", args = args } } }, true)
		end)
		api.trace("mcp encoded")
		if hooks ~= active then return end
		local setup = if ok and type(json) == "string" then { json = (json:gsub("    ", "  ")), startup = "cmd.exe " .. table.concat(args, " ") } else { problem = tostring(json) }
		event(H:JSONEncode({ Mcp = { setup = setup } }))
		-- QuickConnectSection: each entry whose indicator exists; a toggle is on when its config names
		-- the server, Claude Code's row is formatCommand (extractCommand quotes each part).
		local quick = {}
		for _, e in clients do
			if hooks ~= active then return end
			local checked, row = pcall(function()
				local path = config(app, e)
				if not path or e[3] == "command" then
					return path and { id = e[1], label = e[2], command = 'claude mcp add  --transport stdio Roblox_Studio -- "cmd.exe" "' .. table.concat(args, '" "') .. '"' }
				end
				local read, text = pcall(function()
					return app:QuickConnectReadFileAsync(path)
				end)
				local on = false
				if read and text and text ~= "" then
					if e[3] == "toml" then
						on = text:find("[mcp_servers.Roblox_Studio]", 1, true) ~= nil
					else
						local t = app:JsonDecodeAsync(text)
						on = type(t) == "table" and type(t[e[3]]) == "table" and t[e[3]].Roblox_Studio ~= nil
					end
				end
				return { id = e[1], label = e[2], enabled = on }
			end)
			if not checked then
				warn(("Couldn't check whether %s has the Studio MCP server: %s"):format(e[2], tostring(row)))
			elseif row then
				table.insert(quick, row)
			end
		end
		if hooks == active then
			event(H:JSONEncode({ Mcp = { quick = quick } }))
		end
	end)
end

-- ExplorerPlugin uses StudioUri.fromAction and the current document's Actions
-- component. The Rust shell owns menu order, grouping, layout and interaction.
function handlers._explorerUri(id)
	local command, boundary, model = id:match("^(.*)\31(%d+):(.+)$")
	if command then
		local n = tonumber(boundary)
		for source, prefix in PREFIX do
			if command:sub(1, #prefix) == prefix then
				return { DataModel = model, PluginType = source, PluginId = command:sub(#prefix + 1, n), Category = "Actions", ItemId = command:sub(n + 2) }
			end
		end
	end
	local base, dataModel = id:match("^(.*)\31(%a+)$")
	local owner, item = (base or id):match("^([^/]+)/(.+)$")
	if id == "PackageTools/ConvertToPackage" and pcall(game.GetFastFlag, game, "UnifyModelPackagePublish3") then
		item = "DEPRECATED_ConvertToPackage"
	end
	return { DataModel = dataModel or "Standalone", PluginId = owner, Category = "Actions", ItemId = item }
end

serve("addPlayers", function(request, n)
	game:GetService("StudioTestService"):AddPlayers(n)
	reply(request, "ExplorerActivated", true)
end)

local pasteBy = 0
serve("explorerActions", function(request, a)
	if a.invoke then
		if a.invoke == "TextDocumentAssetEditor/EditInstance" then
			if handlers._editText then handlers._editText() end
		elseif a.invoke == "TextDocumentAssetEditor/UploadToAsset" then
			if handlers._uploadText then handlers._uploadText() end
		-- Studio offers no Ungroup with the Workspace selected; run all the same, it empties the
		-- Workspace, and Undo does not bring it back.
		elseif a.invoke ~= "BuilderTools/Ungroup" or not table.find(game:GetService("Selection"):Get(), workspace) then
			local actions, uri = plugin:GetPluginComponent("Actions"), handlers._explorerUri(a.invoke)
			-- Paste turns on a moment after the first copy. Typed sooner, it waits for that.
			if a.invoke == "Common/Copy" or a.invoke == "Common/Cut" then
				pasteBy = os.clock() + 1
			elseif a.invoke:find("Paste") then
				while os.clock() < pasteBy and not actions:GetAsync({ uri })[1].Enabled do task.wait() end
			elseif a.invoke:find("^BuilderTools/Insert/UI") then
				-- The corner put in last is selected; Studio then refuses the stroke that comes next.
				local into = game:GetService("Selection"):Get()
				for i, v in into do
					if v:IsA("UIComponent") then into[i] = v.Parent end
				end
				game:GetService("Selection"):Set(into)
			end
			handlers._making = a.invoke ~= "Common/Copy" and not a.invoke:find("^Common/Select")
			if handlers._making then
				handlers._dragSettle()
				api.prepareRecording(History)
			end
			if a.invoke ~= "BuilderTools/NegateSelection" then
				-- The call returns before the action is done. The keys typed meanwhile are for what it selects.
				local done, limit = false, os.clock() + 1.5
				local heard = game:GetService("Selection").SelectionChanged:Once(function()
					done = true
				end)
				actions:ActivateAsync(uri)
				repeat
					task.wait()
				until done or os.clock() > limit
				heard:Disconnect()
			else
				-- The transparency follows some steps after Studio's recording. It belongs to it, and
				-- would be a step of its own once a command runs.
				local by, late = os.clock() + 1, false
				local change = game.ItemChanged:Connect(function(_, property)
					late = late or property == "Transparency"
				end)
				actions:ActivateAsync(uri)
				while not late and os.clock() < by do
					task.wait()
				end
				change:Disconnect()
				local _, last = History:GetCanUndo()
				local recording = late and History:TryBeginRecording(last)
				if recording then
					History:FinishRecording(recording, Enum.FinishRecordingOperation.Append)
				end
			end
			handlers._making = nil
		end
		return reply(request, "ExplorerActivated", true)
	end
	-- ExplorerPlugin/Src/Host/Contexts/StudioSettingsContextProvider.
	if a.setting then
		local insert = plugin:GetPluginComponent("InsertObjectSettings")
		if a.setting == "IncrementNames" then
			insert:SetIncrementNamesAsync(a.value)
		elseif a.setting == "SelectOnInsertion" then
			insert:SetSelectOnInsertionAsync(a.value)
		else
			plugin:SetSetting(a.setting, a.value)
		end
		return reply(request, "ExplorerActivated")
	end
end)

-- Only menu reads follow the displayed DataModel. Settings and shared action
-- activation stay on the document plugin.
local menuWatch
serve("explorerMenu", function(request, a)
	if #a.actions == 0 then
		local watch = menuWatch
		menuWatch = nil
		if watch then
			for _, link in watch.links do link:Disconnect() end
		end
		return send(request, "null", false)
	end
	-- The process of a test has no plugin; its items come with the question.
	local actions = not a.items and plugin:GetPluginComponent("Actions")
	local uris, requested = {}, {}
	for i, id in a.actions do
		local u = handlers._explorerUri(id)
		uris[i] = u
		requested[u.PluginId .. "/" .. u.ItemId] = id
	end
	-- useShowContextMenu subscribes before GetAsync. Use the same batch
	-- form as Ribbon.ControlSignalStore and coalesce until the next read.
	if actions and a.watch and not menuWatch then
		local watch = { links = {} }
		menuWatch = watch
		local ok, signals = pcall(function() return actions:MultiBindToChangedAsync(uris, true) end)
		if menuWatch ~= watch then return send(request, "null", false) end
		if ok then
			local function changed()
				if menuWatch ~= watch or watch.dirty then return end
				watch.dirty = true
				event(H:JSONEncode("ExplorerActionsChanged"))
			end
			for _, signal in signals do table.insert(watch.links, signal:Connect(changed)) end
		else
			-- A failed subscription must not suppress the initial menu.
			menuWatch = nil
			warn(signals)
		end
	elseif actions and a.watch then
		menuWatch.dirty = false
	end
	-- createStudioGuestContextMenuActions checks the current selection even
	-- when its parents have not been loaded into the visible Explorer tree.
	local scope = { services = false, objects = false }
	local zoom, debugPlugins = false, false
	for _, v in game:GetService("Selection"):Get() do
		local parent = v.Parent
		if parent and parent:IsA("DataModel") then scope.services = true else scope.objects = true end
		zoom = zoom or v:IsA("Model") or v:IsA("BasePart") or v:IsA("Attachment")
		debugPlugins = debugPlugins or v:IsA("PluginDebugService")
		if scope.services and scope.objects and zoom and debugPlugins then break end
	end
	-- GetAsync omits unavailable actions. Positional pairing would attach
	-- every subsequent label and shortcut to a different command.
	local items = a.items or {}
	for _, state in actions and actions:GetAsync(uris) or {} do
		local u = state.Uri
		local id = u and requested[u.PluginId .. "/" .. u.ItemId]
		if id and state.Exists and u.PluginId ~= "Reimport"
			and (id ~= "BuilderTools/ZoomExtents" or zoom)
			and (id ~= "PluginDebugging/SaveAndReloadAllDebuggablePlugins" or debugPlugins)
		then
			table.insert(items, {
				action = id,
				text = state.Text or "",
				shortcut = tostring((state.Shortcuts or {})[1] or ""),
				enabled = state.Enabled == true,
				checked = state.Checked == true,
			})
		end
	end
	handlers._reimportActions(requested, items)
	local document = handlers._uploadableText and handlers._uploadableText()
	if document then scope.runtime_text = idOf(document) end
	local flags = {}
	for _, name in a.flags do
		local feature = name:match("^GetEngineFeature/(.+)$")
		local ok, enabled = pcall(function()
			if feature then return game:GetEngineFeature(feature) end
			return game:GetFastFlag(name)
		end)
		if ok and enabled then table.insert(flags, name) end
	end
	reply(request, { ExplorerMenu = { items = items, flags = flags, scope = scope } })
end)

-- createGuestSearching.onGameDescendantAdded also watches branches that have never been opened.
do
	local function matches(roots, filter, instance)
		local root = instance
		while root and root.Parent ~= game do root = root.Parent end
		return roots[root] and filter:InstancePassesFilter(instance)
	end
	handlers._explorerMatch = function(...)
		local ok, matched = pcall(matches, ...)
		return ok and matched
	end
end

-- ExplorerPlugin/Util/localizeInt uses the engine's number grouping without its decimals. The table
-- is made anew each time as there: a translator kept without it stops working once it is collected.
handlers._explorerCount = function(count)
	local locale = game:GetService("LocalizationService").RobloxLocaleId
	local numbers = Instance.new("LocalizationTable")
	numbers:SetEntries({ { Key = "translatedNumber", Source = "{1:num}", Values = { [locale] = "{1:num}" } } })
	return numbers:GetTranslator(locale):FormatByKey("translatedNumber", { count }):sub(1, -4)
end

-- ExplorerPlugin/Fields. Read only instances whose rows the shell has displayed.
do
	local function flag(name)
		local ok, value = pcall(game.GetFastFlag, game, name)
		if ok then return value end
		return game:DefineFastFlag(name, false)
	end
	-- Src/Guest/createLiveSyncStatusWatcher is used only without InstanceFileSyncService.
	local function watchLiveSync(watched)
		local known, enabled = pcall(game.GetFastFlag, game, "Collab6803")
		if not (known and enabled) then return end
		local service = game:GetService("LiveSyncService")
		local function refresh(instance, _, initial)
			local row = watched[instance]
			if not row or (initial and not service.HasSyncedInstances) then return end
			local synced, message = service:GetSyncState(instance)
			if synced or not initial then
				event(H:JSONEncode({ ExplorerDecoration = { LiveSync = {
					id = row.id, synced = synced, message = message,
				} } }))
			end
		end
		service.SyncStatusChanged:Connect(refresh)
		return refresh
	end
	-- Src/Guest/createInstanceFileSyncStatusWatcher subscribes once per document.
	local function watchSync(watched)
		if not flag("LDP811UseInstanceFileSyncService2")
			or not game:GetEngineFeature("Collab7848InstanceFileSyncServiceEnabled")
			or not game:GetEngineFeature("LDP795InstanceFileSyncServiceGetTooltip") then
			return watchLiveSync(watched)
		end
		local service = game:GetService("InstanceFileSyncService")
		local ancestor = flag("LDP793AncestorErroredIcon2") and game:GetEngineFeature("LDP796StatusAncestorErrored")
		local replicate = game:GetEngineFeature("LDP884ReplicateTCSyncStatus")
		local function refresh(instance, status, initial)
			local id = watched[instance] and watched[instance].id
			if not id or objs[id] ~= instance then return end
			status = status or service:GetStatus(instance)
			local tooltip, collaborators
			if status ~= Enum.InstanceFileSyncStatus.NotSynced then
				tooltip = service:GetTooltip(instance)
			elseif replicate then
				for _, c in service:GetSyncingCollaborators(instance) or {} do
					collaborators = collaborators or {}
					table.insert(collaborators, { c.Status.Name, c.Player.DisplayName })
				end
			end
			if initial and status == Enum.InstanceFileSyncStatus.NotSynced and not collaborators then return end
			event(H:JSONEncode({ ExplorerDecoration = { FileSync = {
				id = id, status = status.Name, tooltip = tooltip, ancestor_icon = ancestor, collaborators = collaborators,
			} } }))
		end
		service.StatusChanged:Connect(refresh)
		if replicate then service.SyncingCollaboratorsChanged:Connect(function(instance) refresh(instance) end) end
		return refresh
	end
	-- PackageOverrideStatus watches the outermost package containing the row. Share
	-- PackageService signals between rows and resolve each changed identity just once.
	local function watchOverrides(watched)
		if not game:GetEngineFeature("ExplorerPackageOverrideTracking") then return end
		local service = game:GetService("PackageService")
		local ok, direct = pcall(game.GetFastFlag, game, "InstanceRegistryServiceGetIdentity")
		local registry = ok and direct and game:GetService("InstanceRegistryService")
		local minor = { Name = true, Parent = true, CFrame = true, Position = true, Rotation = true,
			Orientation = true, WorldPivot = true, WorldPivotData = true, Origin = true }
		local function status(instance, change, properties, initial)
			local row = watched[instance]
			if not row or objs[row.id] ~= instance then return end
			if change and instance == row.scope then
				local major = false
				for _, name in properties do
					if not minor[name] then major = true break end
				end
				if not major then change = nil end
			end
			if change or not initial then
				event(H:JSONEncode({ ExplorerDecoration = { PackageOverride = { id = row.id, change = change and change.Name } } }))
			end
		end
		local function changed(scope, identity, change, properties)
			local instance = identity:ResolveInstance(scope)
			if watched[instance] and watched[instance].scope == scope then status(instance, change, properties) end
		end
		service.OverrideStateChanged:Connect(changed)
		service.OverridesCleared:Connect(changed)
		local function recompute(instance, initial)
			local row = watched[instance]
			if not row then return end
			local scope, ancestor = nil, instance
			while ancestor do
				if ancestor:FindFirstChildOfClass("PackageLink") then scope = ancestor end
				ancestor = ancestor.Parent
			end
			if not initial and row.scope == scope then return end
			row.scope = scope
			local overrides = scope and service:GetOverrides(scope)
			local identity
			if overrides then
				if registry then
					identity = registry:GetIdentity(scope, instance)
				else
					for _, candidate in overrides:GetIdentities() do
						if candidate:ResolveInstance(scope) == instance then identity = candidate break end
					end
				end
			end
			if identity then
				status(instance, overrides:GetChangeType(identity), overrides:GetPropertyNames(identity), initial)
			elseif not initial then
				status(instance)
			end
		end
		local function invalidate()
			for instance in watched do recompute(instance) end
		end
		game.DescendantAdded:Connect(function(item)
			if item:IsA("PackageLink") then invalidate() end
		end)
		game.DescendantRemoving:Connect(function(item)
			if item:IsA("PackageLink") then task.defer(invalidate) end
		end)
		return function(instance, links)
			links.ancestry = instance.AncestryChanged:Connect(function() recompute(instance) end)
			recompute(instance, true)
		end
	end
	-- PackageStatus.watchPackageStatus observes the first PackageLink on the row,
	-- deferring the Changed subscription for new children until after parenting.
	local function watchPackages(watched)
		local known, enabled = pcall(game.GetFastFlag, game, "LuaExplorerPackages")
		if not (known and enabled) then return end
		local overrides = watchOverrides(watched)
		local icons = flag("ExplorerPackageIconOverrides")
		local properties = { ModifiedState = true, HasNewVersion = true, AutoUpdate = true, Parent = true }
		return function(instance, row)
			local links = row.links
			if overrides then overrides(instance, links) end
			local function refresh(link)
				event(H:JSONEncode({ ExplorerDecoration = { Package = {
					parent = row.id, modified = link and link.ModifiedState, update = link and link.HasNewVersion or false,
					auto = link and link.AutoUpdate or false, overrides = icons,
				} } }))
			end
			local function connect(link)
				if watched[instance] ~= row then return end
				if link.Parent ~= instance then
					refresh(instance:FindFirstChildOfClass("PackageLink"))
					return
				end
				if links.package then links.package:Disconnect() end
				links.package = link.Changed:Connect(function(property)
					if not properties[property] then return end
					if link.Parent == instance then
						refresh(link)
					else
						links.package:Disconnect()
						links.package = nil
						refresh(nil)
					end
				end)
			end
			links.child = instance.ChildAdded:Connect(function(child)
				if child:IsA("PackageLink") then
					task.defer(connect, child)
					refresh(child)
				end
			end)
			local link = instance:FindFirstChildOfClass("PackageLink")
			if link then
				connect(link)
				refresh(link)
			end
		end
	end
	-- ReimportStatus.watch uses the StudioSdkService CrossPluginCommunication
	-- namespace. Subscribe once for the viewport, including providers added later.
	local function watchReimport(watched)
		local ok, enabled = pcall(game.GetFastFlag, game, "EnableReimport")
		if not (ok and enabled) then return end
		local known, watching = pcall(game.GetFastFlag, game, "ReimportFileWatcher")
		local files = known and watching
		if files and not game:GetService("RunService"):IsEdit() then return end
		local sdk = game:GetService("StudioSdkService")
		local function namespace()
			local base = sdk:FindFirstChild("CrossPluginCommunication")
			return base and base:FindFirstChild("CPC::Reimport")
		end
		local function update(row, initial)
			local status
			if row.progress then status = { Progress = row.progress }
			elseif row.isWatched then status = "Watched"
			elseif not files then status = "Idle" end
			if status or not initial then
				event(H:JSONEncode({ ExplorerDecoration = { Reimport = { id = row.id, status = status } } }))
			end
		end
		local function read(folder, name, instance)
			local callback = folder:FindFirstChild(name)
			if callback and callback:IsA("BindableFunction") then
				local success, value = pcall(callback.Invoke, callback, instance)
				if success then return value end
			end
		end
		local function initial(instance, row)
			if not files then return end
			row.isWatched, row.progress = handlers._reimportStatus(instance)
			if row.isWatched or row.progress then return update(row, true) end
			local folder = namespace()
			if not folder then return end
			-- Never yield the Explorer request on a cross-plugin callback.
			if row.lookup then task.cancel(row.lookup) end
			row.lookup = task.defer(function()
				local progress = read(folder, "GetProgress", instance)
				local watch = read(folder, "GetWatchStatus", instance)
				row.lookup = nil
				if watched[instance] ~= row then return end
				if progress and progress.isReimporting then row.progress = progress.progress or 0 end
				if watch then row.isWatched = watch.isWatched end
				update(row, true)
			end)
		end
		local function connect(item)
			if item.Parent ~= namespace() then return end
			if item:IsA("BindableEvent") then
				local progress = item.Name == "ProgressChanged"
				if not progress and not (files and item.Name == "WatchStatusChanged") then return end
				item.Event:Connect(function(instance, value)
					local row = watched[instance]
					if not row or not value then return end
					if progress then
						if value.isReimporting == nil then return end
						row.progress = if value.isReimporting then value.progress or 0 else nil
					else
						if value.isWatched == nil then return end
						row.isWatched = value.isWatched
					end
					update(row)
				end)
			elseif files and item:IsA("BindableFunction") and (item.Name == "GetProgress" or item.Name == "GetWatchStatus") then
				for instance, row in watched do initial(instance, row) end
			end
		end
		sdk.DescendantAdded:Connect(connect)
		local folder = namespace()
		if folder then
			for _, child in folder:GetChildren() do connect(child) end
		end
		return initial
	end
	-- NegateSelection.watchNegateSelection checks the first Highlight for each
	-- BasePart. Share one scan and one Enabled listener per Highlight across rows.
	local function watchNegation(watched)
		local ok, enabled = pcall(game.GetFastFlag, game, "SimCsgEnableNewStudioButtons")
		if not (ok and enabled) then return end
		local core = game:GetService("CoreGui")
		local name = "CsgNegateHighlightsContainer"
		local folder, links = nil, {}
		local function refresh()
			local values = {}
			if folder then
				for _, item in folder:GetChildren() do
					if item:IsA("Highlight") then
						local part = item.Adornee
						if watched[part] and values[part] == nil and part:IsA("BasePart") then
							values[part] = item.Enabled
						end
					end
				end
			end
			for instance, row in watched do
				if row.negated ~= values[instance] then
					row.negated = values[instance]
					event(H:JSONEncode({ ExplorerDecoration = { Negated = {
						id = row.id, enabled = row.negated,
					} } }))
				end
			end
		end
		local function watch(item)
			if item:IsA("Highlight") then
				links[item] = item:GetPropertyChangedSignal("Enabled"):Connect(refresh)
			end
		end
		local function attach(item)
			if item and (item.Name ~= name or not item:IsA("Folder")) then return end
			for _, link in links do link:Disconnect() end
			table.clear(links)
			folder = item
			if folder then
				for _, child in folder:GetChildren() do watch(child) end
				links.added = folder.ChildAdded:Connect(function(child)
					watch(child)
					refresh()
				end)
				links.removed = folder.ChildRemoved:Connect(function(child)
					if links[child] then
						links[child]:Disconnect()
						links[child] = nil
					end
					refresh()
				end)
			end
			refresh()
		end
		core.ChildAdded:Connect(attach)
		core.ChildRemoved:Connect(function(item)
			if item == folder then attach(nil) end
		end)
		attach(core:FindFirstChild(name))
		return function() if folder then refresh() end end
	end
	local function createWatcher()
		local watched = {}
		handlers._explorerRows = watched
		local sync = watchSync(watched)
		local packages = watchPackages(watched)
		local reimport = watchReimport(watched)
		local negate = watchNegation(watched)
		local avatars = flag("ExplorerAvatarIcons")
		local content = game:GetEngineFeature("ExplorerIconContent")
		local tint = game:GetEngineFeature("FolderIconTint")
		local watchAuthority = flag("BehaviorVisualState")
		event(H:JSONEncode({ ExplorerDecoration = { AvatarIcons = avatars } }))
		-- isAuroraDisabled reads one Workspace property shared by all AuroraScript rows.
		local function authorityChanged()
			local disabled = workspace.AuthorityMode ~= Enum.AuthorityMode.Server
			event(H:JSONEncode({ ExplorerDecoration = { AuroraDisabled = disabled } }))
		end
		-- createPropertiesWatcher and createChildrenWatcher (direct children only).
		local function watchIcon(instance, id, links)
			local prop, child
			if watchAuthority and instance:IsA("AuroraScript") then
				watchAuthority = false
				workspace:GetPropertyChangedSignal("AuthorityMode"):Connect(authorityChanged)
				authorityChanged()
			end
			local folder = instance:IsA("Folder")
			local custom = content and (folder or instance:IsA("Model"))
			local tinted = tint and folder
			if instance:IsA("BaseScript") then
				prop = "RunContext"
				-- ScriptState observes both RunContext and Disabled on the same row.
				local function disabledChanged()
					local current = objs[id]
					if current then
						event(H:JSONEncode({ ExplorerDecoration = { Disabled = { id = id, disabled = current.Disabled } } }))
					end
				end
				links.disabled = instance:GetPropertyChangedSignal("Disabled"):Connect(disabledChanged)
				if instance.Disabled then disabledChanged() end
			elseif instance:IsA("PackageLink") then prop = "AutoUpdate"
			elseif avatars and instance:IsA("Accessory") then prop = "AccessoryType"
			elseif avatars and instance.ClassName == "Model" then child = "Humanoid"
			elseif avatars and instance:IsA("Decal") then child = "WrapTextureTransfer"
			elseif not custom and not tinted then return end
			local function refresh(initial)
				-- Do not retain the instance through its own signal after eviction.
				local current = objs[id]
				if not current then return end
				local source
				if prop == "RunContext" then
					if current.RunContext == Enum.RunContext.Client then source = "ClientScript" end
				elseif prop == "AutoUpdate" then
					if current.AutoUpdate then source = "AutoUpdate" end
				elseif prop == "AccessoryType" then
					source = { Accessory = tostring(current.AccessoryType) }
				elseif child and current:FindFirstChildWhichIsA(child) then
					source = if child == "Humanoid" then "Avatar" else "Makeup"
				end
				local icon = custom and current.ExplorerIconContent
				local uri = if icon and icon.SourceType == Enum.ContentSourceType.Uri then icon.Uri else nil
				local rgb
				if tinted then
					local color = current.IconTint
					local h, s = color:ToHSV()
					if s > 0 then
						if uri then rgb = { color.R, color.G, color.B } else source = { TintedFolder = h } end
					end
				end
				if uri then source = { Custom = { uri = uri, tint = rgb } } end
				if source or not initial then
					event(H:JSONEncode({ ExplorerDecoration = { ClassIcon = { id = id, source = source } } }))
				end
			end
			if prop then links.property = instance:GetPropertyChangedSignal(prop):Connect(refresh) end
			if custom then links.content = instance:GetPropertyChangedSignal("ExplorerIconContent"):Connect(refresh) end
			if tinted then links.tint = instance:GetPropertyChangedSignal("IconTint"):Connect(refresh) end
			if child then
				local function changed(item)
					if item:IsA(child) then refresh() end
				end
				links.added = instance.ChildAdded:Connect(changed)
				links.removed = instance.ChildRemoved:Connect(changed)
			end
			refresh(true)
		end
		return function(ids)
			local active = {}
			for _, id in ids do
				local instance = objs[id]
				if instance then active[instance] = id end
			end
			-- createGuestFields.stopViewingInstances releases all per-instance subscriptions.
			for instance, row in watched do
				if active[instance] ~= row.id then
					if row.lookup then task.cancel(row.lookup) end
					for _, link in row.links do link:Disconnect() end
					watched[instance] = nil
				end
			end
			for instance, id in active do
				if not watched[instance] then
					local row = { id = id, links = {} }
					watched[instance] = row
					if sync then sync(instance, nil, true) end
					if packages then packages(instance, row) end
					if reimport then reimport(instance, row) end
					if handlers._collaborators then handlers._collaborators(instance, row) end
					watchIcon(instance, id, row.links)
				end
			end
			if negate then negate() end
		end
	end
	local watch
	serve("watchExplorerRows", function(request, ids)
		watch = watch or createWatcher()
		watch(ids)
		send(request, "null", false)
	end)
end

-- ExplorerPlugin/Src/Guest/isServiceVisible and listenForVisibilityChanges.
local function watchServices()
	local visibility = game:GetService("ExplorerServiceVisibilityService")
	local function refresh()
		local names = {}
		for _, child in game:GetChildren() do
			if visibility:GetServiceVisibility(child) then table.insert(names, child.ClassName) end
		end
		event(H:JSONEncode({ ExplorerServices = names }))
	end
	game:GetService("ServiceVisibilityService").ServiceVisibilityChanged:Connect(refresh)
	local studio = settings().Studio
	for _, name in { "Show Hidden Objects in Explorer", "Show Core GUI in Explorer while Playing",
		"Show Plugin GUI Service in Explorer", "ShowCorePackagesInExplorer", "Show FileSyncService" } do
		local ok, signal = pcall(studio.GetPropertyChangedSignal, studio, name)
		if ok then signal:Connect(refresh) end
	end
	game.ChildAdded:Connect(refresh)
	game.ChildRemoved:Connect(refresh)
	refresh()
end

-- createStudioCollaboratorSelectionWatcher subscribes per document.
local function watchExplorer()
	local function decorate(value)
		event(H:JSONEncode({ ExplorerDecoration = value }))
	end
	if game:GetService("RunService"):IsEdit() then
		local players = game:GetService("Players")
		local colors, selections, palette = {}, {}, {}
		-- Color3 keys and equal reds have the VM's iteration/sort order. Preserve
		-- that order across the wire, and only send changes to watched rows.
		local function refresh(instance, row)
			local list
			for color, selected in selections do
				if selected[instance] then
					list = list or {}
					table.insert(list, color)
				end
			end
			if not list and not row.collaborators then return end
			if list then
				if #list > 1 then table.sort(list, function(a, b) return a.R < b.R end) end
				for i, color in list do list[i] = tonumber(color:ToHex(), 16) end
			end
			row.collaborators = list ~= nil
			decorate({ Collaborator = { id = row.id, colors = list or {} } })
		end
		local function update(color, selection)
			local selected = {}
			for _, instance in selection do selected[instance] = true end
			local previous = selections[color]
			selections[color] = selected
			handlers._collaborators = refresh
			if not handlers._explorerRows then return end
			for instance, row in handlers._explorerRows do
				if not previous or previous[instance] ~= selected[instance] then refresh(instance, row) end
			end
		end
		local function watchPlayer(player)
			player.CloudEditSelectionChanged:Connect(function(selection)
				if not colors[player] then
					for _, c in game:GetService("CollaboratorsService"):GetCollaboratorsList() do
						if c.UserId == player.UserId then
							local color = c.CollaboratorColor3
							local key = bit32.lshift(color.R * 255, 16) + bit32.lshift(color.G * 255, 8) + math.floor(color.B * 255)
							palette[key] = palette[key] or color
							colors[player] = palette[key]
							break
						end
					end
				end
				if not colors[player] then return end
				update(colors[player], selection)
			end)
		end
		for _, player in players:GetPlayers() do watchPlayer(player) end
		players.PlayerAdded:Connect(watchPlayer)
		players.PlayerRemoving:Connect(function(player)
			if colors[player] then
				update(colors[player], {})
				colors[player] = nil
			end
		end)
	end
	-- IsGuiShown covers StarterGui itself and its descendants.
	local starter = game:GetService("StarterGui")
	local function gui()
		decorate({ GuiShown = starter.ShowDevelopmentGui })
	end
	starter:GetPropertyChangedSignal("ShowDevelopmentGui"):Connect(gui)
	if not starter.ShowDevelopmentGui then gui() end
	-- ChatMigration.watchChatMigration reads these two values for both service rows.
	local chat, tcs = game:GetService("Chat"), game:GetService("TextChatService")
	local function migration()
		decorate({ ChatMigration = {
			running_tcs = tcs.ChatVersion == Enum.ChatVersion.TextChatService,
			auto_migrated = chat.IsAutoMigrated,
		} })
	end
	tcs:GetPropertyChangedSignal("ChatVersion"):Connect(migration)
	migration()
end
local meshBytes = registerAssetImporter(serve, reply, record, send, Studio, H, idOf, get, handlers, event, api)
registerAssetConfig(serve, record, send, event, Studio, H, get, meshBytes, api.assetWindow)
registerAssetExport(serve, send, event, H)
registerLocalization(serve, reply, event, H, send)

do
	-- Before the rows are asked for: they show no service that is not visible.
	serve("watchPlace", function()
		task.spawn(watchServices)
		task.spawn(watchExplorer)
	end)
	serve("creatableClasses", function(request, a)
		local classes, bases, icons = {}, {}, {}
		for _, class in Reflection:GetClasses() do
			local icon = Studio:GetClassIcon(class.Name).Image:match("/InsertableObjects/.*/(%w+)%.png$")
			if icon and icon ~= class.Name then
				table.insert(icons, { class.Name, icon })
			end
			for _, child in class.Subclasses or {} do
				table.insert(bases, { if type(child) == "string" then child else child.Name, class.Name })
			end
			if class.Permits.New ~= nil then
				table.insert(classes, class.Name)
			end
		end
		local settings = plugin:GetPluginComponent("InsertObjectSettings")
		local haveIncrement, increment, havePlus, showPlus, haveSelect, select
		local main, waiting, pending = coroutine.running(), false, 3
		local function done()
			pending -= 1
			if pending == 0 and waiting then task.spawn(main) end
		end
		task.spawn(function() haveIncrement, increment = pcall(function() return settings:GetIncrementNamesAsync() end); done() end)
		task.spawn(function() havePlus, showPlus = pcall(function() return settings:GetShowPlusButtonOnHoverAsync() end); done() end)
		task.spawn(function() haveSelect, select = pcall(function() return settings:GetSelectOnInsertionAsync() end); done() end)
		if pending > 0 then
			waiting = true
			coroutine.yield()
		end
		local hasFlag, themedChecks = pcall(game.GetFastFlag, game, "ExplorerNewCheckBoxIcons")
		reply(request, { CreatableClasses = { classes = classes, settings = {
			place = game.PlaceId,
			text_documents = handlers._editText ~= nil,
			themed_checks = hasFlag and themedChecks or false,
			increment = haveIncrement and increment or false,
			show_plus = not havePlus or showPlus,
			select = not haveSelect or select,
			recommended = a.recommended,
			expanded_view = a.expanded_view,
			expand = plugin:GetSetting("ExplorerPluginExpandHierarchy") ~= false,
			history = plugin:GetSetting("ExplorerPluginSearchHistory" .. game.PlaceId) or {},
			bases = bases,
			icons = icons,
		} } })
	end)
end
end

-- MaterialPicker and MaterialManager both operate on parts and selected models.
local function selectedParts(visit)
	for _, root in game:GetService("Selection"):Get() do
		if root:IsA("BasePart") then
			visit(root)
		elseif root:IsA("Model") then
			for _, child in root:GetDescendants() do
				if child:IsA("BasePart") then visit(child) end
			end
		end
	end
end

-- Pending samples belong to this document VM. Only the sample used for a
-- selection preview is parented, and it cannot be serialized by Save Place.
local samples, sampleId, staged = {}, 0, nil

local function colorMapPixels(v)
	local image = game:GetService("AssetService"):CreateEditableImageAsync(Content.fromUri(v.ColorMap))
	local size = image.Size
	local pixels = image:ReadPixelsBuffer(Vector2.zero, size)
	image:Destroy()
	local tile = table.create(128 * 128)
	for y = 0, 127 do
		local row = math.floor(y * size.Y / 128) * size.X
		for x = 0, 127 do
			tile[1 + x + y * 128] = buffer.readu32(pixels, 4 * (row + math.floor(x * size.X / 128)))
		end
	end
	return tile
end

installTerrain(api, serve, reply, record, H, colorMapPixels)

local function generate(prompt)
	local ok, n = pcall(game.GetFastInt, game, "MaterialGeneratorSampleCount")
	local result = game:GetService("MaterialGenerationService"):GenerateMaterialVariantsAsync(prompt, if ok and n > 0 then n else 4)
	assert(result and result.materialVariants and #result.materialVariants > 0, "Returned no MaterialVariants")
	local list = {}
	for _, v in result.materialVariants do
		local loaded, tile = pcall(colorMapPixels, v)
		sampleId += 1
		samples[sampleId] = { instance = v, generationId = result.generationId }
		table.insert(list, {
			id = sampleId, studs = v.StudsPerTile, organic = v.MaterialPattern == Enum.MaterialPattern.Organic,
			pixels = if loaded then tile else {},
		})
	end
	return { samples = list, filtered = result.filteredText }
end

local function upload(sample)
	local component = plugin:GetPluginComponent("MaterialGenerator")
	local result = component:UploadMaterialsAsync(sample.generationId, {sample.instance})
	assert(result and #result == 1, "Expected one MaterialVariant")
	for _, key in {"ColorMap", "NormalMap", "MetalnessMap", "RoughnessMap"} do
		if result[1][key] then sample.instance[key] = result[1][key] end
	end
end

-- TextureGenerator/Src/{Hooks/useSelectedMeshParts,Util/createOptionsFromContext,
-- Components/TextureGenerationServiceContext}. Selection is snapshotted for each
-- job. Changing the active selection must never retarget Save & Apply.
local textureJobs = {}
local function setTexture(part, uri)
	part.TextureID = ""
	local old = part:FindFirstChildWhichIsA("SurfaceAppearance")
	if old then old.Parent = nil end
	local surface = Instance.new("SurfaceAppearance")
	surface.ColorMap = uri
	surface.Parent = part
end

-- GenerationCard.dropdownItemClicked and Util/cloneIgnoreArchivable, which defines its flag.
local function insertTexturedMeshes(ids, uri)
	local ok, skipLink = pcall(game.DefineFastFlag, game, "TextureGeneratorCloneIgnorePackageLink", false)
	local function copy(part)
		local obj = Instance.fromExisting(part)
		obj.Archivable = true
		for _, child in part:GetChildren() do
			if not (ok and skipLink and child:IsA("PackageLink")) then copy(child).Parent = obj end
		end
		return obj
	end
	local model, largest = Instance.new("Model"), nil
	for _, id in ids do
		local part = copy(assert(objs[id]))
		setTexture(part, uri)
		part.Parent = model
		if not largest or part.Size.Magnitude > largest.Size.Magnitude then largest = part end
	end
	model.Parent = workspace
	local camera = workspace.CurrentCamera
	camera.CameraType = Enum.CameraType.Fixed
	local size = camera.ViewportSize
	local angle = math.atan(math.tan(math.rad(camera.FieldOfView / 2)) * math.min(1, size.X / size.Y))
	local distance = largest.Size.Magnitude / 2 / math.sin(angle)
	local frame = camera.CFrame
	camera.CFrame = frame.Rotation + largest.Position - frame.LookVector * distance
	camera.Focus = largest.CFrame
end

local function texture(request, action)
	local function result(data)
		return { Generation = { Texture = data } }
	end
	if action == "Selection" then
		local meshes, parts, mixed, invalid, current = {}, {}, false, false, nil
		local function add(mesh)
			if mesh:IsA("MeshPart") then
				table.insert(meshes, idOf(mesh))
				table.insert(parts, mesh)
				local surface = mesh:FindFirstChildOfClass("SurfaceAppearance")
				if surface then current = surface.ColorMap end
				if mesh.MeshId == "" then invalid = true end
			elseif not mesh:IsA("Model") and not mesh:IsA("SurfaceAppearance") then
				mixed = true
			end
		end
		for _, root in game:GetService("Selection"):Get() do
			add(root)
			for _, child in root:GetDescendants() do add(child) end
		end
		local hash = ""
		if #parts > 0 then
			local ok, value = pcall(function()
				return game:GetService("TextureGenerationService"):CreatePartGroup(parts):GetMeshIdsHash()
			end)
			hash = if ok then value else table.concat(meshes, ",")
		end
		return result({ Selection = { meshes = meshes, hash = hash, current = current, mixed = mixed, invalid = invalid, published = game.GameId ~= 0 } })
	end
	if action == "Export" then
		PluginManager():ExportSelection()
		return "MaterialPreviewed"
	end
	if action.Apply then
		local a = action.Apply
		return record(request, "Set Texture", function()
			if a.insert then return insertTexturedMeshes(a.meshes, a.uri) end
			for _, id in a.meshes do setTexture(assert(objs[id]), a.uri) end
		end)
	end
	if action.Geometry then
		local g = action.Geometry
		local camera, view = Instance.new("Camera"), Instance.new("ViewportFrame")
		local ambient = view.Ambient
		local model = {hash = g.hash, camera_fov = camera.FieldOfView, ambient = {ambient.R, ambient.G, ambient.B}}
		camera:Destroy()
		view:Destroy()
		local function read(part)
			local mesh = game:GetService("AssetService"):CreateEditableMeshAsync(part.MeshContent)
			local positions, faces = {}, {}
			local scale = part.Size / mesh:GetSize()
			local center, frame = mesh:GetCenter(), part.CFrame
			for _, id in mesh:GetVertices() do
				local p = frame * ((mesh:GetPosition(id) - center) * scale)
				positions[id] = {p.X, p.Y, p.Z}
			end
			local color = tonumber(part.Color:ToHex(),16)
			local function flush()
				event(H:JSONEncode(result({ Geometry = { hash = g.hash, color = color, triangles = faces } })))
				table.clear(faces)
			end
			for _, id in mesh:GetFaces() do
				local v = mesh:GetFaceVertices(id)
				table.insert(faces, {positions[v[1]], positions[v[2]], positions[v[3]]})
				if #faces == 4096 then flush() end
			end
			if #faces > 0 then flush() end
			mesh:Destroy()
		end
		for _, id in g.meshes do
			local ok, err = pcall(read, objs[id])
			if not ok then model.error = tostring(err) break end
		end
		return result({ Model = model })
	end
	if action.Feedback then
		-- GenerationCard sends only an explicit thumbs-up or submitted dialog.
		local f = action.Feedback
		local job, meshes = f.job, {}
		for _, id in f.meshes do
			if objs[id] then table.insert(meshes, objs[id].MeshId) end
		end
		local analytics = game:GetService("RbxAnalyticsService")
		analytics:SendEventDeferred("studio", "TextureGenerator", "SendFeedback", {
			studioSid = analytics:GetSessionId(), clientId = analytics:GetClientId(),
			userId = game:GetService("StudioService"):GetUserId(), placeId = game.PlaceId,
			meshIds = table.concat(meshes, ","), prompt = f.prompt, seed = job.seed,
			rotation = Vector3.new(table.unpack(job.rotation)), smartUVUnwrap = job.unwrap,
			specifyFrontView = job.masking, timestampMilliseconds = DateTime.now().UnixTimestampMillis,
			isStyleControl = false, acceptance = f.feedback == nil, feedback = f.feedback,
			jobId = job.server, colorMapId = f.uri, localId = job.uuid,
		})
		return "MaterialPreviewed"
	end
	local service = game:GetService("TextureGenerationService")
	if action == "Quotas" then
		local q = service:GetQuotasAsync()
		return result({ Quotas = {q.previewQuota, q.previewTotal, q.generationQuota, q.generationTotal} })
	end
	if action.Cancel then
		local job = textureJobs[action.Cancel]
		if job then
			textureJobs[action.Cancel] = nil
			job.connection:Disconnect()
			if job.pending then
				job.pending:Fire({status = "Canceled"})
				service:CancelGenerationRequest(action.Cancel)
			end
		end
		return "MaterialPreviewed"
	end
	local p, parts, taskInfo, source = action.Preview, {}
	if p then
		source = {rotation = p.rotation, unwrap = p.unwrap, masking = p.masking, seed = p.seed}
		for _, id in p.meshes do table.insert(parts, assert(objs[id])) end
		local options = { smartUVUnwrap = p.unwrap, promptMasking = p.masking, seed = p.seed }
		local angles = Vector3.new(table.unpack(p.rotation))
		if angles ~= Vector3.zero then
			local x, y, z = CFrame.fromOrientation(math.rad(angles.X), math.rad(angles.Y), math.rad(angles.Z)):ToOrientation()
			options.rotation = Vector3.new(math.deg(x), math.deg(y), math.deg(z))
		end
		if p.style then options.artStyle, options.strength = p.style, p.strength end
		local group = assert(service:CreatePartGroup(parts), "Selection is invalid - please verify MeshParts have valid MeshIDs")
		taskInfo = service:PreviewTexture(group, p.prompt, options)
	else
		local preview = assert(textureJobs[action.Save])
		parts, source = preview.parts, preview.source
		taskInfo = service:GenerateTexture(action.Save)
		preview.connection:Disconnect()
		textureJobs[action.Save] = nil
	end
	assert(type(taskInfo) == "table", tostring(taskInfo))
	local uuid = taskInfo.uuid
	local signal = if p then service.PreviewNotificationSignal else service.GenerationNotificationSignal
	local pending = Instance.new("BindableEvent")
	local job = {parts = parts, pending = pending, source = source}
	textureJobs[uuid] = job
	local function preview(data)
		source.seed = data.seed or source.seed
		local ok, pixels = pcall(colorMapPixels, {ColorMap = data.previewId})
		return result({ Preview = {uuid = uuid, angle = data.previewAngle or "PreviewFront", pixels = if ok then pixels else {}, seed = data.seed} })
	end
	-- Each preview angle has its own notification under the same uuid.
	-- Resolve the original request once, and stream further images until
	-- the preview is discarded or used for GenerateTexture.
	job.connection = signal:Connect(function(data)
		if data.uuid ~= uuid or data.status == "Pending" then return end
		if job.pending then
			job.pending = nil
			pending:Fire(data)
		elseif p and data.status == "Completed" then
			event(H:JSONEncode(preview(data)))
		end
	end)
	event(H:JSONEncode(result(if p then { Pending = uuid } else { Saving = {
		preview = action.Save, uuid = uuid, seconds = tonumber(taskInfo.estimatedWaitDurationSeconds),
	} })))
	local timer = task.delay(if p then 180 else 420, function() pending:Fire({status = "Timeout"}) end)
	local data = pending.Event:Wait()
	task.cancel(timer)
	pending:Destroy()
	if p and data.status == "Completed" then return preview(data) end
	job.connection:Disconnect()
	textureJobs[uuid] = nil
	if data.status == "Canceled" then return "MaterialPreviewed" end
	if data.status == "Timeout" then
		if not p then return result({ SaveFailed = { preview = action.Save } }) end
		pcall(function() service:CancelGenerationRequest(uuid) end)
		return result({ PreviewTimeout = uuid })
	end
	if data.status ~= "Completed" then error(data.message or "Something went wrong.", 0) end
	assert(data.textureIds, "Notification should have saved TextureIDs")
	record(request, "Set Texture", function()
		for _, part in parts do setTexture(part, data.textureIds) end
		source.uuid, source.server = uuid, taskInfo.serverId
		source.seed = data.seed or taskInfo.seed or source.seed
		return result({ Saved = { preview = action.Save, uri = data.textureIds, job = source } })
	end)
end

local materialPreview = {}
serve("material", function(request, a, file)
	if a.Ball then return api.materialBall(request, a.Ball) end
	if a.Thumbnail then
		local uri = a.Thumbnail
		local variant = { ColorMap = uri }
		local ok, pixels = pcall(colorMapPixels, variant)
		return reply(request, { Generation = { Thumbnail = { uri = uri, pixels = if ok then pixels else {} } } })
	end
	if a.Texturing then
		local ok, data = pcall(texture, request, a.Texturing)
		if not ok and a.Texturing.Save then
			local id = a.Texturing.Save
			if textureJobs[id] then
				textureJobs[id].connection:Disconnect()
				textureJobs[id] = nil
			end
			data = { Generation = { Texture = { SaveFailed = { preview = id, message = tostring(data) } } } }
		elseif not ok then
			data = if a.Texturing == "Quotas" then "MaterialPreviewed" else { Generation = { Texture = { Error = tostring(data) } } }
		end
		if data then reply(request, data) end
		return
	end
	local service = game:GetService("MaterialService")
	if a.Generate then
		local ok, result = pcall(generate, a.Generate)
		local err = if type(result) == "table" then result.error else result
		return reply(request, { Generation = if ok then { Samples = result } else { Error = tostring(err) } })
	end
	if not a.Preview then
		for part, old in materialPreview do
			part.Material, part.MaterialVariant = old[1], old[2]
		end
		table.clear(materialPreview)
		if staged then
			staged.Parent = nil
			staged = nil
		end
	end
	if a.Discard then
		for _, id in a.Discard do samples[id] = nil end
		return reply(request, "MaterialPreviewed")
	end
	local settings = a.Stage or a.Upload
	if settings then
		local sample = samples[settings.id]
		local v, m = sample.instance, settings.material
		v.Name, v.StudsPerTile = m.variant, settings.studs
		v.MaterialPattern = if settings.organic then Enum.MaterialPattern.Organic else Enum.MaterialPattern.Regular
		if m.base ~= "" then v.BaseMaterial = Enum.Material[m.base] end
		if a.Upload then
			local ok, err = pcall(upload, sample)
			if not ok then return reply(request, { Generation = { Error = tostring(err) } }) end
			return record(request, "Save Material Variant", function()
				v.Archivable, v.Parent = true, service
				selectedParts(function(part)
					part.Material, part.MaterialVariant = v.BaseMaterial, v.Name
				end)
				samples[settings.id] = nil
				return { Generation = { Saved = idOf(v) } }
			end)
		end
		staged = v
		v.Archivable, v.Parent = false, service
		a.Preview = { base = v.BaseMaterial.Name, variant = v.Name }
	end
	if a == "Restore" then
		return reply(request, "MaterialPreviewed")
	end
	if a.Create then
		local m = a.Create
		return record(request, "Create new Material Variant", function()
			local v = Instance.new("MaterialVariant")
			v.Name, v.BaseMaterial = m.variant, Enum.Material[m.base]
			v.StudsPerTile = 10
			v.Parent = service
		end)
	end
	if a.Physics then
		local v = objs[a.Physics.id]
		return record(request, "CustomPhysicalProperties", function()
			local values = a.Physics.values
			v.CustomPhysicalProperties = if values then PhysicalProperties.new(table.unpack(values)) else nil
		end)
	end
	if a.CreateDetail then
		local d = a.CreateDetail
		return record(request, "Create new Terrain Detail to" .. d.name, function()
			local detail = Instance.new("TerrainDetail")
			detail.Face, detail.Name = Enum.TerrainFace[d.face], d.name
			detail.Parent = objs[d.parent]
		end)
	end
	if a.Texture then
		local t = a.Texture
		if t.target then t.id, t.field = table.unpack(t.target) end
		local obj, uri = objs[t.id], ""
		if t.name then
			-- MaterialManager/Controllers/{ImageUploader,GeneralServiceController}.
			local group = game.CreatorType == Enum.CreatorType.Group and game.CreatorId > 0
			local owner = if group then Enum.AssetCreatorType.Group else Enum.AssetCreatorType.User
			local ownerId = if group then game.CreatorId else Studio:GetUserId()
			local result = game:GetService("PublishService"):CreateAssetOrAssetVersionAndPollAssetWithTelemetryAsync(
				file, owner, ownerId, "Image", 0, t.name, "", "", "", 0)
			local asset = assert(tonumber(result.AssetId), "Failed to upload Texture Map")
			uri = "rbxassetid://" .. int(asset)
			if not t.target then
				return reply(request, { Generation = { Texture = { Style = uri } } })
			end
			local alias = "Images/" .. t.name:match("[^.]+")
			local manager = game:GetService("AssetManagerService")
			pcall(function() manager:DeleteAlias(alias) end)
			pcall(function() manager:CreateAlias(Enum.AssetType.Image.Value, asset, alias) end)
		elseif t.asset then
			local ok, info = pcall(function() return game:GetService("MarketplaceService"):GetProductInfo(t.asset) end)
			if not ok or not info or info.AssetTypeId ~= Enum.AssetType.Image.Value then
				return reply(request, { Fault = "Failed to find URL" })
			end
			uri = "rbxassetid://" .. int(t.asset)
		end
		return record(request, "Set " .. t.field .. " for Material Variant to " .. uri, function()
			obj[t.field] = if typeof(obj[t.field]) == "Content" then Content.fromUri(uri) else uri
		end)
	end
	if a.Override then
		return record(request, "Set Material Override", function()
			service:SetBaseMaterialOverride(Enum.Material[a.Override.base], a.Override.variant)
		end)
	end
	if a.Catalog then
		local materials, applied, seen, variants = {}, {}, {}, {}
		local function surface(v)
			local maps = { v.ColorMap, v.MetalnessMap, v.NormalMap, v.RoughnessMap }
			if game:GetEngineFeature("EnableEmissiveMask") then
				maps[5] = v.EmissiveMaskContent.Uri or ""
			end
			return { id = idOf(v), studs = v.StudsPerTile, pattern = v.MaterialPattern.Name, maps = maps }
		end
		for _, base in Enum.Material:GetEnumItems() do
			if base ~= Enum.Material.Air and base ~= Enum.Material.Water then
				table.insert(materials, { base = base.Name, variant = "" })
			end
		end
		for _, v in service:GetDescendants() do
			if v ~= staged and v:IsA("MaterialVariant") and not v:FindFirstAncestor("Material Generator") then
				local m = { base = v.BaseMaterial.Name, variant = v.Name }
				table.insert(materials, m)
				if not a.Catalog.details then continue end
				local p = v.CustomPhysicalProperties or PhysicalProperties.new(v.BaseMaterial)
				local details = {}
				for _, d in v:GetChildren() do
					if d:IsA("TerrainDetail") then
						table.insert(details, { face = d.Face.Name, name = d.Name, surface = surface(d) })
					end
				end
				table.insert(variants, {
					material = m, surface = surface(v), details = details,
					overrides = service:GetBaseMaterialOverride(v.BaseMaterial) == v.Name,
					physics = { p.Density, p.Friction, p.Elasticity, p.FrictionWeight, p.ElasticityWeight },
				})
			end
		end
		if a.Catalog.applied then
			for _, part in workspace:GetDescendants() do
				if not part:IsA("BasePart") then continue end
				local base, variant = part.Material.Name, part.MaterialVariant
				local key = base .. ":" .. variant
				if not seen[key] then
					seen[key] = true
					table.insert(applied, { base = base, variant = variant })
				end
			end
		end
		local common, mixed
		selectedParts(function(part)
			if common == nil then
				common = { base = part.Material.Name, variant = part.MaterialVariant }
			elseif common.base ~= part.Material.Name or common.variant ~= part.MaterialVariant then
				mixed = true
			end
		end)
		return reply(request, { Materials = {
			materials = materials, variants = variants, applied = applied, common = if mixed then nil else common,
		} })
	end
	local m = a.Preview or a.Apply
	local base = Enum.Material[m.base]
	local function paint(part)
		if a.Preview and not materialPreview[part] then
			materialPreview[part] = { part.Material, part.MaterialVariant }
		end
		part.Material, part.MaterialVariant = base, m.variant
	end
	if a.Preview then
		selectedParts(paint)
		return reply(request, "MaterialPreviewed")
	end
	local name = if m.variant == "" then m.base else m.variant .. "__" .. m.base
	record(request, "Applied " .. name .. " Material to Selection", function()
		selectedParts(paint)
		service:SetCurrentMaterial(base, m.variant)
	end)
end)

serve("teamCreate", function(request, a)
	switching = true
	game:GetService("CollaboratorsService"):ToggleTeamCreate(a.enabled)
	cloudState(request)
end)

serve("publish", function(request, a, raw)
	local publish = game:GetService("StudioPublishService")
	local finished, cancelled, notes
	-- PlaceVersionHistory/Src/Contexts/DialogContextProvider. Bind only for
	-- this operation. The Studio bridge associates the notes with its save.
	if versionReady and raw ~= "" then
		local expected = if a.publish then Enum.PlacePublishType.Publish else Enum.PlacePublishType.Save
		local data = H:JSONDecode(raw)
		notes = versionBridge.OnVersionNotesRequest:Connect(function(kind)
			if kind ~= expected then return end
			notes:Disconnect()
			versionBridge:RespondVersionNotesAsync(data)
			cloudEvent({ notesSubmitted = a.place_id })
		end)
	end
	local function disconnect()
		finished:Disconnect()
		cancelled:Disconnect()
		if notes then notes:Disconnect() end
	end
	local function done(result)
		disconnect()
		reply(request, { Published = result })
	end
	finished = publish.GamePublishFinished:Connect(function(success, universe, message, reason)
		done({
			universe_id = universe,
			message = message,
			failure = if success
				then "None"
				elseif string.find(tostring(reason), "TeamCreateConflict", 1, true) then "TeamCreateConflict"
				else "Other",
		})
	end)
	cancelled = publish.GamePublishCancelled:Connect(function()
		done({ universe_id = a.universe_id, message = "", failure = "Cancelled" })
	end)
	local ok, err = pcall(publish.PublishAs, publish, a.universe_id, a.place_id, 0, a.publish, nil, false, false)
	if not ok then
		disconnect()
		error(err)
	end
end)

-- AssetManagerService members for the kinds `insert` (GetObjects) does not cover.
local INSERT = { Model = "InsertModel", Decal = "InsertImage", Audio = "InsertAudio", Video = "InsertVideo" }

-- The engine inserts once the asset has loaded, as its own undo step, and may create services
-- meanwhile: the inserted roots are the first new instances not parented to the DataModel.
serve("insertCloud", function(request, a)
	-- AssetInsertFramework/getAssetInstances handles these types outside
	-- AssetManagerService. Finish all yielding loads before beginning an edit.
	-- InsertOptions' modes apply to the kinds that become PVInstances or animations.
	local mode = (a.kind == "Model" or a.kind == "Mesh" or a.kind == "Animation") and a.mode
	if a.kind == "Mesh" or a.kind == "Animation" or mode then
		local items
		if a.kind == "Animation" and mode ~= "keyframes" then
			local animation = Instance.new("Animation")
			animation.AnimationId = "rbxassetid://" .. int(a.asset_id)
			animation.SourceAssetId = a.asset_id
			items = { animation }
		else
			local service = game:GetService("AssetService")
			local ok, model = pcall(service.LoadAssetAsync, service, a.asset_id)
			assert(ok or a.kind == "Mesh", model)
			items = if ok then model:GetChildren() else { service:CreateMeshPartAsync(Content.fromAssetId(a.asset_id)) }
		end
		return record(request, "Insert assets", function()
			-- InsertPositionMode.AssetPosition leaves the instances where the asset saved them.
			placeObjects(items, workspace, nil, mode == "asset")
			local ids = {}
			for _, item in items do
				table.insert(ids, idOf(item))
			end
			return { Inserted = { asset_id = a.asset_id, ids = ids } }
		end)
	end
	local member = INSERT[a.kind] or error(a.kind .. " assets have no AssetManagerService insert")
	local assets = game:GetService("AssetManagerService")
	local ids, added = {}, {}
	local connection = game.DescendantAdded:Connect(function(d)
		added[d] = true
		if d.Parent ~= game and not added[d.Parent] then
			table.insert(ids, idOf(d))
		end
	end)
	local args = if a.kind == "Audio" or a.kind == "Video" then { a.asset_id, "" } else { a.asset_id }
	local ok, err = pcall(assets[member], assets, table.unpack(args))
	local deadline = os.clock() + 30
	while ok and #ids == 0 and os.clock() < deadline do
		task.wait()
	end
	connection:Disconnect()
	assert(ok, err)
	assert(#ids > 0, "the asset was not inserted within 30 s")
	reply(request, { Inserted = { asset_id = a.asset_id, ids = ids } }, true)
end)

-- SocialPresenceDmBridge sends the same editors shown in Live Collaborators.
do
	local watching = false
	serve("collaborators", function(request)
		local service = game:GetService("CollaboratorsService")
		local function snapshot()
			local list = {}
			for _, c in service:GetCollaboratorsList() do
				local color = c.CollaboratorColor3
				table.insert(list, {
					user_id = c.UserId,
					username = c.Username,
					color = { math.round(color.R * 255), math.round(color.G * 255), math.round(color.B * 255) },
					status = c.Status.Name,
					idle = c.IsIdle,
				})
			end
			return { Collaborators = list }
		end
		if not watching then
			local function changed()
				emitCloudState()
				event(H:JSONEncode(snapshot()))
			end
			service.CollaboratorInstanceCreatedSignal:Connect(changed)
			service.CollaboratorInstanceDestroyedSignal:Connect(changed)
			service.CollaboratorIdleUpdate:Connect(changed)
			watching = true
		end
		emitCloudState()
		-- An editor who moved on: nobody asked, and an answer to request 0 is dropped.
		if request == 0 then
			event(H:JSONEncode(snapshot()))
		else
			reply(request, snapshot())
		end
	end)
end

local DRAFT = { OK = "Ok", DraftOutdated = "Outdated", ScriptRemoved = "ScriptRemoved", DraftCommitted = "Committed" }
local DRAFT_ACTION = { Commit = "CommitEdits", Discard = "DiscardEdits", Update = "UpdateToLatestVersion", Restore = "RestoreScripts" }

local function drafts(request: number)
	local list = {}
	for _, script in getDrafts() do
		table.insert(list, { id = idOf(script), status = DRAFT[draftsService:GetDraftStatus(script).Name] })
	end
	reply(request, { Drafts = list })
end
serve("drafts", drafts)

-- GetDrafts may yield. Bind the returned instances in this same turn, unless
-- another opening or a close superseded this request while it was waiting.
local draftWatch = 0
serve("draftWatch", function(request, token)
	draftWatch = token
	local scripts = if token ~= 0 then getDrafts() else {}
	if draftWatch == token then
		api.watchDrafts(request, token, scripts)
	else
		reply(request, { Drafts = {} })
	end
end)

observe("draftDiff", function(_, ids)
	for _, id in ids do
		local script = draftScripts[id]
		local old = script.Source
		event(H:JSONEncode({ ScriptDiff = { script:GetFullName(), #old } }), 0, old .. editor:GetEditorSource(script))
	end
end)

-- Commit and Update yield until the server answers; this task waits for them.
serve("draft", function(request, a)
	local scripts = {}
	for _, id in a.ids do
		table.insert(scripts, draftScripts[id])
	end
	draftsService[DRAFT_ACTION[a.action]](draftsService, scripts)
	if draftWatch == 0 then
		drafts(request)
	else
		api.watchDrafts(request, draftWatch, getDrafts())
	end
end)

-- M9: third-party plugins -----------------------------------------------------------------
-- Ids follow Studio's: `user_<file>` and `cloud_<assetId>`. A command's uri is its QAction's
-- object name, `<plugin id>_<item id>`; a widget's id is its relay's, `edit_<plugin id>_<gui>`.

-- PluginService ships from 0.751. Earlier releases fault plugin listing and file operations;
-- every other service still loads.
local hasPlugins, Plugins = pcall(game.GetService, game, "PluginService")
local function plugins()
	assert(hasPlugins, "PluginService is not available in this Studio release")
	return Plugins
end
local PluginDebug = game:GetService("PluginDebugService")
local Guis = game:GetService("PluginGuiService")
local Management = game:GetService("PluginManagementService")

local function pluginList(installed: { string }, disabled: { string })
	local list = {}
	local function add(id: string, source: string, enabled: boolean, asset: number?, version: number?)
		table.insert(list, {
			id = id,
			name = string.match(id, "^%a+_(.-)%.%w+$") or id,
			source = source,
			asset_id = asset or 0,
			version = version or 0,
			enabled = enabled,
			loaded = enabled,
		})
	end
	-- PluginService's List*PluginsAsync are ephemeral APIs that warn in Output on every call.
	for _, file in installed do
		add("user_" .. file, "Local", true)
	end
	for _, file in disabled do
		add("user_" .. file, "Local", false)
	end
	-- PluginManagementApi._onInstalledPluginsChanged uses the local snapshot.
	-- ListCloudPluginsAsync waits up to 30 seconds for an online refresh.
	for id, data in H:JSONDecode(Studio.InstalledPluginData) do
		add("cloud_" .. id, "Cloud", data.Enabled ~= false, tonumber(id), data.AssetVersion)
	end
	return list
end

-- Refresh the gate when the edit session or its plugins change, even before the
-- first plugin list request. The bridge checks the local folder at the same time.
local function refreshPlugins()
	if not objs or api.test then return end
	local cloud = false
	for _, data in H:JSONDecode(Studio.InstalledPluginData) do
		cloud = cloud or data.Enabled ~= false
	end
	if api.plugins(cloud) and handlers._watchView then handlers._watchView() end
end
if objs and not api.test then
	Studio:GetPropertyChangedSignal("InstalledPluginData"):Connect(refreshPlugins)
	refreshPlugins()
end

-- What the frontend last saw: id -> encoded record, per kind. Guis by relay id, which Studio
-- reports only while a gui is shown.
local seen = { Commands = {}, Widgets = {}, Tools = {} }
local guiIds, owners = {}, {}

local function sameRecord(a: any, b: any): boolean
	if a == nil then
		return false
	end
	for k, v in b do
		local av = a[k]
		if type(v) == "table" then
			if type(av) ~= "table" or #av ~= #v or not sameRecord(av, v) then
				return false
			end
		elseif av ~= v then
			return false
		end
	end
	return true
end

local function diff(kind: string, items: { [string]: any })
	local last, removed, upserted = seen[kind], {}, {}
	for id, item in items do
		if not sameRecord(last[id], item) then
			last[id] = item
			table.insert(upserted, item)
		end
	end
	for id in last do
		if not items[id] then
			last[id] = nil
			table.insert(removed, id)
		end
	end
	return { removed = removed, upserted = upserted }, #removed + #upserted > 0
end

-- Coalesce signal bursts, including changes while a service call yields. `_scans` counts those under way.
handlers._scans = 0
local function onChange(scan)
	local queued, dirty = false, false
	return function()
		if queued then dirty = true return end
		queued = true
		handlers._scans += 1
		api.step(500)
		task.defer(function()
			repeat
				dirty = false
				pcall(scan)
			until not dirty
			queued = false
			handlers._scans -= 1
		end)
	end
end
-- Ribbon/MainPlugin observes Tools.Added. ControlSignalStore binds action changes.
local commandSignals, boundOwners = {}, {}
local commandsChanged
-- Keep a copied SplitButton distinct from an IconButton for the same action.
local function controlRef(c)
	local u = c.Action or c.Setting
	if u and PREFIX[u.PluginType] then return handlers._pluginRef(u) end
	local key = if u then handlers._studioRef(u) else c.Type
	-- Script's Diff button only has children and an Id.
	return if c.Type == "SplitButton" then "SplitButton\30" .. (u and key or c.Id) else key
end
function handlers._toolbar(tool)
	local tab = tool.PreferredToolbarUri
	return if tab and tab.PluginId == "Ribbon" and tab.PluginType == "Standalone"
		and tab.DataModel == "Standalone" then tab.ItemId or "" else ""
end
local function focusedSession()
	return plugin.MultipleDocumentInterfaceInstance.FocusedDataModelSession
end
-- Registering a toolbar empties the list the engine keeps of its buttons (0x2af7510), even when a
-- button came first, in Edit as in a test. That one shows until Play or Stop makes the ribbon from
-- the list, and then is gone while its action is still there. So a toolbar keeps the buttons it had
-- in any DataModel, and one that never had any gets those named after it.
local toolButtons = {}
local function buttonsOf(tool, state, uris)
	local now, owner = tool.Controls, tool.Uri
	local shown = if now[1] and now[1].Action then now[1].Action.DataModel else focusedSession().CurrentDataModelType.Name
	local key = PREFIX[owner.PluginType] .. owner.PluginId .. "\30" .. owner.ItemId
	local known = toolButtons[key] or {}
	toolButtons[key] = known
	local all, had = {}, {}
	for _, control in known do
		control = table.clone(control)
		control.Action = table.clone(control.Action)
		control.Action.DataModel = shown
		had[control.Action.ItemId] = true
		if state(control.Action) then table.insert(all, control) end
	end
	for _, control in now do
		if control.Action and not had[control.Action.ItemId] then
			table.insert(known, control)
			table.insert(all, control)
		end
	end
	if #known == 0 then
		for _, u in uris do
			if u.DataModel == shown and u.PluginType == owner.PluginType and u.PluginId == owner.PluginId
				and string.sub(u.ItemId, 1, #owner.ItemId + 1) == owner.ItemId .. "_" then
				table.insert(all, { Id = u.ItemId, Type = "IconButton", Action = u })
			end
		end
	end
	return all
end
commandsChanged = onChange(function()
	local actions = plugin:GetPluginComponent("Actions")
	local commands, uris, states = {}, {}, {}
	local owners, fresh = {}, false
	local function bound(ref)
		owners[ref] = true
		fresh = fresh or not boundOwners[ref]
	end
	local function commandName(u)
		local name = PREFIX[u.PluginType] .. u.PluginId .. "_" .. u.ItemId
		return if name:find("\31", 1, true) then handlers._pluginRef(u, name) else name
	end
	for _, st in actions:ListAsync() do
		local u = st.Uri
		local prefix = PREFIX[u.PluginType]
		if prefix then
			table.insert(uris, u)
			bound(handlers._pluginRef(u))
			if st.Exists ~= false then
				-- Preserve unambiguous QActions for shortcuts and existing clients.
				local name = commandName(u)
				local prior = states[name]
				if prior then
					states[handlers._pluginRef(prior.Uri, name)] = prior
					states[name] = false
				end
				states[if prior == nil then name else handlers._pluginRef(u, name)] = st
			end
		end
	end
	for uri, st in states do
		-- Custom tabs prefer VisibleOnRibbon. The built-in tab and menus use Visible.
		if not st or st.Visible == false and not st.VisibleOnRibbon then continue end
		local u = st.Uri
		commands[uri] = {
			uri = uri,
			plugin_id = PREFIX[u.PluginType] .. u.PluginId,
			model = u.DataModel or "",
			ribbon = st.VisibleOnRibbon ~= false,
			text = st.Text or "",
			tooltip = st.Tooltip or "",
			icon = st.Icon or "",
			shortcut = tostring((st.Shortcuts or {})[1] or ""),
			enabled = st.Enabled ~= false,
			checkable = st.Checkable == true,
			checked = st.Checked == true,
		}
	end
	local function state(u)
		if not (u and PREFIX[u.PluginType]) then return end
		local uri = commandName(u)
		if states[uri] == false then uri = handlers._pluginRef(u, uri) end
		local st = states[uri]
		if st and (not u.DataModel or u.DataModel == st.Uri.DataModel) and u.PluginId == st.Uri.PluginId then
			return uri, st
		end
	end
	-- ToolsManager supplies the menu independently of the preferred ribbon toolbar.
	local tools = plugin:GetPluginComponent("Tools")
	local layout, found = {}, tools:GetAsync(tools:ListAsync())
	for _, tool in found do
		local owner = tool.Uri
		if not PREFIX[owner.PluginType] then continue end
		bound("tool " .. handlers._pluginRef(owner))
		if not tool.Exists then continue end
		local toolbar = handlers._toolbar(tool)
		-- IconButtonControl overrides Visible only for isControlInCustomTab.
		local copy = toolbar == "Tabs/BuiltIn_PluginsTab"
		local custom = if copy or string.sub(toolbar, 1, 12) == "Tabs/Custom_" then {} else nil
		local controls, first = {}, nil
		local buttons = buttonsOf(tool, state, uris)
		for _, control in buttons do
			local uri, st = state(control.Action)
			-- addCustomControls copies the tool before IconButtonControl checks visibility.
			if copy then table.insert(custom, controlRef(control)) end
			if st then
				first = first or st.Text or ""
				if st.Visible ~= false then table.insert(controls, uri) end
				if not copy and custom and commands[uri] and commands[uri].ribbon then table.insert(custom, uri) end
			end
		end
		if #controls > 0 or #buttons > 0 and string.sub(toolbar, 1, 5) == "Tabs/" then
			local label = if string.find(tool.Label or "", "%S") then tool.Label else first or ""
			table.insert(layout, {
				plugin_id = owner.PluginId, id = owner.ItemId,
				label = if string.find(label, "%S") then label else "",
				toolbar = toolbar, controls = controls, custom_controls = custom,
			})
		end
	end
	-- Only for a new action or tool: what changes while the signals are exchanged is not heard, so it
	-- is read once more after that, such as a plugin's SetActive right after CreateButton.
	if fresh then
		local signals = actions:MultiBindToChangedAsync(uris, true)
		for _, tool in found do
			if PREFIX[tool.Uri.PluginType] then table.insert(signals, tools:BindAsync(tool.Uri)) end
		end
		for _, connection in commandSignals do connection:Disconnect() end
		table.clear(commandSignals)
		for _, signal in signals do
			table.insert(commandSignals, signal:Connect(commandsChanged))
		end
		boundOwners = owners
		commandsChanged()
	end
	local changes, changed = diff("Commands", commands)
	if #seen.Tools ~= #layout or not sameRecord(seen.Tools, layout) then
		seen.Tools = layout
		changes.tools = layout
		changed = true
	end
	if changed then event(H:JSONEncode({ Plugin = { Commands = changes } })) end
end)

-- RibbonConfiguration keeps the tab order and the custom tabs.
serve("ribbonLayout", function(request, a)
	local config = plugin:GetPluginComponent("RibbonConfiguration")
	local def = config:ReloadAndGetRibbonDefinitionAsync()
	local key = function(id) return id.Type .. "_" .. id.Filename end
	if a.tabs then
		-- Keep the controls a tab already has, copy a whole tab for Tab_Duplicate, and build
		-- an IconButton for an added action as AddTools does.
		local uris
		local function control(ref)
			if ref == "Separator" then return { Type = ref, Size = "Large" } end
			if not uris then
				uris = {}
				for _, st in plugin:GetPluginComponent("Actions"):ListAsync() do
					local ref = controlRef({ Action = st.Uri })
					uris[ref] = st.Uri
					-- The startup cache may still hold pre-DataModel command names.
					local legacy = ref:match("^(.*)\31")
					if legacy and not legacy:find("\31", 1, true) then uris[legacy] = st.Uri end
				end
			end
			local u = uris[ref]
			return u and { Id = H:GenerateGUID(false), Type = "IconButton", Action = { PluginType = PREFIX[u.PluginType] and u.PluginType, PluginId = u.PluginId, DataModel = u.DataModel, Category = u.Category, ItemId = u.ItemId } }
		end
		local layout, kept = {}, {}
		for _, t in a.tabs do
			local id = { Type = if t.tools then "Custom" else "BuiltIn", Filename = t.file }
			if t.tools then
				if id.Filename == "" then
					local name = string.sub(string.gsub(string.gsub(t.name, "%s+", "_"), "[^%w_]", ""), 1, 20)
					id.Filename = string.format("%s_%s", name, H:GenerateGUID())
				end
				local old = def.TabControls[key(id)] or t.controls and { Controls = t.controls } or def.TabControls[t.source]
				local controls, own = {}, {}
				local joined = table.concat(t.tools, "\0")
				for _, tab in if old then {} else def.TabControls do
					local refs = {}
					for i, c in tab.Controls or {} do refs[i] = controlRef(c) end
					if #refs > 0 and table.concat(refs, "\0") == joined then
						controls = table.clone(tab.Controls)
						break
					end
				end
				local function remember(group)
					for _, c in group do
						local ref = controlRef(c)
						own[ref] = own[ref] or {}
						table.insert(own[ref], c)
					end
				end
				if old and old.Controls then remember(old.Controls) end
				if t.source == "BuiltIn_PluginsTab" then
					local tools = plugin:GetPluginComponent("Tools")
					for _, tool in tools:GetAsync(tools:ListAsync()) do
						if tool.Exists and PREFIX[tool.Uri.PluginType] and handlers._toolbar(tool) == "Tabs/BuiltIn_PluginsTab" then
							remember(tool.Controls)
						end
					end
				end
				if #controls == 0 then
					for _, ref in t.tools do
						local c = table.remove(own[ref] or {}, 1) or control(ref)
						if c then table.insert(controls, c) end
					end
				end
				def.TabControls[key(id)] = { Name = t.name, Controls = controls }
				kept[key(id)] = true
			end
			table.insert(layout, { Identifier = id, Visible = t.visible })
		end
		for _, entry in def.Layout.TabLayout do
			if entry.Identifier.Type == "Custom" and not kept[key(entry.Identifier)] then
				def.TabControls[key(entry.Identifier)] = nil
			end
		end
		def.Layout.TabLayout = layout
		-- An empty table counts as a list there and is refused; Studio's has its built-in tabs in it.
		if not next(def.TabControls) then
			def.TabControls.BuiltIn_HomeTab = { Name = "", Controls = {} }
		end
		config:SaveRibbonDefinitionAsync(def)
	end
	local tabs, targets = {}, {}
	for _, entry in def.Layout.TabLayout do
		local id = entry.Identifier
		local tab = def.TabControls[key(id)]
		local item = { file = id.Filename, name = tab and tab.Name or "", visible = entry.Visible ~= false }
		if id.Type == "Custom" and tab then
			item.tools = {}
			for i, c in tab.Controls or {} do
				local ref = controlRef(c)
				item.tools[i] = ref
				if c.Type == "IconButton" and c.Action and not PREFIX[c.Action.PluginType] then
					targets[ref] = c.Action
				end
			end
		end
		if id.Type ~= "Custom" or tab then table.insert(tabs, item) end
	end
	reply(request, { RibbonLayout = H:JSONEncode({ tabs = tabs }) })
	ribbonSignals.source("tabs", next(targets) and targets)
end)

-- ControlSignalStore._watchSettingActions collects all Values[].Action.
-- Share one batch with custom tabs and coalesce the initial settings fetch.
function ribbonSignals.source(id, targets)
	local previous = ribbonSignals.sources[id]
	if previous == targets or targets and sameRecord(previous, targets) and sameRecord(targets, previous) then
		return
	end
	ribbonSignals.sources[id] = targets
	if not ribbonSignals.pending then
		ribbonSignals.pending = true
		task.defer(ribbonSignals.refresh)
	end
end
function ribbonSignals.refresh()
	ribbonSignals.pending = nil
	local keys, targets, primary = {}, {}, ribbonSignals.primary
	for _, source in ribbonSignals.sources do
		for ref, uri in source do
			if not keys[ref] and not (primary and primary.keys[ref]) then
				keys[ref] = true
				table.insert(targets, uri)
			end
		end
	end
	local prior = ribbonSignals.extra
	if prior then
		if sameRecord(prior.keys, keys) and sameRecord(keys, prior.keys) then return end
		ribbonSignals.disconnect(prior)
		ribbonSignals.extra = nil
	end
	if #targets == 0 then return end
	local watch = { links = {}, keys = keys, Actions = {} }
	ribbonSignals.extra = watch
	local ok, err = pcall(ribbonSignals.bind, watch, plugin:GetPluginComponent("Actions"), targets, "Actions")
	if not watch.links then return end -- superseded while awaiting the engine
	if not ok then
		ribbonSignals.disconnect(watch)
		ribbonSignals.extra = nil
		warn(err)
		return
	end
	local states = {}
	for ref in keys do
		local st = watch.Actions[ref]
		-- Native Standalone actions may not have an engine registration.
		if not st and ref:find("\31", 1, true) then st = { Exists = false } end
		if st then table.insert(states, ribbonSignals.state(ref, st)) end
	end
	watch.Actions = nil
	if #states > 0 then event(H:JSONEncode({ RibbonCatalog = { actions = {}, settings = {}, states = states } })) end
end

-- A shown gui is drawn when the shell asks for it, so tell it about every change. Fonts and
-- images that finish loading fire no signal: look once more when it has been quiet for a while.
-- Calls `say` for a change of what is in `root`, and once more when it has settled. `wanted` leaves
-- parts of it out.
local function watchContent(root, say, wanted)
	local queued, settling, last = false, false, 0
	local function tell()
		queued = false
		say()
	end
	local function changed()
		last = os.clock()
		if not queued then
			queued = true
			task.defer(tell)
		end
		if settling then return end
		settling = true
		task.spawn(function()
			repeat task.wait(0.5) until os.clock() - last >= 0.5
			settling = false
			tell()
		end)
	end
	local links = {}
	local function add(d)
		if wanted and not wanted(d) then return end
		links[d] = d.Changed:Connect(changed)
		if d:IsA("ViewportFrame") then
			local link
			local function camera()
				if link then link:Disconnect() end
				link = d.CurrentCamera and d.CurrentCamera.Changed:Connect(changed)
			end
			d:GetPropertyChangedSignal("CurrentCamera"):Connect(camera)
			camera()
		end
	end
	for _, d in root:GetDescendants() do add(d) end
	root.DescendantAdded:Connect(function(d)
		add(d)
		if links[d] then changed() end
	end)
	root.DescendantRemoving:Connect(function(d)
		if not links[d] then return end
		links[d]:Disconnect()
		links[d] = nil
		changed()
	end)
	changed()
	return links
end

-- What plugins show over the 3D view, from CoreGui: its changes ask for a new picture, and the shell
-- leaves the mouse to the engine over what takes it.
function handlers._watchView()
	handlers._watchView = nil
	local Core, Input = game:GetService("CoreGui"), game:GetService("UserInputService")
	local own = { RobloxGui = true, RobloxGUIEditor = true, DraggerUI = true, ReniumTagEditor = true,
		ReniumHover = true, CsgNegateHighlightsContainer = true }
	local inside, told, links = {}, false, nil
	local function hover()
		local over = next(inside) ~= nil
		if not over and links then
			local at = Input:GetMouseLocation()
			for _, gui in Core:GetGuiObjectsAtPosition(at.X, at.Y) do
				over = over or gui.Active and links[gui] ~= nil
			end
		end
		if over ~= told then
			told = over
			api.plugin_hover(over)
		end
	end
	links = watchContent(Core, function()
		api.widget_changed("")
		hover()
	end, function(d)
		local top = d
		while top and top.Parent ~= Core do top = top.Parent end
		if not top or own[top.Name] then return false end
		if d:IsA("HandlesBase") or d:IsA("HandleAdornment") then
			d.MouseEnter:Connect(function() inside[d] = true hover() end)
			d.MouseLeave:Connect(function() inside[d] = nil hover() end)
			d.Destroying:Connect(function() inside[d] = nil hover() end)
		end
		return true
	end)
	Input.InputChanged:Connect(function(input)
		if input.UserInputType == Enum.UserInputType.MouseMovement then hover() end
	end)
end

local function scanWidgets()
	local byId, fresh, unpaired = {}, {}, {}
	for gui, id in guiIds do
		if gui.Parent == Guis then
			byId[id] = gui
		else
			guiIds[gui], owners[id] = nil, nil
		end
	end
	for owner, entries in Management:ListPluginGuisAsync() do
		for _, e in entries do
			if PREFIX[e.PluginType] and not byId[e.ItemId] then
				owners[e.ItemId] = owner
				table.insert(fresh, e.ItemId)
			end
		end
	end
	for _, gui in Guis:GetChildren() do
		if gui:IsA("PluginGui") and gui.Enabled and not guiIds[gui] then
			table.insert(unpaired, gui)
		end
	end
	local shown = titles()
	for _, id in fresh do
		for i, gui in unpaired do
			local own = api.guiId(gui)
			if own == id and shown[id] or not own and gui.Title == shown[id] then
				guiIds[gui], byId[id] = id, table.remove(unpaired, i)
				watchContent(gui, function()
					if guiIds[gui] and gui.Enabled then api.widget_changed(guiIds[gui]) end
				end)
				break
			end
		end
	end
	-- Also those that Studio has not shown yet and leaves out of its own list. They have no place so far.
	local unopened = {}
	for _, gui in Guis:GetChildren() do
		local id = gui:IsA("PluginGui") and api.guiId(gui)
		local owner = id and (id:match("^%a+_(user_.-%.%w+)_") or id:match("^%a+_(cloud_%d+)_"))
		if owner and not byId[id] then
			byId[id], owners[id], unopened[id] = gui, owner, true
		end
	end
	local widgets = {}
	for id, gui in byId do
		widgets[id] = {
			id = id,
			plugin_id = owners[id],
			title = gui.Title,
			kind = if unopened[id] then "Unopened" elseif gui:IsA("DockWidgetPluginGui") then "Dock" else "QWidget",
			open = gui.Enabled,
			min_size = { 0, 0 },
		}
	end
	local w, wc = diff("Widgets", widgets)
	return wc and w, byId
end

local bumpPublish = onChange(function()
	local w = scanWidgets()
	if w then
		event(H:JSONEncode({ Plugin = { Widgets = w } }))
	end
end)

local watching = false
local localPlugins, disabledPlugins = {}, {}
-- A Qt relay may not have supplied its title when the PluginGui became enabled.
function handlers._pluginTitles()
	if watching then bumpPublish() end
end
local guiLinks = {}
local function watchGui(gui)
	if gui:IsA("PluginGui") then
		guiLinks[gui] = {
			gui:GetPropertyChangedSignal("Enabled"):Connect(bumpPublish),
			gui:GetPropertyChangedSignal("Title"):Connect(bumpPublish),
		}
	end
end
local function watchGuis()
	watching = true
	for _, gui in Guis:GetChildren() do
		watchGui(gui)
	end
	Guis.ChildAdded:Connect(function(gui)
		watchGui(gui)
		if gui:IsA("PluginGui") then bumpPublish() end
	end)
	Guis.ChildRemoved:Connect(function(gui)
		if not guiLinks[gui] then return end
		for _, link in guiLinks[gui] do link:Disconnect() end
		guiLinks[gui] = nil
		bumpPublish()
	end)
end
-- A test's DataModel has panels of its own.
function handlers._panels()
	if not watching then watchGuis() end
	bumpPublish()
end
local function watch()
	if not plugin then -- The game of a test's own process.
		if not watching then watchGuis() end
		return
	end
	commandsChanged()
	if not watching then
		watchGuis()
		plugin:GetPluginComponent("Tools").Added:Connect(commandsChanged)
		focusedSession().CurrentDataModelTypeChanged:Connect(commandsChanged)
		Studio:GetPropertyChangedSignal("InstalledPluginData"):Connect(function()
			commandsChanged()
			event(H:JSONEncode({ Plugin = { Plugins = pluginList(localPlugins, disabledPlugins) } }))
		end)
	end
end

local function load(id: string)
	-- Studio loads a local plugin by putting it under its debugger and back.
	-- Studio crashes when the second reload starts before the first has settled.
	PluginDebug:DebugPluginAsync(id)
	task.wait(1)
	PluginDebug:DiscardPluginAsync(id)
end

local ops = {
	list = function()
		if api.headless then return end -- What it was told is all still there.
		-- Told once more, and what is gone by now as removed.
		for _, of in { seen.Commands, seen.Widgets } do
			for id in of do of[id] = {} end
		end
		seen.Tools = {}
	end,
	buttons = function() end,
	load = function(a)
		load(a.id)
	end,
	delete = function(a)
		plugins():DeleteLocalPluginAsync(a.id, plugins():GetLocalPluginRevisionAsync(a.id))
	end,
	cloud = function(a)
		Studio:SetPluginEnabled(a.asset, a.enabled)
	end,
	reload = function(a)
		if a.asset then
			Studio:SetPluginEnabled(a.asset, false)
			task.wait(0.5)
			Studio:SetPluginEnabled(a.asset, true)
		else
			load(a.id)
		end
	end,
	install = function(a)
		plugins():InstallCloudPluginAsync(a.asset)
	end,
	uninstall = function(a)
		if a.asset then
			plugins():UninstallCloudPluginAsync(a.id)
		else
			plugins():DeleteLocalPluginAsync(a.id, plugins():GetLocalPluginRevisionAsync(a.id))
		end
	end,
}

serve("plugin", function(request, a)
	if a.op == "open" then
		local _, byId = scanWidgets()
		local gui = byId[a.args.id]
		if not gui then
			return reply(request, { Fault = a.args.id .. " is not a known plugin widget" })
		end
		gui.Enabled = true
		local w = scanWidgets()
		return reply(request, { Plugin = { Widgets = w or { removed = {}, upserted = {} } } })
	end
	if a.op == "settled" then
		task.wait()
		return reply(request, "ExplorerActivated", true)
	end
	ops[a.op](a.args)
	refreshPlugins()
	-- The folder was read before the op ran, so it still holds a plugin the op deleted.
	localPlugins, disabledPlugins = {}, a.disabled
	for _, file in a["local"] do
		if a.op ~= "delete" and a.op ~= "uninstall" or "user_" .. file ~= a.args.id then
			table.insert(localPlugins, file)
		end
	end
	watch()
	if objs or a.op == "buttons" then -- The start page has no editor widgets to watch.
		-- Its caller wants all of it, not a list that grows.
		if objs then bumpPublish() end
		while handlers._scans > 0 do task.wait() end
	end
	if not plugin then return api.buttons(request) end
	reply(request, { Plugin = { Plugins = pluginList(localPlugins, disabledPlugins) } })
end)

-- InputActionManager/Guest/createInputInterface. Subscribe only for the lifetime
-- of the dock. Instances and edits use the same ids and history as Explorer.
local inputWatches, queued = {}, false
local function disconnectInputs()
	for _, connection in inputWatches do connection:Disconnect() end
	table.clear(inputWatches)
end

local function pluginFlag(name)
	pcall(game.DefineFastFlag, game, name, false)
	return select(2, pcall(game.GetFastFlag, game, name)) == true
end

-- Asset/asset #1 is also the entry point when the widget is closed.
pcall(function()
	game:GetService("ContextActionService").OpenInputActionManagerSignal:Connect(function(instances)
		local ids = {}
		for i, instance in instances do ids[i] = idOf(instance) end
		event(H:JSONEncode({ InputModel = H:JSONEncode({ filter = ids }) }))
	end)
end)

local function inputSnapshot(includeSchema)
	disconnectInputs()
	local cas = game:GetService("ContextActionService")
	local state = { contexts = {} }
	if includeSchema then
		state.natural = pluginFlag("IAMActionsNaturalSort")
		local tree = cas:GetInputSchemaKeyCodeTree()
		local aliases = {}
		for _, types in tree do
			for _, codes in types do
				for i, code in codes do
					aliases[code.Name] = aliases[code.Name] or game:GetService("UserInputService"):GetStringForKeyCode(code)
					codes[i] = code.Name
				end
			end
		end
		if next(aliases) then state.aliases = aliases end
		state.schema = tree
	end
	local function refresh()
		if queued then return end
		queued = true
		task.defer(function()
			queued = false
			if #inputWatches > 0 then event(H:JSONEncode(inputSnapshot(false))) end
		end)
	end
	local function watch(signal, callback)
		table.insert(inputWatches, signal:Connect(callback or refresh))
	end
	local function item(o)
		watch(o.Changed)
		return { id = idOf(o), name = o.Name }
	end
	if Run:IsEdit() then
		local starter = game:GetService("StarterPlayer")
		watch(starter:GetPropertyChangedSignal("CreateDefaultPlayerModule"))
		watch(workspace:GetPropertyChangedSignal("PlayerScriptsUseInputActionSystem"))
		local rollout = workspace.PlayerScriptsUseInputActionSystem
		state.builtin = starter.CreateDefaultPlayerModule and (rollout == Enum.RolloutState.Enabled
			or (rollout == Enum.RolloutState.Default and pluginFlag("IAMPlayerScriptsUseInputActionSystemDefault")))
	end
	local resetEditors = pluginFlag("IAMResetPropertyEditorsOnPropertyChange")
	watch(cas.InputContextsChanged)
	for _, c in cas:GetInputContexts() do
		local context = item(c)
		context.priority, context.enabled, context.sink = c.Priority, c.Enabled, c.Sink
		context.default = not c.Parent and c.Name == "Default"
		context.actions = {}
		watch(c.InputActionsChanged)
		for _, a in c:GetInputActions() do
			local action = item(a)
			action.kind, action.enabled, action.bindings = a.Type.Name, a.Enabled, {}
			watch(a.InputBindingsChanged)
			if not Run:IsEdit() then
				action.state = tostring(a:GetState())
				watch(a.StateChanged, function()
					event(H:JSONEncode({ InputModel = H:JSONEncode({ id = action.id, state = tostring(a:GetState()) }) }))
				end)
			end
			for _, b in a:GetInputBindings() do
				local data = item(b)
				data.kind = b.Type.Name
				for _, key in { "KeyCode", "PrimaryModifier", "SecondaryModifier", "Left", "Right", "Up", "Down", "Forward", "Backward" } do
					if b[key] ~= Enum.KeyCode.None then data[key] = b[key].Name end
				end
				for _, key in { "UIButton", "UIModifier" } do
					if b[key] then
						data[key] = b[key].Name
						data[key .. "Id"] = idOf(b[key])
						watch(b[key]:GetPropertyChangedSignal("Name"))
					end
				end
				for _, key in { "DisplayName", "Scale", "ClampMagnitudeToOne", "PressedThreshold", "ReleasedThreshold", "ResponseCurve", "PointerIndex" } do
					data[key] = b[key]
				end
				if resetEditors then data.ReleasedThreshold = math.min(data.ReleasedThreshold, data.PressedThreshold) end
				data.DisplayImage = b.DisplayImage.Uri
				data.Vector2Scale = { b.Vector2Scale.X, b.Vector2Scale.Y }
				data.Vector3Scale = { b.Vector3Scale.X, b.Vector3Scale.Y, b.Vector3Scale.Z }
				table.insert(action.bindings, data)
			end
			table.insert(context.actions, action)
		end
		table.insert(state.contexts, context)
	end
	return { InputModel = H:JSONEncode(state) }
end

serve("inputs", function(request, a)
	if a.op == "open" then return reply(request, inputSnapshot(true)) end
	if a.op == "close" then
		disconnectInputs()
		return reply(request, "Committed")
	end
	assert(Run:IsEdit(), "Input Action Manager")
	record(request, "Input Action Manager", function()
		local o = objs[a.id]
		if a.op == "create" then
			local parent = o
			if not parent or (parent:IsA("InputContext") and parent.Name == "Default" and not parent.Parent) then
				local storage = game:GetService("ReplicatedStorage")
				parent = storage:FindFirstChild("Inputs")
				if not parent then
					parent = Instance.new("Folder")
					parent.Name, parent.Parent = "Inputs", storage
				end
			end
			o = Instance.new(a.class)
			o.Parent = parent
		elseif a.op == "delete" then
			o.Parent = nil
			return
		elseif a.op == "duplicate" then
			o:Clone().Parent = o.Parent
			return
		end
		for k, value in a.props do
			if k == "UIButton" or k == "UIModifier" then
				value = objs[value]
				assert(not value or value:IsA("GuiButton"))
			elseif k == "DisplayImage" then value = Content.fromUri(value)
			elseif k == "Vector2Scale" then value = Vector2.new(unpack(value))
			elseif k == "Vector3Scale" then value = Vector3.new(unpack(value))
			elseif typeof(o[k]) == "EnumItem" then value = o[k].EnumType[value] end
			o[k] = value
		end
	end)
end)

-- Controller component of the document being played. The native panel owns
-- the device selection and mapping edits, the engine owns input delivery.
serve("controller", function(request, a)
	local b = plugin:GetPluginComponent("StudioDeviceEmulator")
	local id = a.id
	if controller(b, a) then -- done
	elseif a.op == "keyboard" then
		b:SendKeyboardEventAsync(id, Enum.KeyCode[a.key], a.down)
	elseif a.op == "vr" then
		b:SetVRUserCFrameActiveAsync(Enum.UserCFrame[a.part], a.active)
	elseif a.op == "sensitivity" then
		b:SetCFrameTranslationSensitivityAsync(a.value)
	elseif a.op == "recenter" then
		b:ResetVRUserCFramesAsync()
	elseif a.op == "mappings" then
		if a.reset then b:ResetToDefaultKeyMappingAsync(id) end
		local mappings = {}
		for name, key in a.keys do
			local code, direction = Enum.KeyCode[key.keyCode], Vector3.new(unpack(key.direction))
			local function read()
				return b:GetKeyboardShortcutAsync(id, code, direction)
			end
			local ok, shortcut = pcall(read)
			local keys = {}
			if ok and shortcut then
				for _, item in shortcut do table.insert(keys, item.Name) end
			end
			mappings[name] = keys
		end
		return reply(request, { ControllerMappings = H:JSONEncode({ id = id, bindings = mappings }) })
	elseif a.op == "map" then
		for _, change in a.changes do
			local keys = {}
			for i, k in change.keys do keys[i] = Enum.KeyCode[k] end
			b:UpdateKeyMappingAsync(id, keys, Enum.KeyCode[change.code], Vector3.new(unpack(change.direction)))
		end
	end
	reply(request, "Committed")
end)

-- PlayerEmulatorService fields affect only local test profiles.
do
local playerRequest
serve("player", function(request, a)
	playerRequest = request
	-- Http.handleRetry: GET retries at 2, 4 and 8 seconds, never for 4xx responses.
	local function fetch(url)
		for attempt = 0, 3 do
			if playerRequest ~= request then return {} end
			local ok, data = pcall(get, "https://" .. url)
			if ok then return data end
			if attempt == 3 or tostring(data):match("HTTP%s*4%d%d") then
				warn("Player Emulator: " .. tostring(data))
				return {}
			end
			task.wait(2 ^ (attempt + 1))
		end
	end
	local policy = "apis.roblox.com/player-policy-service/v1/player-policy-"
	local function policies(path)
		local result = {}
		for name, value in fetch(policy .. path) do
			result[name:gsub("^%l", string.upper)] = value
		end
		return result
	end
	local player = game:GetService("PlayerEmulatorService")
	local preroll = game:GetEngineFeature("StudioPrerollAdSimulation")
	if a.profile ~= "" then
		local data = H:JSONDecode(a.profile)
		if preroll then
			player.PrerollAdEnabled = data.preroll
		end
		player.PlayerEmulationEnabled = data.enabled
		player.EmulatedCountryCode = data.region
		player.EmulatedGameLocale = if data.enabled then data.locale else ""
		player.PseudolocalizationEnabled = data.enabled and data.pseudo
		player.TextElongationFactor = if data.enabled then data.elongate else 0
		player.CustomPoliciesEnabled = data.custom
		if not data.visible and next(data.policies) then
			-- A restored profile has no picker catalog. Drop retired policy keys.
			local all = policies("all-values")
			for key in data.policies do
				if all[key] == nil then data.policies[key] = nil end
			end
		end
		if playerRequest == request and next(data.policies) then
			player:SetEmulatedPolicyInfo(data.policies)
		end
		return reply(request, "Committed")
	end

	local locale = Studio.StudioLocaleId
	local choices = { preroll = preroll, regions = {}, languages = {} }
	local countries = fetch("locale.roblox.com/v1/country-regions?locale=" .. locale)
	for _, region in countries.countryRegionList or {} do
		table.insert(choices.regions, {
			region.code, region.displayName .. " (" .. region.code .. ")",
			player:RegionCodeWillHaveAutomaticNonCustomPolicies(region.code),
		})
	end
	if #choices.regions > 0 then
		choices.country = fetch("users.roblox.com/v1/users/authenticated/country-code").countryCode
	end
	local languages = fetch("locale.roblox.com/v1/locales?displayValueLocale=" .. locale)
	for _, entry in languages.data or {} do
		local loc = entry.locale
		table.insert(choices.languages, { loc.locale, loc.language.name, loc.language.languageCode })
	end
	local all = policies("all-values")
	if next(all) then
		local initial = policies("client")
		if next(initial) then
			choices.all, choices.initial = all, initial
		end
	end
	if playerRequest ~= request then return reply(request, "Committed") end
	reply(request, { PlayerChoices = H:JSONEncode(choices) })
end)
end

-- DeviceSimulatorToolbar/Src/DeviceBridgeController. Use the current place's component.
-- Activation flips the toggle's Checked, which reads back changed only frames later: until
-- it does, report the flipped value.
do
local pendingDeviceActions = {}
local registryEnabled, visibilityEnabled, deviceWatch, wasEnabled, brought, last
-- A test's own process runs no plugins. It has the public service; the shell knows the rest from the place.
local function testDevice(request, a)
	local service = game:GetService("StudioDeviceSimulatorService")
	deviceWatch = deviceWatch or service.ConfigurationChanged:Connect(function()
		handlers.device(0, '{"op":"changed"}', "")
	end)
	if a.op == "select" and a.value == "default" then
		service:StopSimulationAsync()
	elseif a.op == "select" then
		service:SetDeviceAsync(a.value)
	elseif a.op == "scale" then
		service:SetScalingModeAsync(Enum.DeviceSimulatorScalingMode[a.value])
	elseif a.op == "rotate" then
		local order = { Portrait = "LandscapeLeft", LandscapeLeft = "LandscapeRight" }
		service:SetOrientationAsync(Enum.ScreenOrientation[order[service:GetOrientationAsync().Name] or "Portrait"])
	end
	local device = service:GetDeviceAsync()
	local size = if device == "default" then Vector2.zero else service:GetResolutionAsync()
	local answer = { DeviceState = H:JSONEncode({
		enabled = true,
		current = { deviceId = device, width = size.X, height = size.Y },
		orientation = game:GetService("StudioDeviceEmulatorService"):GetCurrentOrientation().Name,
		-- It refuses to say one without a device.
		scale = if device == "default" then "" else service:GetScalingModeAsync().Name,
		dpi = 0,
		auto = false,
	}) }
	if request == 0 then event(H:JSONEncode(answer)) else reply(request, answer) end
end
-- In a one-player test only the test itself learns that its game turned the screen. A place that locks
-- the screen has done so before this runs.
if api.test then
	local emulator = game:GetService("StudioDeviceEmulatorService")
	local function turned()
		event(H:JSONEncode({ DeviceState = H:JSONEncode({ turned = emulator:GetCurrentOrientation().Name }) }))
	end
	emulator.OrientationChanged:Connect(turned)
	-- The answer comes later, and nothing may wait while this loads.
	task.spawn(turned)
end
serve("device", function(request, a)
	if not plugin then return testDevice(request, a) end
	if registryEnabled == nil then
		registryEnabled = pluginFlag("EnableDeviceSimulatorRegistry")
		visibilityEnabled = pluginFlag("EnableDeviceSimulatorDeviceVisibility")
	end
	local bridge = plugin:GetPluginComponent("StudioDeviceEmulator")
	local actions = plugin:GetPluginComponent("Actions")
	local function uriOf(item)
		return { DataModel = "Standalone", PluginId = "DeviceEmulation", Category = "Actions", ItemId = item }
	end
	local service = game:GetService("StudioDeviceSimulatorService")
	if not deviceWatch then
		local function changed()
			handlers.device(0, '{"op":"changed"}', "")
		end
		-- Switched on, the engine brings the last device back only after its first answer. A program
		-- such as rbx sets one with the service, which presses the button some steps later.
		deviceWatch = { bridge.EmulatedDeviceChanged:Connect(changed), service.ConfigurationChanged:Connect(changed) }
		deviceWatch[3] = actions:MultiBindToChangedAsync({ uriOf("Toggle") }, true)[1]:Connect(changed)
	end
	local function readToggle(item, operation, default)
		local uri = uriOf(item)
		local action = actions:GetAsync({ uri })[1]
		local checked = if action and action.Checked ~= nil then action.Checked else default
		if pendingDeviceActions[item] == checked then
			pendingDeviceActions[item] = nil
		elseif pendingDeviceActions[item] ~= nil then
			checked = pendingDeviceActions[item]
		end
		if a.op == operation then
			actions:ActivateAsync(uri)
			checked = not checked
			pendingDeviceActions[item] = checked
		end
		return checked
	end
	local enabled = readToggle("Toggle", "toggle", false)
	local fresh = a.op == "open" or a.op == "toggle" or enabled and not wasEnabled
	wasEnabled = enabled
	local registry = enabled and registryEnabled and plugin:GetPluginComponent("StudioDeviceSimulatorRegistry")
	if a.op == "select" then
		bridge:SetDeviceAndPersistAsync(a.value)
	elseif a.op == "rotate" then
		bridge:RotateDeviceToNextPosAsync()
	elseif a.op == "back" then
		bridge:MockBackButtonPressedAsync()
		return reply(request, "Committed")
	elseif a.op == "scale" then
		bridge:SetScalingModeAndPersistAsync(Enum.DeviceSimulatorScalingMode[a.value])
	elseif a.op == "calibrate" then
		bridge:SetCalibratedScreenDpiAsync(tonumber(a.value))
		bridge:SetScalingModeAndPersistAsync(Enum.DeviceSimulatorScalingMode.ScaleToPhysicalSize)
	elseif a.op == "auto" then
		if bridge:IsScreenDpiAutoDetectEnabledAsync() then
			bridge:DisableAutoDetectScreenDpiAsync()
		else
			bridge:AutoCalibrateScreenDpiAsync()
			bridge:SetScalingModeAndPersistAsync(Enum.DeviceSimulatorScalingMode.ScaleToPhysicalSize)
		end
	elseif a.op == "controls" and registry then
		local edit = H:JSONDecode(a.value)
		for _, change in edit.changes do
			local result = registry:NotifyControlChangedAsync(edit.name, change.id, change.value, edit.generation)
			assert(result.Applied, "Simulator control update failed: " .. change.id)
		end
	elseif a.op == "update" then
		local changes = H:JSONDecode(a.value)
		local function decode(devices)
			for _, d in devices do
				d.deviceForm = Enum.DeviceForm[d.deviceForm]
				d.platform = Enum.Platform[d.platform]
			end
			return devices
		end
		bridge:UpdateDevicesAsync(decode(changes.creates), decode(changes.updates), changes.removals)
	end
	local function encode(d)
		local data = table.clone(d)
		data.deviceForm = d.deviceForm.Name
		data.platform = d.platform.Name
		return data
	end
	-- The engine answers in its next step, however much it is asked.
	local function together(jobs)
		local answers = handlers._all(jobs)
		for i, answer in answers do
			assert(answer[1], answer[2])
			answers[i] = answer[2]
		end
		return table.unpack(answers, 1, #jobs)
	end
	local current, resolution, scale, dpi, auto, devices, hidden, simulators = together({
		function() return bridge:GetCurrentlyEmulatedDeviceAsync() end,
		-- A program can give the device another one. Without a device it refuses to say.
		function() return select(2, pcall(service.GetResolutionAsync, service)) end,
		function() return bridge:GetScalingModeAsync() end,
		function() return bridge:GetCalibratedScreenDpiAsync() end,
		function() return bridge:IsScreenDpiAutoDetectEnabledAsync() end,
		function()
			return (a.op == "list" or enabled and (fresh or a.op == "update")) and bridge:GetDeviceListWithMetadataAsync()
		end,
		function()
			return enabled and game:GetEngineFeature("DeviceSimulatorToolbarHide") and not readToggle("ShowToolbar", "toolbar", true)
		end,
		function() return registry and registry:GetRegisteredSimulatorsAsync() end,
	})
	-- A program's device is there before the toolbar, which goes with it unless somebody used it.
	if not enabled then
		brought = current.deviceId ~= "default" and (brought or current.deviceId ~= last)
	elseif request ~= 0 and a.op ~= "open" and a.op ~= "list" and a.op ~= "changed" then
		brought = false
	elseif brought and current.deviceId == "default" then
		enabled, wasEnabled = false, false
		task.delay(0.3, function()
			if bridge:GetCurrentlyEmulatedDeviceAsync().deviceId == "default" and brought then
				-- Several events can have come here, and a second press opens it again.
				brought = false
				handlers.device(0, '{"op":"toggle"}', "")
			end
		end)
	end
	last = current.deviceId
	current = encode(current)
	if typeof(resolution) == "Vector2" then
		current.width, current.height = resolution.X, resolution.Y
	end
	local state = {
		enabled = enabled or brought and current.deviceId ~= "default",
		brought = brought,
		visibility = visibilityEnabled,
		current = current,
		orientation = game:GetService("StudioDeviceEmulatorService"):GetCurrentOrientation().Name,
		scale = scale.Name,
		dpi = dpi,
		auto = auto,
		toolbar_hidden = hidden,
	}
	if devices then
		state.devices = {}
		for i, d in devices do
			state.devices[i] = encode(d)
		end
	elseif a.op == "manage" then
		-- DeviceManagerDialog's platform choices, and Toolbar's memory tiers per platform, which
		-- it asks for only with the DeviceSimulatorNominalMemory engine feature. Reading the
		-- member can fail too ("not available for this component"), so it stays inside pcall.
		local tiers = {}
		state.platforms = {}
		state.nominal = game:GetEngineFeature("DeviceSimulatorNominalMemory")
		for i, p in Enum.Platform:GetEnumItems() do
			state.platforms[i] = p.Name
			if not state.nominal then continue end
			local ok, list = pcall(function()
				return bridge:GetPerformanceSimulationMemoryTiersAsync(p)
			end)
			if ok and type(list) == "table" and #list > 0 then
				list = table.clone(list)
				table.sort(list)
				tiers[p.Name] = list
			end
		end
		state.tiers = if next(tiers) then tiers else nil
	end
	if registry and not hidden then
		if fresh or a.op == "toolbar" then
			state.registry = simulators
		end
		local jobs = {}
		for i, sim in simulators do
			state.dynamic = state.dynamic or {}
			jobs[i] = function()
				state.dynamic[sim.Name] = registry:GetSimulatorDynamicStateAsync(sim.Name, {})
			end
		end
		together(jobs)
	end
	local answer = { DeviceState = H:JSONEncode(state) }
	if request == 0 then event(H:JSONEncode(answer)) else reply(request, answer) end
end)
end

local find, lower = string.find, string.lower

local function readProp(o: any, k: string)
	return o[k]
end

handlers._probe = function(inst: Instance, className: string)
	local names = Reflection:GetPropertyNames(className)
	if type(names) ~= "table" then
		return {}
	end
	local out = {}
	local n = 0
	for _, k in names do
		if pcall(readProp, inst, k) then
			n += 1
			out[n] = k
		end
	end
	return out
end

serve("propertyPlayback", function(request, a)
	local sound = objs[a.id]
	if a.action == "Play" then
		if sound:IsA("Sound") and sound.IsPaused then sound:Resume() else sound:Play() end
	elseif a.action == "Pause" then
		sound:Pause()
	elseif a.action == "Stop" then
		sound:Stop()
	end
	reply(request, "Committed")
end)
serve("propertyChoices", function(request, a)
	local source = a.source
	local names, colors = {}, {}
	if source == "Tags" then
		local collection = game:GetService("CollectionService")
		names = collection:GetAllTags()
		-- For tags the parallel u32 channel carries usage counts (Studio 0x7c391b1).
		colors = table.create(#names)
		for i, tag in names do
			colors[i] = #collection:GetTagged(tag)
		end
	elseif source == "BrickColor" or source == "BrickColorNumber" then
		-- Both pickers show the name on hover and apply the swatch by number.
		local function add(color)
			local hex = color.Color:ToHex()
			table.insert(names, handlers._formatProperty("BrickColor", color, hex))
			table.insert(colors, tonumber(hex, 16))
		end
		while true do
			local ok, color = pcall(BrickColor.palette, #names)
			if not ok then break end
			add(color)
		end
		-- The picker's extra numbers follow the palette.
		for number in (a.name or ""):gmatch("%d+") do
			add(BrickColor.new(tonumber(number)))
		end
	elseif source == "FontWeight" or source == "FontStyle" then
		for _, item in Enum[source]:GetEnumItems() do
			table.insert(names, item.Name)
		end
	elseif source == "ImportAnimation" then
		-- AssetPicker StudioProvider uses this prompt for Animation and AnimationGraph.
		local ok, id = pcall(function() return plugin:PromptForExistingAssetId("Animation") end)
		if ok and (tonumber(id) or 0) > 0 then
			local market = game:GetService("MarketplaceService")
			local found, info = pcall(market.GetProductInfoAsync, market, id, Enum.InfoType.Asset)
			if found and Enum.AssetType:FromValue(info.AssetTypeId) then names[1] = int(info.AssetId) end
		end
	elseif source == "InputBinding" then
		-- InputAction.Type belongs to the binding's parent, which need
		-- not be in the inspector's selection or its property cache.
		for _, id in H:JSONDecode(a.name) do
			local binding = objs[id]
			local parent = binding and binding.Parent
			if parent and parent:IsA("InputAction") and not table.find(names, parent.Type.Name) then
				table.insert(names, parent.Type.Name)
			end
		end
	elseif source == "CollisionGroup" then
		-- The completer gathers names used by parts as well as registered
		-- groups (0x7c0b0ad, 0x7c0b152), including unregistered names.
		local seen = {}
		local function add(name)
			if name ~= "" and not seen[name] then
				seen[name] = true
				table.insert(names, name)
			end
		end
		for _, part in game:GetDescendants() do
			if part:IsA("BasePart") then add(part.CollisionGroup) end
		end
		for _, group in game:GetService("PhysicsService"):GetRegisteredCollisionGroups() do
			add(group.name)
		end
	elseif source == "SurfaceSlot" then
		local mesh = objs[a.id].Parent
		table.insert(names, "")
		if mesh and mesh:IsA("MeshPart") then
			for _, name in mesh:GetSurfaceSlotsAsync() do
				table.insert(names, name)
			end
		end
	elseif source == "MaterialVariant" or source == "MaterialOverride" then
		local material = if source == "MaterialOverride" then a.name:match("([^.]+)Name$") else nil
		-- Paired name and base material. Same-name variants of different materials
		-- are distinct entries, including variants nested in folders.
		for _, child in game:GetService("MaterialService"):GetDescendants() do
			if child:IsA("MaterialVariant") and (not material or child.BaseMaterial.Name == material) then
				table.insert(names, child.Name)
				table.insert(names, child.BaseMaterial.Name)
			end
		end
		if material then
			table.insert(names, material)
			table.insert(names, material)
		end
	end
	reply(request, { PropertyChoices = { source = source, names = names, colors = colors } })
end)

-- Property items whose value lives behind a method instead of a reflected
-- setter. The member set is instance-specific, so do not cache it per class.
local function behaviorObjects()
	local service = game:FindService("AuroraScriptService")
	if service then return service:getBehaviorObjects() end
end
local function components(inst)
	local out = {}
	if inst:IsA("Terrain") then
		for _, material in Enum.Material:GetEnumItems() do
			local ok, color = pcall(inst.GetMaterialColor, inst, material)
			if ok then out["MaterialColors." .. material.Name] = color end
		end
	elseif inst:IsA("MaterialService") then
		-- The Material Overrides descriptors (GrassName, etc.) are not
		-- scriptable. The service exposes the corresponding editor API.
		for _, material in Enum.Material:GetEnumItems() do
			local ok, name = pcall(inst.GetBaseMaterialOverride, inst, material)
			if ok then
				out["Material Overrides." .. material.Name .. "Name"] = if name == material.Name then "" else name
			end
		end
	elseif inst:IsA("Path2D") then
		for i, point in inst:GetControlPoints() do
			for _, name in {"Position", "LeftTangent", "RightTangent"} do
				out["Control Points." .. i .. "." .. name] = point[name]
			end
		end
	elseif inst.ClassName == "AnimationPlayer" or inst.ClassName == "AnimationTrack" then
		for key, default in inst:GetParameterDefaults() do
			local value = inst:GetParameter(key)
			out["Parameters." .. key] = if value == nil then default else value
		end
	end
	return out
end
handlers._propertyComponents = function(inst)
	local class = inst.ClassName
	local result
	if class == "Terrain" or class == "MaterialService" or class == "Path2D" or class == "AnimationPlayer" or class == "AnimationTrack" then
		local ok, data = pcall(components, inst)
		if ok then result = data end
	end
	local ok, behaviors = pcall(behaviorObjects)
	if ok and behaviors then
		for _, behavior in behaviors do
			local valid, bound = pcall(behavior.IsOnInstance, behavior, inst)
			if valid then
				result = result or {}
				result["Behaviors." .. behavior.Name] = bound
			end
		end
	end
	return result
end
handlers._setPropertyComponent = function(inst, path, value, expression, axis)
	local category, name = path:match("^([^.]+)%.(.+)$")
	if expression then
		value = handlers._evaluateProperty(value, components(inst)[path], axis)
	end
	if category == "MaterialColors" then
		inst:SetMaterialColor(Enum.Material[name], value)
	elseif category == "Material Overrides" then
		inst:SetBaseMaterialOverride(Enum.Material[name:match("^(.+)Name$")], value)
	elseif category == "Control Points" then
		local index, field = name:match("^(%d+)%.(.+)$")
		local i = tonumber(index)
		local point = inst:GetControlPoint(i)
		point[field] = value
		inst:UpdateControlPoint(i, point)
	elseif category == "Parameters" then
		inst:SetParameter(name, value)
	elseif category == "Behaviors" then
		for _, behavior in behaviorObjects() do
			if behavior.Name == name then
				if value then behavior:AddTo(inst) else behavior:RemoveFrom(inst) end
				return
			end
		end
		error(name)
	else
		error(path)
	end
end

-- Same security filter and descriptor fields as PropertiesPlugin's createStudioReflection.
local propertyFilter
local function filter()
	if not propertyFilter then
		local caps = {}
		for _, cap in Enum.SecurityCapability:GetEnumItems() do
			if cap ~= Enum.SecurityCapability.RobloxEngine then
				table.insert(caps, cap)
			end
		end
		propertyFilter = { Security = SecurityCapabilities.new(table.unpack(caps)) }
	end
	return propertyFilter
end

-- An internal service reports an empty ClassName. Reflection has no entry for "" (0x5281bb0),
-- but the object is an Instance. GetPropertyNames would omit the inherited members.
handlers._propertyList = function(class: string)
	return Reflection:GetPropertiesOfClass(if class == "" then "Instance" else class, filter())
end

-- Picking reads the live camera, but the edit viewport only renders on request.
-- Coalesce a plugin's writes and ignore poses already presented by the shell or tour.
-- Without a window nobody asks, and a player's camera moves on every frame.
if not api.standalone and not api.test and not api.headless then
	local connection, pose, focus, fov
	local pending = false
	function handlers._cameraApplied(camera)
		pose, focus, fov = camera.CFrame, camera.Focus, camera.FieldOfView
	end
	local function sync()
		pending = false
		local camera = workspace.CurrentCamera
		if camera and (camera.CFrame ~= pose or camera.Focus ~= focus or camera.FieldOfView ~= fov) then
			handlers._cameraApplied(camera)
			api.cameraChanged()
		end
	end
	local function changed(property)
		if not property or property == "ProjectionType" or property == "OrthographicSize"
			or property == "OrthographicMode" or property == "ViewStretch" then
			pose = nil
		elseif property ~= "CFrame" and property ~= "Focus" and property ~= "FieldOfView" then
			return
		end
		if not pending then
			pending = true
			task.defer(sync)
		end
	end
	local function bind(initial)
		if connection then connection:Disconnect() end
		local camera = workspace.CurrentCamera
		if not camera then return end
		connection = camera.Changed:Connect(changed)
		if initial then handlers._cameraApplied(camera) else changed() end
	end
	bind(true)
	workspace:GetPropertyChangedSignal("CurrentCamera"):Connect(bind)
end

do
-- Studio's DataModel marks itself dirty only for what it saves: an instance whose ancestors and
-- itself are Archivable and of Serialized classes, and of a property, a Serialized one. The
-- engine also exempts instances it flags in a per-instance component Luau cannot read; its own
-- close asks nothing after changes to these.
local exempt = { "ScriptDebugger", "StatsItem" }
if not api.headless then table.insert(exempt, "Camera") end
local savedClass, savedProps = {}, {}
handlers._saved = function(inst: Instance, prop: string?): boolean
	-- Navigating the view moves its camera. Other camera edits and children go in the file.
	if (prop == "CFrame" or prop == "Focus") and inst == workspace.CurrentCamera then
		return false
	end
	-- In Team Create each editor gets its own camera as the session begins. Roblox never has it.
	if (prop == "CurrentCamera" and inst == workspace or inst:IsA("Camera") and inst.Parent == workspace) and api.inTeam() then
		return false
	end
	-- Any editor or plugin there makes a service by asking for it. What it sets then counts by itself.
	if (not prop or prop == "Parent") and inst.Parent == game and api.inTeam() then
		return false
	end
	-- The engine writes this one while it saves: it is in the file, and nobody changed anything.
	if inst.Name == "InsertionHash" and inst.ClassName == "StringValue" and inst.Parent == game:GetService("InsertService") then
		return false
	end
	local at: Instance? = inst
	-- Archivable itself isn't serialized. Changing it adds or removes the whole subtree.
	local archive = prop == "Archivable"
	while at and at ~= game do
		local class = at.ClassName
		if savedClass[class] == nil then
			local info = Reflection:GetClass(class, filter())
			local saved = info ~= nil and info.Serialized == true
			for _, base in exempt do
				saved = saved and not at:IsA(base)
			end
			savedClass[class] = saved
		end
		if not savedClass[class] or not (at.Archivable or at == inst and archive) then
			return false
		end
		at = at.Parent
	end
	-- Outside the DataModel: ItemChanged's Parent change of an instance that has just left it,
	-- such as a CoreGui preview going. DescendantRemoving asked while it was still in place.
	if not at then
		return false
	end
	-- BasePart saves both color properties as Color3uint8. ItemChanged reports
	-- the public property, whose own descriptor is not marked Serialized.
	if not prop or archive or prop == "Parent" or (prop == "Color" or prop == "BrickColor") and inst:IsA("BasePart") then
		return true
	end
	local props = savedProps[inst.ClassName]
	if not props then
		props = {}
		for _, p in handlers._propertyList(inst.ClassName) do
			props[p.Name] = p.Serialized == true
		end
		savedProps[inst.ClassName] = props
	end
	return props[prop] == true
end

-- Studio flags a property item modified (0x7b990c0) only for descriptors that support styling,
-- the check GetStyled makes, and then by IsPropertyModified's comparison with the class prototype.
-- With a name, whether that property is one of them.
local stylable = {}
handlers._modified = function(inst: Instance, name: string?)
	local class = inst.ClassName
	local names = stylable[class]
	if not names then
		names = {}
		for _, p in handlers._propertyList(class) do
			if pcall(inst.GetStyled, inst, p.Name) then
				names[p.Name] = true
			end
		end
		stylable[class] = names
	end
	if name then
		return names[name] == true
	end
	local out = {}
	for n in names do
		local ok, modified = pcall(inst.IsPropertyModified, inst, n)
		if ok and modified then
			table.insert(out, n)
		end
	end
	return out
end

-- PhysicalPropertiesItem's check (0x7c27fe0): a part starts from its material's value, a
-- MaterialVariant from MaterialService's override variant for its base material, else the base
-- material's (0x4d08d00); other classes stay unset.
handlers._physics = function(inst: Instance)
	if inst:IsA("BasePart") then
		return inst.CurrentPhysicalProperties
	elseif inst:IsA("MaterialVariant") then
		local base, service = inst.BaseMaterial, inst:FindFirstAncestorOfClass("MaterialService")
		local override = service and service:GetMaterialVariant(base, service:GetBaseMaterialOverride(base))
		return override and override.CustomPhysicalProperties or PhysicalProperties.new(base)
	end
end
-- `rows` names the class's rows, see members.rs. Also returns { name, type } for those no script can
-- read, of the types luau.rs reads from the engine.
local natives = {
	bool = true, string = true, int = true, int64 = true, float = true, double = true,
	Vector2 = true, Vector3 = true, CoordinateFrame = true,
}
handlers._describe = function(inst: Instance, className: string, rows: { [string]: boolean }?)
	local out, native = {}, {}
	for _, prop in handlers._propertyList(className) do
		local kind = prop.Type
		if rows and not rows[prop.Name] then
			continue
		end
		local readable = prop.Permits.Read and pcall(readProp, inst, prop.Name)
		if not readable and rows and (kind.EnumType or natives[kind.EngineType]) then
			table.insert(native, { prop.Name, kind.EnumType or kind.EngineType })
			readable = true
		end
		if readable then
			local choices = {}
			if kind.EnumType then
				for _, item in Enum[kind.EnumType]:GetEnumItems() do
					table.insert(choices, item.Name)
				end
			end
			table.insert(out, {
				name = prop.Name, owner = prop.Owner, category = prop.Display.Category,
				-- A number names its engine type: float and double edit in a spin box, int64 in a line edit.
				kind = if kind.EngineType == "ContentId" or kind.ScriptType == "number" then kind.EngineType
					else kind.ScriptType or kind.EngineType,
				asset_type = if prop.ContentType then tostring(prop.ContentType) else nil,
				instance_type = kind.InstanceType,
				-- Scripts cannot set a MeshPart's mesh; the widget does ("mesh" in asset_import.luau).
				readonly = not prop.Permits.Write
					and not (prop.Owner == "MeshPart" and (prop.Name == "MeshContent" or prop.Name == "MeshId")),
				choices = choices,
			})
			-- Reflection omits Workspace's Server Authority aliases. The widget
			-- has separate descriptors for them, each with its own visibility.
			if className == "Workspace" and rows and rows[prop.Name .. "Alias"] then
				local alias = table.clone(out[#out])
				alias.name = prop.Name .. "Alias"
				table.insert(out, alias)
				table.insert(native, { alias.name, kind.EnumType or kind.EngineType })
			end
		end
	end
	return H:JSONEncode({ out, native })
end

-- Text syntax for the engine value types that don't have a dedicated wire primitive.
-- Keep construction in the engine so that the normal property setter validates the result.
handlers._formatProperty = function(kind, v, hex)
	-- SecurityCapabilities uses the same formatter as tostring (0x3415e10).
	if kind == "Faces" then
		local names = {}
		for _, item in Enum.NormalId:GetEnumItems() do
			if v[item.Name] then table.insert(names, item.Name) end
		end
		return table.concat(names, ", ")
	elseif kind == "Font" then
		return v.Family .. ", " .. v.Weight.Name .. ", " .. v.Style.Name
	elseif kind == "TweenInfo" then
		return table.concat({v.Time,v.EasingStyle.Name,v.EasingDirection.Name,v.DelayTime,v.RepeatCount,tostring(v.Reverses)},", ")
	elseif kind == "BrickColor" then
		-- The swatch is the palette colour, even when BasePart.Color differs.
		return v.Number .. ", " .. (hex or v.Color:ToHex()) .. ", " .. v.Name
	elseif kind == "Content" then
		return v.Uri or ""
	elseif kind == "NumberRange" then
		return v.Min .. ", " .. v.Max
	elseif kind == "Rect" then
		return tostring(v.Min) .. ", " .. tostring(v.Max)
	elseif kind == "UDim" then
		return v.Scale .. ", " .. v.Offset
	elseif kind == "PhysicalProperties" then
		return table.concat({v.Density, v.Friction, v.Elasticity, v.FrictionWeight, v.ElasticityWeight, v.AcousticAbsorption}, ", ")
	elseif kind == "NumberSequence" or kind == "ColorSequence" then
		local points = {}
		for i, point in v.Keypoints do
			local t, value = point.Time, point.Value
			points[i] = if kind == "NumberSequence" then table.concat({t, value, point.Envelope}, ", ")
				else table.concat({t, value.R, value.G, value.B}, ", ")
		end
		return table.concat(points, "; ")
	end
	return tostring(v)
end

-- Properties/Util/Expressions and createGuestEditing evaluate x for each instance.
-- What numbers make of a value, by the same rules as the shell's for numbers typed without sums.
local function shortUDim(n)
	return if math.abs(n) <= 1 or n % 1 ~= 0 then UDim.new(n, 0) else UDim.new(0, n)
end
local fromNumbers = {
	Vector2 = function(a, b) return Vector2.new(a, b or a) end,
	Vector3 = function(a, b, c) return if b then Vector3.new(a, b, c or 0) else Vector3.new(a, a, a) end,
	NumberRange = function(a, b)
		b = b or a
		return NumberRange.new(math.min(a, b), math.max(a, b))
	end,
	UDim = function(a, b) return if b then UDim.new(a, b) else shortUDim(a) end,
	UDim2 = function(a, b, c, d)
		if c then return UDim2.new(UDim.new(a, b), if d then UDim.new(c, d) else shortUDim(c)) end
		return UDim2.new(shortUDim(a), shortUDim(b or a))
	end,
	Rect = function(a, b, c, d)
		if not c then a, b, c, d = 0, 0, a, b or a end
		return Rect.new(math.min(a, c), math.min(b, d), math.max(a, c), math.max(b, d))
	end,
	Color3 = function(a, b, c)
		b, c = b or a, c or a
		local n = if math.max(a, b, c) > 1 then 255 else 1
		return Color3.new(a / n, b / n, c / n)
	end,
}
handlers._evaluateProperty = function(text, current, axis)
	if axis then
		local kind = typeof(current)
		if kind == "CFrame" then
			local a, b, c = current:ToOrientation()
			local v = { current.X, current.Y, current.Z, math.deg(a), math.deg(b), math.deg(c) }
			if axis > 6 then
				axis = if axis == 7 then 1 else 4
				local whole = handlers._evaluateProperty(text, Vector3.new(v[axis], v[axis + 1], v[axis + 2]))
				v[axis], v[axis + 1], v[axis + 2] = whole.X, whole.Y, whole.Z
			else
				v[axis] = handlers._evaluateProperty(text, v[axis])
			end
			local rotation = if axis <= 3 then current.Rotation else CFrame.fromOrientation(math.rad(v[4]), math.rad(v[5]), math.rad(v[6]))
			return CFrame.new(v[1], v[2], v[3]) * rotation
		elseif kind == "NumberRange" then
			local n = handlers._evaluateProperty(text, if axis == 1 then current.Min else current.Max)
			return if axis == 1 then NumberRange.new(n, math.max(n, current.Max))
				else NumberRange.new(math.min(current.Min, n), n)
		elseif kind == "UDim2" and axis > 4 then
			local part = handlers._evaluateProperty(text, if axis == 5 then current.X else current.Y)
			return if axis == 5 then UDim2.new(part, current.Y) else UDim2.new(current.X, part)
		elseif kind == "Vector3" or kind == "UDim2" then
			local v = if kind == "Vector3" then {current.X, current.Y, current.Z}
				else {current.X.Scale, current.X.Offset, current.Y.Scale, current.Y.Offset}
			v[axis] = handlers._evaluateProperty(text, v[axis])
			return if kind == "Vector3" then Vector3.new(table.unpack(v)) else UDim2.new(table.unpack(v))
		end
		local n = 0
		local formatted = handlers._formatProperty(kind, current)
		local value = formatted:gsub("[^,;%s]+", function(s)
			n += 1
			return if n == axis then tostring(handlers._evaluateProperty(text, tonumber(s))) else s
		end)
		return handlers._parseProperty(kind, value)
	end
	local kind = typeof(current)
	if kind == "UDim2" and text:match("^{[^{}]*}$") then
		text ..= "," .. text
	end
	text = text:gsub("[{}]", ""):gsub(";", ",")
	local expression, problem = game:GetService("LuauExpressionService"):CreateExpression(text)
	assert(expression, problem)
	local result = expression:Evaluate({x = current})
	assert(not result.Error, result.Error)
	local values = result.Results
	local value = values[1]
	if typeof(value) == "number" and fromNumbers[kind] then
		return fromNumbers[kind](table.unpack(values))
	end
	assert(typeof(value) == kind)
	return value
end

local constructors = {
	Vector2 = Vector2.new, Rect = Rect.new, NumberRange = NumberRange.new,
	UDim = UDim.new, PhysicalProperties = PhysicalProperties.new,
}
local function numbers(text)
	local args = {}
	for n in text:gmatch("[^,%s{}]+") do
		table.insert(args, (assert(tonumber(n))))
	end
	return table.unpack(args)
end
handlers._parseProperty = function(kind, text)
	if constructors[kind] then
		return constructors[kind](numbers(text))
	elseif kind == "Content" then
		return if text == "" then Content.none else Content.fromUri(text)
	elseif kind == "BrickColor" then
		local number = text:match("^(%d+), %x+, ") or text
		return BrickColor.new(tonumber(number) or (text:match("^#%x+$") and Color3.fromHex(text)) or text)
	elseif kind == "Font" then
		if text == "" then return Font.fromEnum(Enum.Font.SourceSans) end
		local family, weight, style = text:match("^([^,]+),%s*(%w+),%s*(%w+)$")
		return if family then Font.new(family, Enum.FontWeight[weight], Enum.FontStyle[style]) else Font.new(text)
	elseif kind == "Faces" or kind == "Axes" or kind == "SecurityCapabilities" then
		local faces = {}
		local items = if kind == "Faces" then Enum.NormalId elseif kind == "Axes" then Enum.Axis else Enum.SecurityCapability
		for name in text:gmatch("%w+") do
			table.insert(faces, items[name])
		end
		if kind == "SecurityCapabilities" then return SecurityCapabilities.new(table.unpack(faces)) end
		if kind == "Axes" then return Axes.new(table.unpack(faces)) end
		return Faces.new(table.unpack(faces))
	elseif kind == "NumberSequence" or kind == "ColorSequence" then
		local points = {}
		for point in text:gmatch("[^;]+") do
			local t, x, y, z = numbers(point)
			table.insert(points, if kind == "NumberSequence" then NumberSequenceKeypoint.new(t, x, y or 0)
				else ColorSequenceKeypoint.new(t, Color3.new(x, y, z)))
		end
		return if kind == "NumberSequence" then NumberSequence.new(points) else ColorSequence.new(points)
	end
	error("Unsupported property type " .. kind)
end
end

handlers._search = function(needle: string, limit: number)
	if limit <= 0 then
		return 0, {}, {}, {}, {}, {}
	end
	local all = game:GetDescendants()
	local insts, parents, indices, classes, names = {}, {}, {}, {}, {}
	local n = 0
	local childIdx = {}
	local function parentIndex(parent: Instance?, inst: Instance): number
		if not parent then
			return 0
		end
		local pmap = childIdx[parent]
		if not pmap then
			pmap = {}
			for j, kid in parent:GetChildren() do
				pmap[kid] = j - 1
			end
			childIdx[parent] = pmap
		end
		return pmap[inst] or 0
	end
	if #needle == 0 then
		for _, inst in all do
			local parent = inst.Parent
			n += 1
			insts[n] = inst
			parents[n] = parent
			indices[n] = parentIndex(parent, inst)
			classes[n] = inst.ClassName
			names[n] = inst.Name
			if n >= limit then
				break
			end
		end
		return n, insts, parents, indices, classes, names
	end
	local nameCache = {}
	local classCache = {}
	for _, inst in all do
		local name = inst.Name
		local hit = nameCache[name]
		local cls = nil
		if hit == false then
			cls = inst.ClassName
			local chit = classCache[cls]
			if chit == false then
				continue
			end
			if chit == nil then
				chit = find(lower(cls), needle, 1, true) ~= nil
				classCache[cls] = chit
				if not chit then
					continue
				end
			end
		elseif hit == nil then
			hit = find(lower(name), needle, 1, true) ~= nil
			nameCache[name] = hit
			if not hit then
				cls = inst.ClassName
				local chit = classCache[cls]
				if chit == nil then
					chit = find(lower(cls), needle, 1, true) ~= nil
					classCache[cls] = chit
				end
				if not chit then
					continue
				end
			end
		end
		local parent = inst.Parent
		n += 1
		insts[n] = inst
		parents[n] = parent
		indices[n] = parentIndex(parent, inst)
		classes[n] = cls or inst.ClassName
		names[n] = name
		if n >= limit then
			break
		end
	end
	return n, insts, parents, indices, classes, names
end

-- One invalidation per snapshot. Disconnect on the first change or when the
-- panel closes. No per-frame work and no reads on unrelated transactions.
local subscriptions = {}
local function unwatch(source)
	local connections = subscriptions[source]
	if not connections then return end
	subscriptions[source] = nil
	for _, connection in connections do connection:Disconnect() end
end
local function invalidate(source)
	if subscriptions[source] then
		unwatch(source)
		event(H:JSONEncode({EditorChanged=source}))
	end
end
local function watchEditor(source)
	unwatch(source)
	local connections = {}
	subscriptions[source] = connections
	local function changed()
		if subscriptions[source] == connections then invalidate(source) end
	end
	return function(signal, listener)
		table.insert(connections, signal:Connect(listener or changed))
	end
end
local tagWorld
local function clearTagWorld()
	unwatch("TagAdornments")
	if tagWorld then tagWorld:Destroy() tagWorld=nil end
end
serve("unwatchEditor", function(request, source)
	if source=="Tags" then clearTagWorld() end
	unwatch(source)
	reply(request, {EditorChanged=source})
end)

-- Find in All Scripts: each script's text comes when it changes, and a word when there are
-- other scripts or other names for them.
serve("scripts", function(request)
	local classes = { Script = true, LocalScript = true, ModuleScript = true, AuroraScript = true }
	local paths, named = {}, { [game] = true }
	local watch = watchEditor("Scripts")
	local function other(obj)
		if classes[obj.ClassName] then invalidate("Scripts") end
	end
	watch(game.DescendantAdded, other)
	watch(game.DescendantRemoving, other)
	for _, obj in game:GetDescendants() do
		if classes[obj.ClassName] then
			table.insert(paths, { idOf(obj), obj:GetFullName(), obj.ClassName, #obj.Name })
			if editor then handlers._watchSource(obj) end
			watch(obj.AncestryChanged)
			while obj and not named[obj] do
				named[obj] = true
				watch(obj:GetPropertyChangedSignal("Name"))
				obj = obj.Parent
			end
		end
	end
	-- FindReplaceAll's useLiveSearchingSetting and useMaxResultsSetting.
	local function read(key, fallback)
		local ok, value = pcall(function() return settings().Studio[key] end)
		if ok then return value end
		return fallback
	end
	reply(request, { ScriptIndex = {
		paths = paths, limit = read("MaxFindReplaceAllResults", 20000), live = read("EnableFindOnType", true),
	} })
end)

serve("findScript", function(request, a)
	local script = game:GetService("ScriptRegistrationService"):GetSourceContainerByScriptGuid("{" .. a.guid .. "}")
	local paths = if script then { { idOf(script), script:GetFullName(), script.ClassName, #script.Name } } else {}
	reply(request, { ScriptIndex = { paths = paths, limit = 0, live = true } })
end)

-- Tag Editor reads the same CollectionService and Selection used by Explorer.
-- The shell groups, filters and chooses the operations and attribute values.
local Collection = game:GetService("CollectionService")
local Selection = game:GetService("Selection")
do
local function tagFolders()
	local folders = Collection:GetTagged("TagEditorTagContainer")
	local default = game:GetService("ServerStorage"):FindFirstChild("TagList")
	if default then
		local index = table.find(folders, default)
		if index then table.remove(folders, index) end
		table.insert(folders, 1, default)
	end
	return folders
end

-- TagManager.new converts the default folder's Folder tags when the plugin loads.
if Run:IsEdit() and tagFolders()[1] and tagFolders()[1]:FindFirstChildWhichIsA("Folder") then
	task.defer(event, H:JSONEncode({ EditorChanged = "LegacyTags" }))
end

do
-- WorldProvider membership is ranked by Rust. Native adornments stay in
-- CoreGui, outside the document, and follow their targets without frame work.
local function billboard(obj, values, icons, top, size)
	local n = #values
	if n==0 then return end
	local gui = Instance.new("BillboardGui")
	gui.Adornee, gui.AlwaysOnTop = obj, top
	gui.Size = if icons then UDim2.fromScale(n,1) else UDim2.fromScale(10,n)
	gui.SizeOffset, gui.ExtentsOffsetWorldSpace = Vector2.new(0.5,0.5), Vector3.one
	if n>1 then
		local layout = Instance.new("UIListLayout",gui)
		if icons then
			layout.FillDirection, layout.Padding = Enum.FillDirection.Horizontal, UDim.new(0.125,0)
		else
			layout.SortOrder = Enum.SortOrder.LayoutOrder
		end
	end
	for i, value in values do
		local item
		if icons and not value.text then
			item = Instance.new("ImageLabel")
			item.Image = value.image or "rbxasset://textures/TagEditor/famfamfam.png"
			if value.offset then
				item.ImageRectSize = Vector2.new(size[1]-0.5,size[2]-0.5)
				item.ImageRectOffset = Vector2.new(value.offset[1]+0.25,value.offset[2]+0.25)
			end
		else
			item = Instance.new("TextLabel")
			item.TextScaled, item.Text = true, if icons then value.text else value
			if not icons then
				item.TextSize, item.Font = 20, Enum.Font.SourceSansBold
				item.TextColor3, item.TextStrokeTransparency = Color3.new(1,1,1), 0
				item.TextXAlignment, item.TextYAlignment = Enum.TextXAlignment.Left, Enum.TextYAlignment.Bottom
			end
		end
		item.BackgroundTransparency, item.LayoutOrder = 1,i
		item.Size = if icons then UDim2.fromScale(1/n,1) else UDim2.fromScale(1,1/n)
		item.Parent = gui
	end
	gui.Parent = tagWorld
end

local function adornTags(parts, size)
	clearTagWorld()
	if #parts==0 or not subscriptions.Tags then return end
	tagWorld = Instance.new("Folder")
	tagWorld.Name, tagWorld.Archivable = "ReniumTagEditor", false
	local watch = watchEditor("TagAdornments")
	for _, part in parts do
		local obj = objs[part.id]
		if not obj or not obj:IsDescendantOf(workspace) then continue end
		local attachment = obj.ClassName=="Attachment"
		for i=1,3 do
			local rgb = part.colors[i]
			if not rgb then continue end
			local shape
			if i==3 then
				shape = Instance.new("SphereHandleAdornment")
				shape.Transparency, shape.AlwaysOnTop = 0.3,part.top
				if part.top then shape.ZIndex=1 end
			elseif attachment then
				shape = Instance.new("BoxHandleAdornment")
				shape.Size, shape.Transparency = Vector3.one*1.5,0.3
			else
				shape = Instance.new("SelectionBox")
				shape.StudioSelectionBox = true
				shape.LineThickness = if i==1 then 0.03 else 0.05
				if i==1 then
					shape.SurfaceTransparency, shape.SurfaceColor3 = 0.7, Color3.new(table.unpack(rgb))
				end
			end
			if attachment then
				shape.Adornee, shape.CFrame = obj.Parent, obj.CFrame
				watch(obj:GetPropertyChangedSignal("CFrame"), function() shape.CFrame=obj.CFrame end)
			else
				shape.Adornee = obj
			end
			shape.Color3, shape.Parent = Color3.new(table.unpack(rgb)),tagWorld
		end
		billboard(obj,part.icons,true,part.top,size)
		billboard(obj,part.labels,false,part.top,size)
	end
	tagWorld.Parent = game:GetService("CoreGui")
end

serve("readTags", function(request, world)
	local selected, tags, seen, assigned = Selection:Get(), {}, {}, {}
	local parts, tracked = {}, {}
	local watch = watchEditor("Tags")
	local camera = world and workspace.CurrentCamera
	local mesh
	if world then
		watch(workspace:GetPropertyChangedSignal("CurrentCamera"))
		mesh = select(2,pcall(game.DefineFastFlag,game,"TagEditorVisualizeMeshParts",false))==true
		if camera then
			local eye = camera.CFrame.Position
			watch(camera:GetPropertyChangedSignal("CFrame"),function()
				if (camera.CFrame.Position-eye).Magnitude>50 then invalidate("Tags") end
			end)
		end
	else
		clearTagWorld()
	end
	local function membership(name)
		watch(Collection:GetInstanceAddedSignal(name))
		watch(Collection:GetInstanceRemovedSignal(name))
	end
	membership("TagEditorTagContainer")
	for _, item in selected do
		for _, name in Collection:GetTags(item) do table.insert(assigned, name) end
	end
	for _, folder in tagFolders() do
		watch(folder.ChildAdded)
		watch(folder.ChildRemoved)
		for _, tag in folder:GetChildren() do
			if not tag:IsA("Configuration") or seen[tag.Name] then continue end
			seen[tag.Name] = true
			watch(tag.AttributeChanged)
			watch(tag:GetPropertyChangedSignal("Name"))
			membership(tag.Name)
			local color = tag:GetAttribute("Color")
			if camera and tag:GetAttribute("Visible")
				and (tag:GetAttribute("DrawType")~="None" or tag:GetAttribute("ShowText")) then
				for _, obj in Collection:GetTagged(tag.Name) do
					if tracked[obj] or not obj:IsDescendantOf(workspace) then continue end
					tracked[obj] = true
					local pos, size
					if obj.ClassName=="Model" then pos, size = obj:GetPivot().Position, obj:GetExtentsSize()
					elseif obj.ClassName=="Attachment" then pos, size = obj.WorldPosition, Vector3.zero
					elseif obj.ClassName=="Part" or (mesh and obj:IsA("BasePart")) then pos, size = obj.Position, obj.Size
					else continue end
					local delta = pos-camera.CFrame.Position
					if delta:Dot(camera.CFrame.LookVector)>0 then
						table.insert(parts, {id=idOf(obj), angular=size.Magnitude/delta.Magnitude, tags=Collection:GetTags(obj)})
					end
				end
			end
			table.insert(tags, {id=idOf(tag), name=tag.Name, group=tag:GetAttribute("Group"),
				icon=tag:GetAttribute("Icon"), visible=tag:GetAttribute("Visible"), draw=tag:GetAttribute("DrawType"),
				top=tag:GetAttribute("AlwaysOnTop"), text=tag:GetAttribute("ShowText"),
				color=if typeof(color) == "Color3" then {color.R,color.G,color.B} else nil})
		end
	end
	-- TagEditor's defineLuaFlags: DefineFastFlag returns the live value; GetFastFlag fails until it runs.
	local _, separate = pcall(game.DefineFastFlag, game, "TagEditorShowTextSeparately", false)
	local _, versioned = pcall(game.DefineFastFlag, game, "TagEditorVersionedUris", false)
	reply(request, { Tags = H:JSONEncode({ tags=tags, parts=parts, assigned=assigned, count=#selected,
		separate=separate == true, versioned=versioned == true }) })
end)

serve("editTags", function(request, a)
	if a.worldParts then
		adornTags(a.worldParts,a.iconSize)
		return acknowledge(request)
	end
	if a.select then
		Selection:Set(Collection:GetTagged(a.select))
		return acknowledge(request)
	end
	local legacy = {}
	local default = tagFolders()[1]
	if a.migrate then
		for _, old in if default then default:GetChildren() else {} do
			if old:IsA("Folder") then table.insert(legacy, old) end
		end
		if #legacy == 0 then return acknowledge(request) end
		if select(2, pcall(game.DefineFastFlag, game, "TagEditorShowTextSeparately", false)) == true then
			a.attributes.ShowText = false
		end
	end
	record(request, a.label, function()
		-- TagManager.new: ValueBase children become attributes, then defaults fill the rest.
		for _, old in legacy do
			local tag = Instance.new("Configuration")
			tag.Name = old.Name
			for _, item in old:GetChildren() do
				if item:IsA("ValueBase") then tag:SetAttribute(item.Name, item.Value) end
			end
			for key, value in a.attributes do
				if tag:GetAttribute(key) == nil then tag:SetAttribute(key, value) end
			end
			tag.Parent, old.Parent = default, nil
		end
		if #legacy > 0 then
			api.echo(string.format("TagEditor: Converted %d tags to attribute-based format.", #legacy))
			Collection:AddTag(default, "TagEditorTagContainer")
		end
		if a.assign ~= nil then
			for _, obj in Selection:Get() do
				if a.assign then Collection:AddTag(obj, a.name) else Collection:RemoveTag(obj, a.name) end
			end
		end
		if a.create then
			local folders = tagFolders()
			for _, folder in folders do
				if folder:FindFirstChild(a.create) then return end
			end
			local parent = folders[1]
			if not parent then
				parent = Instance.new("Folder")
				parent.Name = "TagList"
				parent.Parent = game:GetService("ServerStorage")
				Collection:AddTag(parent, "TagEditorTagContainer")
			end
			local tag = Instance.new("Configuration")
			tag.Name = a.create
			for key, value in a.attributes do
				tag:SetAttribute(key, if key == "Color" then Color3.new(table.unpack(value)) else value)
			end
			tag.Parent = parent
		end
		for _, id in a.ids or {} do
			local tag = objs[id]
			if a.delete or a.rename then
				for _, obj in Collection:GetTagged(tag.Name) do
					Collection:RemoveTag(obj, tag.Name)
					if a.rename then Collection:AddTag(obj, a.rename) end
				end
				if a.delete then tag.Parent = nil else tag.Name = a.rename end
			else
				tag:SetAttribute(a.key, if a.key == "Color" then Color3.new(table.unpack(a.value)) else a.value)
			end
		end
	end)
end)

end

-- StyleBase values don't go through ReflectionService's Instance properties.
-- Keep typed values in the edit VM and expose the tree and value types to Rust.
local Starter = game:GetService("StarterGui")
local Replicated = game:GetService("ReplicatedStorage")
-- The view makes these too, and the place would count as changed by its first picture.
for _, class in { "Lighting", "VideoScreenCaptureService" } do
	pcall(game.GetService, game, class)
end
local function styleRoots()
	local roots = {}
	for _, obj in Selection:Get() do
		for _, class in {"LayerCollector", "StarterGui", "Workspace"} do
			local root = if obj:IsA(class) then obj else obj:FindFirstAncestorWhichIsA(class)
			if not root then continue end
			local link, node = nil, obj
			while node and node ~= root.Parent do
				link = node:FindFirstChildWhichIsA("StyleLink")
				if link then break end
				node = node.Parent
			end
			if not link or not link.StyleSheet then roots[root] = link or false end
			break
		end
	end
	return roots
end

local function styleSelector(rule)
	local ok, info = pcall(function() return game:GetService("StylingService"):GetStyleInfo(rule) end)
	if ok and info.SelectorChains[1] then
		local chain = info.SelectorChains[1]
		return chain[#chain]
	end
end

local function stylePreview(rule,class)
	local ok, sample = pcall(Instance.new,class)
	if not ok then return end
	if not sample:IsA("GuiObject") then sample:Destroy() return end
	-- Those it stands in, as `TextButton` of its `:Hover`, then those for the whole class.
	local rules, node = {}, rule
	while node:IsA("StyleRule") do
		table.insert(rules, node)
		node = node.Parent
	end
	local sheet=rule:FindFirstAncestorWhichIsA("StyleSheet")
	for _,source in if sheet then {sheet,table.unpack(sheet:GetDerives())} else {} do
		local own=source:GetStyleRules()
		table.sort(own,function(a,b) return a.Priority>b.Priority end)
		for _,other in own do
			if other.Selector==class then table.insert(rules,other) end
		end
	end
	local function read(key)
		local default=sample[key]
		for _,source in rules do
			-- The name of a token that nothing defines comes back as it is.
			local value=source:GetPropertyResolved(key)
			if typeof(value)==typeof(default) then return value end
		end
		return default
	end
	local function color(key)
		local c=read(key)
		return {c.R,c.G,c.B}
	end
	local size=read("Size")
	local preview={size={size.X.Scale,size.X.Offset,size.Y.Scale,size.Y.Offset},background=color("BackgroundColor3"),
		transparency=read("BackgroundTransparency"),visible=read("Visible")}
	if sample:IsA("TextLabel") or sample:IsA("TextButton") or sample:IsA("TextBox") then
		preview.text,preview.color,preview.fontSize=read("Text"),color("TextColor3"),read("TextSize")
	end
	sample:Destroy()
	return preview
end

local selectors = setmetatable({}, { __mode = "k" })
serve("styles", function(request, a)
	-- Until its next step the engine tells the class of a changed selector as it was.
	local chosen = objs[a.id]
	if chosen and chosen:IsA("StyleRule") and selectors[chosen] ~= chosen.Selector then
		selectors[chosen] = chosen.Selector
		task.wait()
	end
	local nodes, values, probes = {}, {}, {}
	for _, name in a.probes do
		local enum, feature = name:match("^Enum/(.+)$"), name:match("^GetEngineFeature/(.+)$")
		local ok, value = pcall(function()
			if feature then return game:GetEngineFeature(feature) end
			if not enum then return game:DefineFastFlag(name, false) end
			local items = {}
			for _, item in Enum[enum]:GetEnumItems() do table.insert(items, item.Name) end
			return items
		end)
		if ok and value then probes[name] = value end
	end
	local watch = watchEditor("Styles")
	watch(Replicated.DescendantAdded)
	watch(Replicated.DescendantRemoving)
	watch(Starter:GetPropertyChangedSignal("StudioInsertWidgetLayerCollectorAutoLinkStyleSheet"))
	watch(Starter:GetPropertyChangedSignal("StudioDefaultStyleSheet"))
	local base, auto = Starter.StudioDefaultStyleSheet, Starter.StudioInsertWidgetLayerCollectorAutoLinkStyleSheet
	local result = {root=idOf(Replicated),nodes=nodes,values=values,selected=a.id,link=next(styleRoots())~=nil,
		probes=probes}
	for _, item in Replicated:GetDescendants() do
		if item:IsA("Folder") and (item:FindFirstAncestorWhichIsA("StyleBase") or item:GetAttribute("StyleCategory")=="Themes") then
			watch(item.Changed)
			table.insert(nodes,{id=idOf(item),parent=idOf(item.Parent),name=item.Name,class="Folder",
				category=item:GetAttribute("StyleCategory")})
			continue
		end
		if item:IsA("StyleDerive") then watch(item:GetPropertyChangedSignal("StyleSheet")) end
		if not item:IsA("StyleBase") then continue end
		watch(item.Changed)
		watch(item.AttributeChanged)
		local rule = item:IsA("StyleRule")
		if rule then watch(item.StyleRulePropertyChanged) end
		local id = idOf(item)
		local derives = {}
		if not rule then
			for _, target in item:GetDerives() do table.insert(derives,idOf(target)) end
		end
		table.insert(nodes,{id=id,parent=idOf(item.Parent),name=item.Name,class=item.ClassName,
			priority=if rule then item.Priority else nil, selector=if rule then item.Selector else nil,
			error=if rule and item.SelectorError~="" then item.SelectorError else nil,
			category=item:GetAttribute("StyleCategory"),base=item==base,auto=item==auto,derives=derives})
		if id ~= a.id then continue end
		if rule or #derives>0 and not probes.StyleEditorSupportTransitions2 then
			local sheet = if rule then item:FindFirstAncestorWhichIsA("StyleSheet") else item
			local ok, chain = pcall(function() return game:GetService("StylingService"):GetStyleSheetDerivesChain(sheet) end)
			if ok then
				local tokens = {}
				for _, source in chain do
					if source == sheet and not (rule and probes.StyleEditorFixSameSheetTokens) then continue end
					for key, value in source:GetAttributes() do
						if key == "StyleCategory" then continue end
						local kind = typeof(value)
						tokens[key] = {key=key,kind=kind,value=handlers._formatProperty(kind,value),source=source.Name}
					end
				end
				if next(tokens) then result.inherited = tokens end
			end
		end
		if rule then
			local selector = styleSelector(item)
			if selector and selector.Class~="" then
				result.properties=Reflection:GetStyledPropertyNames(selector.Class)
				if item.SelectorError=="" and (not selector.Queries or #selector.Queries==0) then
					local ok,preview=pcall(stylePreview,item,selector.Class)
					if ok then result.preview=preview end
				end
			end
			if selector and #selector.Tags>0 and selector.Name=="" then
				local selection, count = Selection:Get(), 0
				for _, obj in selection do
					if selector.Class~="" and obj.ClassName~=selector.Class then count=-1 break end
					local all=true
					for _,tag in selector.Tags do if not obj:HasTag(tag) then all=false break end end
					if all then count+=1 end
				end
				if #selection>0 and count>=0 then
					result.variant=if count==0 then "Apply" elseif count==#selection then "Remove" else "Mixed"
				end
			end
			for key,v in item:GetPropertyTransitions() do
				if typeof(v)=="TweenInfo" then
					table.insert(values,{key=key,kind="TweenInfo",value=handlers._formatProperty("TweenInfo",v)})
				end
			end
		end
		for key,value in (if rule then item:GetProperties() else item:GetAttributes()) do
			if key == "StyleCategory" then continue end
			local kind,choices=typeof(value),nil
			local items=if kind=="EnumItem" then value.EnumType elseif kind=="Font" then Enum.Font else nil
			if items then
				choices={}
				for _,choice in items:GetEnumItems() do
					if choice~=Enum.Font.Unknown then table.insert(choices,choice.Name) end
				end
			end
			table.insert(values,{key=key,kind=kind,value=handlers._formatProperty(kind,value),choices=choices})
		end
	end
	reply(request,{Styles=H:JSONEncode(result)})
end)

local function styleValue(a)
	if a.clear then return nil end
	local v = a.value
	if type(v)=="string" and v:sub(1,1)=="$" then return v end
	if a.kind == "Color3" then return Color3.new(table.unpack(v)) end
	if a.kind == "UDim2" then return UDim2.new(table.unpack(v)) end
	if a.kind == "UDim" then return UDim.new(table.unpack(v)) end
	if a.kind == "Vector2" then return Vector2.new(table.unpack(v)) end
	if a.kind == "Vector3" then return Vector3.new(table.unpack(v)) end
	if a.kind == "NumberRange" then return NumberRange.new(table.unpack(v)) end
	if a.kind == "CFrame" then
		if #v==6 then
			return CFrame.new(v[1],v[2],v[3])*CFrame.Angles(math.deg(v[4]),math.deg(v[5]),math.deg(v[6]))
		end
		return CFrame.new(table.unpack(v))
	end
	if a.kind == "Rect" then return Rect.new(table.unpack(v)) end
	if a.kind == "Font" and v:match("^%w+$") then return Font.fromEnum(Enum.Font[v]) end
	if a.kind == "Font" or a.kind == "BrickColor" or a.kind == "Content"
		or a.kind == "ColorSequence" or a.kind == "NumberSequence" then
		return handlers._parseProperty(a.kind,v)
	end
	if a.kind == "EnumItem" then return Enum[v[1]][v[2]] end
	if a.kind == "TweenInfo" then
		return if v then TweenInfo.new(v[1],Enum.EasingStyle[v[2]],Enum.EasingDirection[v[3]],v[4] or 0,v[5] or false,v[6] or 0) else TweenInfo.new()
	end
	return v
end

serve("editStyles", function(request,a)
	local custom
	if a.initialize and game:GetEngineFeature("CustomizedDefaultInstances") then
		custom = plugin:GetPluginComponent("CustomizedDefaultInstances"):GetCustomizedStylablePropertiesAsync()
	end
	if a.select then
		Selection:Set({objs[a.select]})
		return acknowledge(request)
	end
	record(request,a.label,function()
		local created = {}
		local function resolve(id) return if id and id<0 then created[-id] else objs[id] end
		local function insertDerive(sheet, target, old)
			if not target then return end
			if old then
				for _, link in sheet:GetChildren() do
					if not link:IsA("StyleDerive") or link.StyleSheet~=old then continue end
					link.StyleSheet=target
					local i,j=link.Name:find(old.Name,1,true)
					if i and j then link.Name=link.Name:sub(1,i-1)..target.Name..link.Name:sub(j+1) end
					return
				end
			end
			if a.ordered then
				local refs=sheet:GetDerives()
				table.insert(refs,target)
				sheet:SetDerives(refs)
			else
				local link=Instance.new("StyleDerive")
				link.Name="Derive from "..target.Name
				link.Parent=sheet
				link.StyleSheet=target
			end
		end
		for _, op in a.ops do
			local obj=resolve(op.id)
			if op.class then
				obj=Instance.new(op.class)
				table.insert(created,obj)
			elseif op.clone then
				obj=obj:Clone()
				table.insert(created,obj)
			end
			if op.name then obj.Name=op.name end
			if op.selector then obj.Selector=op.selector end
			if op.priority then obj.Priority=op.priority end
			if op.category then obj:SetAttribute("StyleCategory",op.category) end
			if op.parent then obj.Parent=resolve(op.parent) end
			if op.delete then obj.Parent=nil end
			if op.base then Starter.StudioDefaultStyleSheet=obj end
			if op.auto~=nil then Starter.StudioInsertWidgetLayerCollectorAutoLinkStyleSheet=if op.auto then obj else nil end
			if op.derives then
				local refs={}
				for _,id in op.derives do table.insert(refs,resolve(id)) end
				obj:SetDerives(refs)
			end
			if op.removeDerives then
				for _,id in op.removeDerives do
					local target=resolve(id)
					if target then
						for _,link in obj:GetChildren() do
							if link:IsA("StyleDerive") and link.StyleSheet==target then link:Remove() end
						end
					end
				end
			end
			if op.insertDerives then
				for _,id in op.insertDerives do
					insertDerive(obj,resolve(id),op.replaceDerive and resolve(op.replaceDerive))
				end
			end
			if op.defaults then
				local defaults = custom or {}
				for class,props in defaults do
					for name in props do if op.ignore[name] then props[name]=nil end end
				end
				for class,properties in op.defaults do
					if defaults[class] or (class=="InputActionLabel" and not game:GetEngineFeature("UIInputActionLabel"))
						or (class=="UIShadow" and not custom) then continue end
					defaults[class]={}
					for key,spec in properties do defaults[class][key]=styleValue(spec) end
				end
				for class,values in defaults do
					local rule=Instance.new("StyleRule")
					rule.Name,rule.Selector=class,class
					for name,value in values do rule:SetProperty(name,value) end
					rule.Parent=obj
				end
			end
			if op.link or op.variant=="Apply" then
				local sheet=if op.link then obj else obj:FindFirstAncestorWhichIsA("StyleSheet")
				local links={}
				for root,old in styleRoots() do
					local link=old or Instance.new("StyleLink")
					link.StyleSheet=sheet
					if not old then link.Parent=root end
					table.insert(links,link)
				end
				if op.link and #Selection:Get()==1 and #links==1 then Selection:Set(links) end
			end
			if op.variant then
				local selector=styleSelector(obj)
				for _, target in Selection:Get() do
					for _,tag in selector.Tags do
						if op.variant=="Apply" then target:AddTag(tag) else target:RemoveTag(tag) end
					end
				end
			end
			if op.key then
				local value=styleValue(op)
				if op.default then
					local info=styleSelector(obj)
					local sample=Instance.new(if info and info.Class~="" then info.Class else op.default)
					value=sample[op.key]
					sample:Destroy()
				end
				if op.transition then obj:SetPropertyTransition(op.key,value)
				elseif obj:IsA("StyleRule") then obj:SetProperty(op.key,value)
				else obj:SetAttribute(op.key,value) end
			end
		end
		invalidate("Styles")
	end)
end)
end

-- Read pixels through the active document's asset service. The shell renders
-- the preview and all controls; only the final Rect enters change history.
if Run:IsEdit() then
	game:GetService("GuiService").Open9SliceEditor:Connect(function(obj)
		local valid = obj:IsA("ImageLabel") or obj:IsA("ImageButton")
		event(H:JSONEncode({ OpenSlice = if valid then idOf(obj) else 0 }))
	end)
end

serve("sliceSource", function(request, id)
	local obj = objs[id]
	local image = game:GetService("AssetService"):CreateEditableImageAsync(obj.ImageContent)
	local offset, size = obj.ImageRectOffset, obj.ImageRectSize
	local crop
	if size.X == 0 or size.Y == 0 then
		offset, size = Vector2.zero, image.Size
	elseif size.X < 0 or size.Y < 0 or offset.X < 0 or offset.Y < 0
		or offset.X + size.X > image.Size.X or offset.Y + size.Y > image.Size.Y
		or size.X % 1 ~= 0 or size.Y % 1 ~= 0 or offset.X % 1 ~= 0 or offset.Y % 1 ~= 0 then
		-- ReadPixelsBuffer only accepts integer pixel bounds. Let the preview
		-- sample the original texture for fractional and mirrored rectangles.
		crop = {offset.X, offset.Y, size.X, size.Y}
		offset, size = Vector2.zero, image.Size
	end
	local ok, pixels = pcall(image.ReadPixelsBuffer, image, offset, size)
	image:Destroy()
	if not ok then error(pixels) end
	local tint, rect = obj.ImageColor3, obj.SliceCenter
	send(request, H:JSONEncode({ SlicePixels = {
		size = {size.X, size.Y}, tint = {tint.R, tint.G, tint.B}, crop = crop,
		rect = {rect.Min.X, rect.Max.X, rect.Min.Y, rect.Max.Y},
	} }), false, buffer.tostring(pixels))
end)

serve("setSliceCenter", function(request, a)
	record(request, "9SliceEditor changed SliceCenter", function()
		objs[a.id].SliceCenter = Rect.new(table.unpack(a.rect))
	end)
end)

do
local function decorationsEnabled()
	return select(2,pcall(game.GetFastFlag,game,"UIEditorSelectObjectsWithDecorations")) == true
end

-- InstanceInfo.hasEnabledDecorations considers both pseudo-elements and
-- actual children. Only strokes require a positive thickness.
local function decorated(obj)
	for _, pseudo in {"::UIBlur","::UIStroke","::UIShadow"} do
		local ok, enabled = pcall(obj.GetStyled,obj,"Enabled",pseudo)
		if ok and enabled and obj:GetStyled("Transparency",pseudo) < 1
			and (pseudo ~= "::UIStroke" or obj:GetStyled("Thickness",pseudo) > 0) then return true end
	end
	for _, child in obj:GetChildren() do
		local stroke = child:IsA("UIStroke")
		if (stroke or child:IsA("UIBlur") or child:IsA("UIShadow"))
			and child:GetStyled("Enabled") and child:GetStyled("Transparency") < 1
			and (not stroke or child:GetStyled("Thickness") > 0) then return true end
	end
	return false
end

-- UIEditor InstanceInfo.isVisible and Extents2D.refreshVisibility: a target's
-- corner or center counts when no opaque object above it covers that point.
-- Selected objects never cover. Only targets with a covered point are sent.
local function shown(obj, decorations)
	if not obj:IsA("GuiObject") or not obj:GetStyled("Visible") then return false end
	local parent = obj.Parent
	while not (parent and parent:IsA("ScreenGui") and parent.Enabled) do
		if not parent or not (parent:IsA("Folder") or parent:IsA("GuiObject") and parent.Visible) then return false end
		parent = parent.Parent
	end
	if obj:GetStyled("BackgroundTransparency") < 1 or (decorations and decorated(obj)) then return true end
	if obj:IsA("ImageLabel") or obj:IsA("ImageButton") then
		return obj:GetStyled("Image") ~= "" and obj:GetStyled("ImageTransparency") < 1
	end
	return (obj:IsA("TextLabel") or obj:IsA("TextButton")) and obj:GetStyled("Text") ~= ""
		and obj:GetStyled("TextTransparency") < 1
end

-- Select.getGuiObjectsAtPoint filters before Alt-cycling and double clicks.
serve("guiHits", function(request, point)
	local hits, decorations, corner = {}, decorationsEnabled(), handlers._screen().Min
	for _, obj in game:GetService("StarterGui"):GetGuiObjectsAtPosition(point[1] + corner.X, point[2] + corner.Y) do
		if shown(obj, decorations) then table.insert(hits, idOf(obj)) end
	end
	reply(request, { GuiHits = hits })
end)

serve("guiOcclusion", function(request, ids)
	local decorations = decorationsEnabled()
	local gui, selected, masks = game:GetService("StarterGui"), {}, {}
	for _, id in ids do if objs[id] then selected[objs[id]] = true end end
	for _, obj in gui:GetDescendants() do
		if not shown(obj, decorations) then continue end
		local p, s, mask = obj.AbsolutePosition, obj.AbsoluteSize, 0
		for bit, at in {p, p + Vector2.new(s.X, 0), p + Vector2.new(0, s.Y), p + s, p + s / 2} do
			for _, hit in gui:GetGuiObjectsAtPosition(at.X, at.Y) do
				if hit == obj then
					mask += 2 ^ (bit - 1)
					break
				elseif not selected[hit] and hit:GetStyled("BackgroundTransparency") <= 0 and shown(hit, false) then
					break
				end
			end
		end
		if mask ~= 31 then table.insert(masks, {idOf(obj), mask}) end
	end
	reply(request, { GuiOcclusion = masks })
end)

-- UIEditor/TextEditor.startEditingInstance: a focused CoreGui TextBox styled like the instance
-- lies over it; losing focus is one waypoint. Studio empties the instance meanwhile, so a
-- placeholder shows through, one that sizes itself collapses, and padding, outline and scale are
-- missing: here it takes every letter at once and only does not draw them.
local textBox: TextBox? = nil
serve("editGuiText", function(request, id)
	if textBox then
		textBox:ReleaseFocus()
	elseif id ~= 0 then
		local obj = objs[id]
		local text = obj:GetStyled("Text")
		local root = game:GetService("CoreGui"):FindFirstChild("RobloxGUIEditor") or Instance.new("Folder")
		root.Name, root.Parent = "RobloxGUIEditor", game:GetService("CoreGui")
		local folder = root:FindFirstChild("TextEditor") or Instance.new("Folder")
		folder.Name, folder.Parent = "TextEditor", root
		local gui, box = Instance.new("ScreenGui", folder), Instance.new("TextBox")
		local scale, node = Instance.new("UIScale", box), obj
		while node:IsA("GuiBase2d") do
			local own = node:FindFirstChildOfClass("UIScale")
			if own then scale.Scale *= own.Scale end
			node = node.Parent
		end
		local function place()
			box.Position = UDim2.fromOffset(obj.AbsolutePosition.X, obj.AbsolutePosition.Y)
			box.Size = UDim2.fromOffset(obj.AbsoluteSize.X / scale.Scale, obj.AbsoluteSize.Y / scale.Scale)
		end
		place()
		local moved = {
			obj:GetPropertyChangedSignal("AbsolutePosition"):Connect(place),
			obj:GetPropertyChangedSignal("AbsoluteSize"):Connect(place),
		}
		for _, child in obj:GetChildren() do
			if child:IsA("UIPadding") or child:IsA("UIGradient") or child:IsA("UITextSizeConstraint")
				or child:IsA("UIStroke") and child.ApplyStrokeMode == Enum.ApplyStrokeMode.Contextual then
				child:Clone().Parent = box
			end
		end
		box.BackgroundTransparency, box.BorderSizePixel = 1, 0
		-- Studio copies Font, which is Unknown for most families, and leaves a turned label's box straight.
		box.Rotation = obj.AbsoluteRotation
		for _, name in { "FontFace", "TextColor3", "TextSize", "TextScaled", "TextWrapped", "TextXAlignment", "TextYAlignment", "LineHeight", "TextStrokeColor3", "TextStrokeTransparency" } do
			box[name] = obj:GetStyled(name)
		end
		box.Text, box.Parent = text, gui
		local letters, cut = obj.MaxVisibleGraphemes, obj.TextTruncate
		obj.MaxVisibleGraphemes, obj.TextTruncate = 0, Enum.TextTruncate.None
		textBox = box
		box:GetPropertyChangedSignal("Text"):Connect(function() obj.Text = box.Text end)
		box.FocusLost:Once(function()
			obj.Text, obj.MaxVisibleGraphemes, obj.TextTruncate = box.Text, letters, cut
			for _, connection in moved do connection:Disconnect() end
			textBox = nil
			gui:Destroy()
			History:SetWaypoint("Text Changed")
			event(H:JSONEncode({ GuiTextEdited = id }))
		end)
		box.ClearTextOnFocus = false
		box:CaptureFocus()
	end
	reply(request, "Committed", true)
end)

local function udim2(value: UDim2)
	return {value.X.Scale, value.X.Offset, value.Y.Scale, value.Y.Offset}
end

serve("guiLayout", function(request, only)
	local decorations = decorationsEnabled()
	local gui = game:GetService("StarterGui")
	local screen = handlers._screen()
	local corner = screen.Min
	local objects, among = {}, nil
	if only.ids then
		among = {}
		for _, id in only.ids do table.insert(among, objs[id]) end
	end
	for _, obj in among or gui:GetDescendants() do
		if not obj:IsA("GuiObject") then continue end
		local parent = obj:FindFirstAncestorWhichIsA("GuiBase2d")
		if not parent or not obj:FindFirstAncestorOfClass("ScreenGui") then continue end
		local pos, size, anchor = obj.AbsolutePosition, obj.AbsoluteSize, obj:GetStyled("AnchorPoint")
		local origin, span = parent.AbsolutePosition - corner, parent.AbsoluteSize
		local parentRect = {origin.X, origin.Y, span.X, span.Y}
		local pad = parent:FindFirstChildWhichIsA("UIPadding")
		if pad then
			local x, y = pad.PaddingLeft + pad.PaddingRight, pad.PaddingTop + pad.PaddingBottom
			span -= Vector2.new(x.Scale * span.X + x.Offset, y.Scale * span.Y + y.Offset)
		end
		table.insert(objects, {
			id = idOf(obj), parent = idOf(parent), visible = shown(obj, decorations),
			rect = {pos.X - corner.X, pos.Y - corner.Y, size.X, size.Y}, parent_rect = parentRect, angle = obj.AbsoluteRotation,
			anchor = {anchor.X, anchor.Y}, span = {span.X, span.Y},
			position = udim2(obj:GetStyled("Position")), size = udim2(obj:GetStyled("Size")),
		})
	end
	reply(request, { GuiLayout = { viewport = { screen.Width, screen.Height }, objects = objects } })
end)
end

do
	-- DraggerSchemaCore/getSelectableWithCache: an attachment or constraint selects itself and a
	-- locked part nothing; a part, Model or Tool selects its topmost Model or Tool below
	-- Workspace, or itself as a sub-part.
	local function selectable(object: Instance, sub: boolean): Instance?
		if object:IsA("Attachment") or object:IsA("Constraint") or object:IsA("WeldConstraint")
			or object:IsA("NoCollisionConstraint") then
			return object
		end
		if object:IsA("BasePart") then
			if object.Locked then
				return nil
			end
		elseif not (object:IsA("Model") or object:IsA("Tool")) then
			return nil
		end
		if sub then
			return object
		end
		local found, parent = object, object.Parent
		while parent do
			if (parent:IsA("Model") or parent:IsA("Tool")) and parent ~= workspace then
				found = parent
			end
			parent = parent.Parent
		end
		return found
	end

	-- shouldSelectSubPart: with DraggerSolveConstraints on, Physical Draggers Select Scope By
	-- Default, flipped by Alt.
	local function subPart(alt: boolean): boolean
		local scope = game:GetService("StudioService").DraggerSolveConstraints
			and settings().Studio["Physical Draggers Select Scope By Default"]
		return (scope == true) ~= alt
	end

	-- SelectionCycleCache: the ray's selectable sub-parts, kept while the camera and the cursor
	-- (within 2 px) stay put.
	local cycle = { hits = {}, index = 0, at = Vector2.zero, eye = Vector3.zero }

	-- getMouseTarget and SelectionCycleCache share this precedence. Cycling
	-- also filters out each previous gizmo with the same params as the parts.
	local function gizmoHit(origin: Vector3, direction: Vector3, params: RaycastParams, hit: RaycastResult?)
		local gizmo = Studio:GizmoRaycast(origin, direction, params)
		if gizmo and (Studio.DrawConstraintsOnTop or not hit or gizmo.Distance < hit.Distance) then
			return gizmo
		end
		return nil
	end

	-- Ready.render's AnimatedHoverBox while Show Hover Over is on: a PVInstance's outline (Highlight,
	-- ReservedId Hover) and bounding box (SelectionBox) as Selection.RenderMode asks, in Hover Over
	-- Color, or the Active colours on the selection's last item (ShowActiveInstanceHighlight);
	-- Animate Hover Over swings it toward the selection colour, timed from when the box mounted.
	local hover = { target = nil, mounted = false, start = 0, shown = {} }
	local PERIOD = { VerySlow = 2, Slow = 1, Medium = 0.5, Fast = 0.25, VeryFast = 0.1 }
	local function setHover(object: Instance?)
		game:GetService("StudioService").HoverInstance = object
		if not object then handlers._hoverGuide() end
		if object == hover.target then
			return
		end
		hover.target = object
		local run, studio = game:GetService("RunService"), settings().Studio
		run:UnbindFromRenderStep("ReniumHover")
		if hover.ancestry then hover.ancestry:Disconnect() hover.ancestry = nil end
		for _, shown in hover.shown do
			shown:Destroy()
		end
		table.clear(hover.shown)
		local mounted = object ~= nil
			and studio["Show Hover Over"]
			and not (object:IsA("Attachment") or object:IsA("Constraint"))
		if mounted and not hover.mounted then
			hover.start = tick()
		end
		hover.mounted = mounted
		if not (mounted and object:IsA("PVInstance")) then
			return
		end
		hover.ancestry = object.AncestryChanged:Connect(function()
			if not object:IsDescendantOf(game) then setHover(nil) end
		end)
		local selection, dragger = game:GetService("Selection"), game:GetService("DraggerService")
		local list = selection:Get()
		local active = selection.ShowActiveInstanceHighlight and list[#list] == object
		local select = studio[if active then "Active Color" else "Select Color"]
		local color = studio[if active then "Active Hover Over Color" else "Hover Over Color"]
		local mode, Mode = selection.RenderMode, Enum.SelectionRenderMode
		if mode == Mode.Outlines or mode == Mode.Both then
			local outline = Instance.new("Highlight")
			outline.FillTransparency, outline.OutlineTransparency = 1, 0
			outline.LineThickness = dragger.HoverLineThickness
			outline.ReservedId = Enum.ReservedHighlightId.Hover
			table.insert(hover.shown, outline)
		end
		if mode == Mode.BoundingBoxes or mode == Mode.Both then
			local box = Instance.new("SelectionBox")
			box.LineThickness, box.StudioSelectionBox = dragger.HoverThickness, true
			table.insert(hover.shown, box)
		end
		local function paint(c: Color3)
			for _, shown in hover.shown do
				if shown:IsA("Highlight") then
					shown.FillColor, shown.OutlineColor = c, c
				else
					shown.Color3 = c
				end
			end
		end
		for _, shown in hover.shown do
			-- Never saved: handlers._saved must not take it for part of the place when it goes.
			shown.Name, shown.Archivable, shown.Adornee = "ReniumHover", false, object
			shown.Parent = game:GetService("CoreGui")
		end
		if not studio["Animate Hover Over"] then
			return paint(color)
		end
		local period = PERIOD[studio["Hover Animate Speed"].Name] or 0
		paint(select)
		run:BindToRenderStep("ReniumHover", Enum.RenderPriority.First.Value, function()
			paint(color:Lerp(select, 0.5 + 0.5 * math.sin((tick() - hover.start) / period * math.pi)))
		end)
	end

	-- DraggerFramework's getFaceInstance.
	local function faceInstance(part: Instance, at: Vector3): Instance?
		if not part:IsA("BasePart") then
			return nil
		end
		local p = part.CFrame:PointToObjectSpace(at) / part.Size
		local x, y, z = math.abs(p.X), math.abs(p.Y), math.abs(p.Z)
		local side = if x > y and x > z
			then (if p.X > 0 then Enum.NormalId.Right else Enum.NormalId.Left)
			elseif y > x and y > z then (if p.Y > 0 then Enum.NormalId.Top else Enum.NormalId.Bottom)
			else (if p.Z > 0 then Enum.NormalId.Back else Enum.NormalId.Front)
		for _, child in part:GetChildren() do
			if child:IsA("FaceInstance") and child.Face == side then
				return child
			end
		end
		return nil
	end

	-- The bare hit for Lock and Anchor (0), getMouseTarget (1, 4 with the sub-part scope flipped),
	-- the cycle's next (2 moving on, 3 not); 5 and 6 hover what 1 and 3 take (HoverTracker.update),
	-- 7 clears it. 15 takes the Decal or Texture on the side hit.
	handlers._pick = function(x: number, y: number, width: number, height: number, mode: number, nearScale: boolean?)
		if mode == 7 then
			return setHover(nil)
		end
		local cam = workspace.CurrentCamera
		if not cam then return setHover(nil) end
		local px, py = handlers._point(x, y, math.max(width, 1), math.max(height, 1))
		local ray = cam:ViewportPointToRay(px, py)
		-- PrecisionDragger.selectPart / planeDrag use Workspace's default group.
		if mode >= 10 and mode < 15 then
			local params = RaycastParams.new()
			params.BruteForceAllSlow = true
			local result = workspace:Raycast(ray.Origin, ray.Direction * 800, params)
			if hover.target then setHover(nil) end
			if not result or result.Instance == workspace.Terrain then return nil end
			local part = result.Instance
			if mode == 12 then return part, ray.Origin, ray.Direction end
			if part.Locked then return nil end
			local target, pos = part, result.Position
			if mode == 10 or mode == 13 then
				local selected = Selection:Get()
				local parent = part
				while parent and parent ~= workspace do
					if table.find(selected, parent) then
						target = parent
						break
					end
					if parent:IsA("Model") then target = parent end
					parent = parent.Parent
				end
			end
			if mode >= 13 then
				if target:IsA("ProceduralModel") then
					return target, pos.X, pos.Y, pos.Z, (target:GetBoundingBox())
				end
				local basis = target
				if target:IsA("Model") then
					basis = target.PrimaryPart or target:FindFirstChildWhichIsA("BasePart", true)
				end
				if basis and basis:IsA("BasePart") then
					return target, pos.X, pos.Y, pos.Z, basis.CFrame
				end
			end
			return target, pos.X, pos.Y, pos.Z
		end
		-- With the Clip Editor open, the limbs of its rig are what a click picks.
		local limb = not nearScale and (mode == 5 or mode == 6) and handlers._limb and handlers._limb(ray)
		if limb then
			setHover(limb)
			return limb, 0, 0, 0
		end
		-- ColorFillTool uses the MouseCommand's 2048-stud StudioSelectable ray
		-- and takes the hit part directly, without changing selection.
		local paint = mode == 8
		-- DraggerContext.getMouseRay extends the viewport unit ray by 10,000.
		local reach = ray.Direction * (if paint then 2048 elseif mode == 0 then 16384 else 10000)
		-- The dragger's rays reach CanQuery-off parts, in the StudioSelectable collision group.
		local params = RaycastParams.new()
		if mode > 0 then
			params.BruteForceAllSlow = true
			params.CollisionGroup = "StudioSelectable"
		end
		local hit, object, selected
		if mode == 2 or mode == 3 or mode == 6 then
			local at, eye = Vector2.new(px, py), cam.CFrame.Position
			if eye ~= cycle.eye or (at - cycle.at).Magnitude > 2 or cycle.index == 0 then
				local hits = cycle.hits
				table.clear(hits)
				while true do
					local part = workspace:Raycast(ray.Origin, reach, params)
					local found = gizmoHit(ray.Origin, reach, params, part) or part
					if not found then break end
					if selectable(found.Instance, true) then
						table.insert(hits, found)
					end
					params:AddToFilter(found.Instance)
				end
				cycle.index, cycle.at, cycle.eye = math.min(#hits, 1), at, eye
			end
			hit = cycle.hits[cycle.index]
			if hit and mode == 2 then
				cycle.index = cycle.index % #cycle.hits + 1
			end
			object = hit and hit.Instance
		else
			hit = workspace:Raycast(ray.Origin, reach, params)
			if mode == 9 then
				-- ConstraintTool uses DragHelper.raycast directly.
				if hover.target then setHover(nil) end
				return hit and hit.Instance, hit and hit.Position
			end
			if mode == 0 or paint then
				object = hit and hit.Instance
			else
				local gizmo = gizmoHit(ray.Origin, reach, RaycastParams.new(), hit)
				if gizmo then
					hit = gizmo
				elseif hit then
					-- The selected surface wins a tie with another part.
					selected = Selection:Get()
					if #selected > 0 then
						params.FilterType = Enum.RaycastFilterType.Include
						params.FilterDescendantsInstances = selected
						local own = workspace:Raycast(ray.Origin, reach, params)
						if own and own.Position:FuzzyEq(hit.Position) then hit = own end
					end
				end
				if mode == 15 then
					object = hit and faceInstance(hit.Instance, hit.Position)
				else
					object = hit and selectable(hit.Instance, subPart(mode == 4))
				end
			end
		end
		if nearScale then
			-- HoverTracker checks the raw part, even if getMouseTarget selected its model.
			local part = hit and hit.Instance
			local own = false
			if part and part:IsA("BasePart") then
				for _, root in selected or Selection:Get() do
					if part == root or part:IsDescendantOf(root) then
						own = true
						break
					end
				end
			end
			if not own then
				if mode == 5 or mode == 6 then setHover(nil) end
				return true -- the nearby handle won
			end
		end
		if mode == 5 or mode == 6 then
			setHover(object)
			if object then handlers._hoverGuide(hit) end
		elseif mode >= 1 and mode <= 4 then
			handlers._dragPoint = if object and object:IsA("Attachment") then object.WorldPosition else nil
		end
		if not object then
			return nil
		end
		local pos = hit.Position
		if mode == 2 then
			-- SelectionCycleCache.hasCycled is valid around the original
			-- ray, even when the release was up to two pixels away.
			local screen = handlers._screen()
			local at = cycle.at - screen.Min
			return object, pos.X, pos.Y, pos.Z, cycle.eye, at.X, at.Y, screen.Width, screen.Height
		end
		return object, pos.X, pos.Y, pos.Z
	end

	handlers._constraintScale = function(callback)
		local manager = plugin:GetPluginComponent("ConstraintGizmoManager")
		task.spawn(function()
			local ok, scale = pcall(function() return manager:GetConstraintGizmoScaleAsync() end)
			if ok then callback(scale) end
		end)
		return manager.OnConstraintGizmoScaleChanged:Connect(callback)
	end

	-- PrecisionDragger.Rubberband traverses folders, stopping at parts, models
	-- and tools. Snapshot just their centres for the native frustum test.
	handlers._rubberCandidates = function()
		local objects, centers = {}, {}
		local function visit(parent)
			for _, object in parent:GetChildren() do
				local center
				if object:IsA("BasePart") and not object.Locked then
					center = object.Position
				elseif object:IsA("Model") then
					center = if object.PrimaryPart then object.PrimaryPart.Position else object:GetModelCFrame().Position
				elseif object:IsA("Tool") then
					local part = object:FindFirstChildWhichIsA("BasePart", true)
					center = part and part.Position
				elseif object:IsA("Folder") then
					visit(object)
				end
				if center then
					table.insert(objects, object)
					table.insert(centers, center)
				end
			end
		end
		visit(workspace)
		return objects, centers
	end

	-- beginBoxSelect: snapshot one center per selectable. Rust tests the drag frustum.
	handlers._boxCandidates = function(alt: boolean)
		local sub = subPart(alt)
		local details = game:GetService("StudioService").ShowConstraintDetails
		local parents, seen, objects, centers = {}, {}, {}, {}
		for _, object in workspace:GetDescendants() do
			local pick, center
			if object:IsA("BasePart") then
				if not object.Locked then
					local parent = object.Parent
					pick = parents[parent] or selectable(object, sub)
					if pick ~= object then
						parents[parent] = pick
					end
					if pick and not seen[pick] then
						seen[pick] = true
						center = if pick:IsA("Tool") then object.Position
							elseif pick:IsA("Model") then (pick :: Model):GetBoundingBox().Position
							else object.ExtentsCFrame.Position
					end
				end
			elseif object:IsA("Attachment") and (object.Visible or details) then
				pick, center = object, object.WorldPosition
			end
			if center then
				table.insert(objects, pick)
				table.insert(centers, center)
			end
		end
		return objects, centers
	end
end

local Selection = game:GetService("Selection")
local abs = math.abs
local max = math.max
;(function()
local detachedAtts = game:GetEngineFeature("DetachedAttachments")
local classRemap: { [string]: string | false } = {
	BasePart = "BasePart",
	Model = "Model",
	Attachment = "Attachment",
	Bone = "Bone",
	FaceInstance = "FaceInstance",
	SurfaceGui = "FaceInstance",
	Terrain = "Terrain",
}

local function remapClass(inst: Instance): string | false
	local cls = inst.ClassName
	local m = classRemap[cls]
	if m ~= nil then
		return m
	end
	for base, target in classRemap do
		if target and inst:IsA(base) then
			classRemap[cls] = target
			return target
		end
	end
	classRemap[cls] = false
	return false
end

local function makePartGroup(partList: { BasePart }, withSize: boolean)
	local n = #partList
	local s = table.create(n)
	local o = table.create(n)
	local sz = if withSize then table.create(n) else nil
	local f = if withSize then table.create(n) else nil
	for i = 1, n do
		local p = partList[i]
		local cf = p.CFrame
		s[i] = cf
		o[i] = cf
		if withSize then
			local size = p.Size
			sz[i] = size
			f[i] = size
		end
	end
	return { p = partList, s = s, o = o, sz = sz, f = f }
end

local function applyParts(g: any, field: string, allEvents: boolean)
	if #g.p > 0 then
		local mode = if allEvents
			then Enum.BulkMoveMode.FireAllEvents
			else Enum.BulkMoveMode.FireCFrameChanged
		workspace:BulkMoveTo(g.p, g[field], mode)
	end
end

local dragSession: any = nil

local function ensureDragSession()
	if dragSession then
		return dragSession
	end
	local partSet: { [BasePart]: boolean } = {}
	local modelSet: { [Model]: boolean } = {}
	local attSet: { [Attachment]: boolean } = {}
	local rootSet: { [Instance]: boolean } = {}

	local function collect(inst: Instance, dedup: boolean)
		local m = remapClass(inst)
		local isRoot = false
		if m == "BasePart" then
			if dedup and partSet[inst :: BasePart] then
				return
			end
			partSet[inst :: BasePart] = true
			isRoot = true
		elseif m == "Model" then
			if dedup and modelSet[inst :: Model] then
				return
			end
			modelSet[inst :: Model] = true
			isRoot = true
		elseif m == "Attachment" or m == "Bone" then
			attSet[inst :: Attachment] = true
		elseif not m then
			for _, c in inst:GetChildren() do
				collect(c, dedup)
			end
		end
		if isRoot then
			rootSet[inst] = true
			for _, d in inst:GetDescendants() do
				local dm = remapClass(d)
				if dm == "BasePart" then
					partSet[d :: BasePart] = true
					if dedup then
						rootSet[d] = nil
					end
				elseif dm == "Model" then
					modelSet[d :: Model] = true
					if dedup then
						rootSet[d] = nil
					end
				elseif dm == "Attachment" or dm == "Bone" then
					attSet[d :: Attachment] = true
				end
			end
		end
	end

	for idx, item in Selection:Get() do
		collect(item, idx > 1)
	end

	local allParts: { BasePart } = {}
	for p in partSet do
		allParts[#allParts + 1] = p
	end

	local models: { Model } = {}
	local mStart: { CFrame } = {}
	local mOut: { CFrame } = {}
	for m in modelSet do
		local pv = m:GetPivot()
		local i = #models + 1
		models[i] = m
		mStart[i] = pv
		mOut[i] = pv
	end

	local atts: { Attachment } = {}
	local aStart: { CFrame } = {}
	local aOut: { CFrame } = {}
	if next(attSet) ~= nil then
		local seen: { [Instance]: boolean } = {}
		local roots: { [Attachment]: Instance | false } = {}
		local function mark(inst: Instance)
			if seen[inst] then
				roots[inst :: Attachment] = nil
				return
			end
			seen[inst] = true
			for _, c in inst:GetChildren() do
				mark(c)
			end
		end
		local ancestorClass = if detachedAtts then "PVInstance" else "BasePart"
		for a in attSet do
			if not seen[a] then
				roots[a] = a:FindFirstAncestorWhichIsA(ancestorClass) or false
				mark(a)
			end
		end
		for a, anc in roots do
			if not (partSet[anc :: any] or (detachedAtts and modelSet[anc :: any])) then
				local cf = a.WorldCFrame
				local i = #atts + 1
				atts[i] = a
				aStart[i] = cf
				aOut[i] = cf
			end
		end
	end

	if #allParts == 0 and #models == 0 and #atts == 0 then
		return nil
	end
	dragSession = {
		selected = Selection:Get(),
		rootSet = rootSet,
		partSet = partSet,
		parts = makePartGroup(allParts, false),
		models = models,
		mStart = mStart,
		mOut = mOut,
		atts = atts,
		aStart = aStart,
		aOut = aOut,
	}
	return dragSession
end

local function dragOptions(s, label, physical, collisions, size, center)
	s.label, s.physical, s.collisions = label, physical, collisions
	if size then
		s.center, s.size = center, size
		if collisions then
			s.lastPose, s.inverse = CFrame.identity, s.center:Inverse()
			s.inWorld = {}
			for _, p in s.parts.p do
				if p:IsDescendantOf(workspace) and p.AssemblyRootPart then
					table.insert(s.inWorld, p)
				end
			end
		end
	end
end

handlers._dragBegin = function(label, physical, collisions, x, y, z, ...)
	if dragSession then handlers._dragEnd("", false, false, 0, false) end
	local s = ensureDragSession()
	if s then
		dragOptions(s, label, physical, collisions, x and Vector3.new(x, y, z), x and CFrame.new(...))
	end
end

-- PartMover installs movement welds once, on the first physical step.
handlers._physicalPose = function(s, target, move)
	if not s.mover then
		local p = Instance.new("Part")
		s.mover, s.origin = p, CFrame.new(s.center.Position)
		p.Name, p.Transparency, p.Archivable, p.CanCollide = "PartDragMover", 1, false, false
		p.CustomPhysicalProperties = PhysicalProperties.new(0.01, 0.3, 0.5)
		p.Anchored, p.CFrame = Run:IsRunning(), s.origin
		p.Parent = workspace.Terrain
		for _, part in s.parts.p do
			local weld = Instance.new("Weld")
			weld.Name, weld.Archivable = "Temp Movement Weld", false
			weld.Part0, weld.Part1 = p, part
			weld.C0 = s.origin:ToObjectSpace(part.CFrame)
			weld.Parent = p
		end
	end
	local mode = if s.collisions then Enum.IKCollisionsMode.IncludeContactedMechanisms else Enum.IKCollisionsMode.NoCollisions
	pcall(workspace.IKMoveTo, workspace, s.mover, target * s.origin, if move then 0.85 else 0.4, if move then 0.4 else 0.85, mode)
	return s.mover.CFrame * s.origin:Inverse()
end

-- Record from the first pose. Checkpointing a restored preview before
-- the final pose adds a no-op Undo between the drag and a numeric edit.
local function recordDrag(s: any)
	if s.label and not s.recording and Run:IsEdit() then
		api.prepareRecording(History)
		s.recording = History:TryBeginRecording(s.label)
	end
end

local function applyPose(s: any, delta: Vector3?, cf: CFrame?)
	recordDrag(s)
	local g = s.parts
	local pose = cf or CFrame.new(delta :: Vector3)
	if s.from then
		pose *= s.from
		delta = delta and pose.Position
	end
	local function place(xform)
		for i = 1, #g.p do
			g.o[i] = xform * g.s[i]
		end
		applyParts(g, "o", false)
	end
	if s.physical and #g.p > 0 then
		pose = handlers._physicalPose(s, pose, delta ~= nil)
		for i, part in g.p do g.o[i] = part.CFrame end
	elseif s.inWorld and #s.inWorld > 0 then
		local function blocked(candidate)
			place(candidate)
			local ok, hit = pcall(workspace.ArePartsTouchingOthers, workspace, s.inWorld, 0.001)
			return not ok or hit
		end
		if blocked(pose) then
			s.low = s.inverse * s.lastPose * s.center
			s.high = s.inverse * pose * s.center
			pose = api.limitTransform(function(mid)
				return blocked(s.center * mid * s.inverse)
			end, s, CFrame.identity)
			place(pose)
		end
		s.lastPose = pose
	else
		place(pose)
	end
	for i = 1, #s.models do
		local pv = pose * s.mStart[i]
		s.mOut[i] = pv
		s.models[i].WorldPivot = pv
	end
	for i = 1, #s.atts do
		local acf = pose * s.aStart[i]
		s.aOut[i] = acf
		s.atts[i].WorldCFrame = acf
	end
	s.lastDelta = delta
	s.pose = pose
	s.moved = true
end

handlers._dragMove = function(dx: number, dy: number, dz: number)
	local s = ensureDragSession()
	if s then
		applyPose(s, Vector3.new(dx, dy, dz), nil)
	end
end

handlers._dragTransform = function(
	c0: number, c1: number, c2: number,
	c3: number, c4: number, c5: number,
	c6: number, c7: number, c8: number,
	c9: number, c10: number, c11: number
)
	local s = ensureDragSession()
	if s then
		applyPose(s, nil, CFrame.new(c0, c1, c2, c3, c4, c5, c6, c7, c8, c9, c10, c11))
	end
end

handlers._dragScale = function(
	ax: number, ay: number, az: number,
	b00: number, b01: number, b02: number,
	b10: number, b11: number, b12: number,
	b20: number, b21: number, b22: number,
	sx: number, sy: number, sz: number,
	uniform: boolean
)
	local s = ensureDragSession()
	if not s then
		return
	end
	if not s.sd then
		local rModels: { Model } = {}
		local rPiv: { CFrame } = {}
		local rSc: { number } = {}
		local loose: { BasePart } = {}
		local function addModel(m: Model)
			local i = #rModels + 1
			rModels[i] = m
			rPiv[i] = m:GetPivot()
			rSc[i] = m:GetScale()
		end
		local function walk(inst: Instance)
			for _, c in inst:GetChildren() do
				local m = remapClass(c)
				if m == "BasePart" then
					loose[#loose + 1] = c :: BasePart
					walk(c)
				elseif m == "Model" then
					addModel(c :: Model)
				elseif not m then
					walk(c)
				end
			end
		end
		for root in s.rootSet do
			if root:IsA("Model") then
				addModel(root)
			elseif root:IsA("BasePart") then
				loose[#loose + 1] = root
				walk(root)
			end
		end
		s.sd = {
			rModels = rModels,
			rPiv = rPiv,
			rSc = rSc,
			rOutPiv = table.clone(rPiv),
			rOutSc = table.clone(rSc),
			parts = makePartGroup(loose, true),
		}
	end

	recordDrag(s)
	local sd = s.sd
	local anchor = Vector3.new(ax, ay, az)
	s.scale, s.anchor = Vector3.new(sx, sy, sz), anchor
	local origin, before = s.fromAnchor or anchor, s.fromScale or Vector3.one
	sx, sy, sz = sx / before.X, sy / before.Y, sz / before.Z
	local bx = Vector3.new(b00, b01, b02)
	local by = Vector3.new(b10, b11, b12)
	local bz = Vector3.new(b20, b21, b22)
	local target = Vector3.new(sx, sy, sz) - Vector3.one
	local function apply(alpha)
		local sx, sy, sz = 1 + target.X * alpha, 1 + target.Y * alpha, 1 + target.Z * alpha
		if s.inWorld then sd.last = s.size * target * alpha end
		local function stretch(v: Vector3, k: Vector3): Vector3
			return bx * (v:Dot(bx) * sx * k.X) + by * (v:Dot(by) * sy * k.Y) + bz * (v:Dot(bz) * sz * k.Z)
		end
		-- Ctrl moves the anchor in the middle of a drag, also the one of a Ctrl+D.
		local to = anchor + stretch(origin - anchor, before)
		local function scalePos(cf: CFrame): CFrame
			return cf - cf.Position + to + stretch(cf.Position - origin, Vector3.one)
		end

		local g = sd.parts
		for i = 1, #g.p do
			local cf = g.s[i]
			local ss = g.sz[i]
			g.o[i] = scalePos(cf)
			local ns = if uniform
				then Vector3.new(max(0.001, ss.X * sx), max(0.001, ss.Y * sx), max(0.001, ss.Z * sx))
				else Vector3.new(
					max(0.001, ss.X * (abs(cf.XVector:Dot(bx)) * sx + abs(cf.XVector:Dot(by)) * sy + abs(cf.XVector:Dot(bz)) * sz)),
					max(0.001, ss.Y * (abs(cf.YVector:Dot(bx)) * sx + abs(cf.YVector:Dot(by)) * sy + abs(cf.YVector:Dot(bz)) * sz)),
					max(0.001, ss.Z * (abs(cf.ZVector:Dot(bx)) * sx + abs(cf.ZVector:Dot(by)) * sy + abs(cf.ZVector:Dot(bz)) * sz))
				)
			g.f[i] = ns
			g.p[i].Size = ns
		end
		applyParts(g, "o", false)

		if #sd.rModels > 0 then
			local sf = if uniform
				then sx
				elseif abs(sx - 1) >= abs(sy - 1) and abs(sx - 1) >= abs(sz - 1) then sx
				elseif abs(sy - 1) >= abs(sz - 1) then sy
				else sz
			for i = 1, #sd.rModels do
				local m = sd.rModels[i]
				local np = scalePos(sd.rPiv[i])
				local ns = max(0.001, sd.rSc[i] * sf)
				sd.rOutPiv[i] = np
				sd.rOutSc[i] = ns
				m:PivotTo(np)
				m:ScaleTo(ns)
			end
		end

		for i = 1, #s.atts do
			local ncf = scalePos(s.aStart[i])
			s.aOut[i] = ncf
			s.atts[i].WorldCFrame = ncf
		end
	end
	local previous = sd.last
	apply(1)
	if s.inWorld then
		local function blocked(alpha)
			if alpha then apply(alpha) end
			for _, part in s.parts.p do
				for _, other in part:GetTouchingParts() do
					if not s.partSet[other] then return true end
				end
			end
			return false
		end
		if blocked(nil) then
			api.limitScale(blocked, previous or Vector3.zero, sd.last)
		end
	end
	if #sd.parts.p == 1 and #sd.rModels == 0 then
		local grid = game:GetService("DraggerService").LinearSnapIncrement
		local function down(value)
			if grid - 0.001 < 1e-5 then return value end
			local snapped = math.floor(value / grid) * grid
			return if value - snapped < 0.001 then snapped else value
		end
		local size = sd.parts.f[1]
		sd.parts.f[1] = Vector3.new(down(size.X), down(size.Y), down(size.Z))
		if sd.parts.f[1] ~= size then sd.parts.p[1].Size = sd.parts.f[1] end
	end
	s.lastDelta = nil
	s.moved = true
	s.scaled = true
end

local function finishDrag(
	s: any,
	label: string,
	commit: boolean,
	stopCollisions: boolean,
	snapReach: number,
	join: boolean
)
	if s.freeform then
		local f = s.freeform
		handlers._clearGuides(f)
		if f.spin then
			f.spin:Disconnect()
			if commit then applyPose(s, nil, f.base * f.turn * f.tail) end
		end
	end
	if s.mover then s.mover:Destroy() end
	if s.recording and (s.mover or not commit or not s.moved) then
		commit = commit and s.moved == true
		if commit and join then
			for _, part in s.parts.p do part:MakeJoints() end
		end
		return commit
	end
	if not s.moved then
		return
	end

	local function setState(final: boolean)
		if s.scaled and s.sd then
			local sd = s.sd
			local szKey = if final then "f" else "sz"
			local cfKey = if final then "o" else "s"
			if not final then
				for i = 1, #sd.rModels do
					sd.rModels[i]:ScaleTo(sd.rSc[i])
					sd.rModels[i]:PivotTo(sd.rPiv[i])
				end
			end
			for i = 1, #sd.parts.p do
				sd.parts.p[i].Size = sd.parts[szKey][i]
			end
			applyParts(sd.parts, cfKey, final)
			if final then
				for i = 1, #sd.rModels do
					sd.rModels[i]:PivotTo(sd.rOutPiv[i])
					sd.rModels[i]:ScaleTo(sd.rOutSc[i])
				end
			end
		else
			applyParts(s.parts, if final then "o" else "s", final)
			for i = 1, #s.models do
				s.models[i].WorldPivot = if final then s.mOut[i] else s.mStart[i]
			end
		end
		for i = 1, #s.atts do
			s.atts[i].WorldCFrame = if final then s.aOut[i] else s.aStart[i]
		end
	end

	setState(false)
	if not commit then
		return
	end

	if not s.recording and Run:IsEdit() then
		History:SetWaypoint(label)
		s.recording = History:TryBeginRecording(label)
	end
	setState(true)
	if
		not s.scaled
		and #s.parts.p == 1
		and #s.models == 0
		and #s.atts == 0
		and s.lastDelta
		and (stopCollisions or snapReach > 0 or join)
	then
		local p = s.parts.p[1]
		local startCF = s.parts.s[1]
		local delta = s.lastDelta
		if not s.inWorld and not s.physical and delta.Magnitude > 0 and (stopCollisions or snapReach > 0) then
			local params = RaycastParams.new()
			params.FilterDescendantsInstances = { p }
			params.RespectCanCollide = stopCollisions
			local hit = workspace:Blockcast(startCF, p.Size, delta + delta.Unit * snapReach, params)
			if hit and (stopCollisions or abs(hit.Distance - delta.Magnitude) <= snapReach) then
				p.CFrame = startCF + delta.Unit * hit.Distance
			end
		end
		if join then
			p:MakeJoints()
		end
	end
	return true
end

handlers._dragEnd = function(...)
	local s = dragSession
	dragSession = nil
	if not s then return end
	local ok, result = pcall(finishDrag, s, ...)
	local commit = ok and result
	if not ok and s.mover then s.mover:Destroy() end
	if s.recording then
		History:FinishRecording(s.recording, if commit then Enum.FinishRecordingOperation.Commit else Enum.FinishRecordingOperation.Cancel)
		if not commit then History:SetWaypoint(s.label or "") end
	elseif commit then
		History:SetWaypoint((...))
	end
	if not ok then error(result, 0) end
	return commit
end

-- A drag goes on over Undo and Redo, as Studio's does: the step before it is undone, and what is
-- held stays selected and comes back to the pointer.
local heldDrag
handlers._dragHold = function()
	local s = dragSession
	if s and s.mover then return handlers._dragEnd("", false, false, 0, false) end
	heldDrag, dragSession = s, nil
	if s and s.recording then
		History:FinishRecording(s.recording, Enum.FinishRecordingOperation.Cancel)
		History:SetWaypoint(s.label)
		s.recording, s.moved = nil, false
	end
end
handlers._dragResume = function()
	local s = heldDrag
	heldDrag = nil
	if not s then return end
	for _, item in s.selected do
		if not item:IsDescendantOf(game) then return end
	end
	Selection:Set(s.selected)
	dragSession = s
end

Selection.SelectionChanged:Connect(function()
	local s, now = dragSession, Selection:Get()
	local same = s and #now == #s.selected
	for i, item in now do
		same = same and item == s.selected[i]
	end
	if s and not same then handlers._dragOn(s) end
	if handlers._gen3dSelection then handlers._gen3dSelection() end
	if handlers._pivotSelection then handlers._pivotSelection() end
end)

do
	-- DraggerSchemaCore/FreeformDragger._updateGeometric (DraggerSolveConstraints off) through
	-- DraggerFramework/Utility/DragHelper.getDragTargetNew: the selection rides the surface under
	-- the cursor, set on it by its bounding box and grid-snapped in that surface's frame.
	local Dragger = game:GetService("DraggerService")
	local extendSurface
	local AXES = { Vector3.xAxis, -Vector3.xAxis, Vector3.yAxis, -Vector3.yAxis, Vector3.zAxis, -Vector3.zAxis }

	-- snapRotationToPrimaryDirection, with FFlagSBT4977DraggerTeleportsAssembly's safeCross.
	local function largest(v: Vector3): number
		return math.max(math.abs(v.X), math.abs(v.Y), math.abs(v.Z))
	end
	local function snapAxis(v: Vector3): Vector3
		local best, most = v, -math.huge
		for _, axis in AXES do
			if v:Dot(axis) > most then
				best, most = axis, v:Dot(axis)
			end
		end
		return best
	end
	local function cross(a: Vector3, b: Vector3): Vector3
		local c = a:Cross(b)
		if c.Magnitude < 1e-6 then
			c = a:Cross(if math.abs(a.X) < 0.99 then Vector3.xAxis else Vector3.yAxis)
		end
		return c.Unit
	end
	local function primary(cf: CFrame): CFrame
		local r, u, b = cf.RightVector, cf.UpVector, -cf.LookVector
		local lr, lu, lb = largest(r), largest(u), largest(b)
		if lu < lr and lb < lr then
			r = snapAxis(r)
			u = if lb < lu then snapAxis(u) else cross(snapAxis(b), r)
		elseif lb < lu then
			u = snapAxis(u)
			r = if lb < lr then snapAxis(r) else cross(u, snapAxis(b))
		elseif lu < lr then
			r = snapAxis(r)
			u = cross(snapAxis(b), r)
		else
			u = snapAxis(u)
			r = cross(u, snapAxis(b))
		end
		return CFrame.fromMatrix(Vector3.zero, r, u)
	end
	handlers._primaryRotation = primary

	-- getSizeInSpace: a box's extents along a frame's axes.
	local function sizeIn(size: Vector3, cf: CFrame): Vector3
		local _, _, _, r00, r01, r02, r10, r11, r12, r20, r21, r22 = cf:GetComponents()
		return Vector3.new(
			math.abs(size.X * r00) + math.abs(size.Y * r01) + math.abs(size.Z * r02),
			math.abs(size.X * r10) + math.abs(size.Y * r11) + math.abs(size.Z * r12),
			math.abs(size.X * r20) + math.abs(size.Y * r21) + math.abs(size.Z * r22)
		)
	end

	local function closestEdge(hit, summon)
		local part, point = hit.Instance, hit.Position
		local cf = part.CFrame
		if part:IsA("TriangleMeshPart") then
			local params = RaycastParams.new()
			params.FilterType = Enum.RaycastFilterType.Include
			params.BruteForceAllSlow = true
			params.CollisionGroup = "StudioSelectable"
			params.FilterDescendantsInstances = {part}
			local a,b = api.meshEdge(point, hit.Normal, cf.XVector, cf.YVector, part.Size.Magnitude + 0.01, params)
			if not a or a:FuzzyEq(b) then return end
			local p = if (a-point).Magnitude < (b-point).Magnitude then a else b
			local mid = (a+b)*0.5
			if summon and (mid-point).Magnitude < (p-point).Magnitude then p = mid end
			return cf:PointToObjectSpace(p), cf:VectorToObjectSpace((b-a).Unit), (b-a).Magnitude
		end
		local shape = part:IsA("Part") and part.Shape
		if shape == Enum.PartType.Ball or shape == Enum.PartType.Cylinder then return end
		local kind = if part:IsA("WedgePart") or shape == Enum.PartType.Wedge then 1
			elseif part:IsA("CornerWedgePart") or shape == Enum.PartType.CornerWedge then 2 else 0
		return api.primitiveEdge(part.Size, cf:PointToObjectSpace(point),
			if summon then nil else cf:VectorToObjectSpace(hit.Normal), kind)
	end

	-- getSurfaceSnapForPartTreatedAsBox and buildSurfaceMatrix: the hit face's frame, origin at
	-- its corner nearest the hit, Y along the face normal.
	local function surface(hit, grid, ray, last)
		local part = hit and hit.Instance
		if not part then
			if not last or not ray then return end
			if extendSurface == nil then
				extendSurface = select(2, pcall(game.DefineFastFlag, game, "SBT4371DraggingOverEmptySpace", false)) == true
			end
			if not hit and not extendSurface then return end
			local n, d = last.UpVector, ray.Direction * 10000
			local t = (last.Position - ray.Origin):Dot(n) / d:Dot(n)
			return last, Vector3.zero, ray.Origin + d * t
		end
		if part:IsA("Terrain") then
			local pos, axis = api.terrainSnap(hit.Position, hit.Normal, grid)
			return CFrame.fromMatrix(pos, hit.Normal:Cross(axis).Unit, hit.Normal), Vector3.zero, pos
		end
		local ecf, half = part.ExtentsCFrame, part.ExtentsSize * 0.5
		if not Dragger.UseBoundingBoxes then
			if part:IsA("Part") and (part.Shape == Enum.PartType.Ball or part.Shape == Enum.PartType.Cylinder) then
				return handlers._curvedSurface(part, hit, grid)
			end
			local origin, edge, length = closestEdge(hit, false)
			if origin then
				local cf = part.CFrame
				local axis = cf:VectorToWorldSpace(edge)
				local m = CFrame.fromMatrix(cf:PointToWorldSpace(origin), hit.Normal:Cross(axis), hit.Normal)
				local size = sizeIn(part.ExtentsSize, m:Inverse() * ecf)
				if length then size = size:Min(Vector3.one*length) end
				return m, Vector3.new(size.X, 0, size.Z), hit.Position
			end
			if part:IsA("TriangleMeshPart") then
				-- DragHelper.getSurfaceMatrixFallback snaps in the part's pivot space.
				local p,n,cf = hit.Position,hit.Normal,part.CFrame
				if grid > 0 then
					local pivot = part:GetPivot()
					local at = api.terrainSnap(pivot:PointToObjectSpace(p),pivot:VectorToObjectSpace(n),grid)
					p = pivot:PointToWorldSpace(at)
				end
				local ref = if math.abs(cf.XVector:Dot(n)) > 0.9 then cf.ZVector else cf.XVector
				local side = ref:Cross(n)
				if side.Magnitude < 1e-5 then
					side = if math.abs(n.X)>0.9 then Vector3.yAxis elseif math.abs(n.Y)>0.9 then Vector3.zAxis else Vector3.xAxis
				end
				return CFrame.fromMatrix(p,side.Unit:Cross(n),n), Vector3.zero,p
			end
		end
		local axes, halves = { ecf.XVector, ecf.YVector, ecf.ZVector }, { half.X, half.Y, half.Z }
		local i, sign, most = 1, 1, -math.huge
		for a, axis in axes do
			local d = axis:Dot(hit.Normal)
			if math.abs(d) > most then
				i, sign, most = a, if d < 0 then -1 else 1, math.abs(d)
			end
		end
		local normal = axes[i] * sign
		local centre = ecf.Position + normal * halves[i]
		local j = i % 3 + 1
		local k = j % 3 + 1
		local u, v, hu, hv = axes[j], axes[k], halves[j], halves[k]
		local d = hit.Position - centre
		local cu, cv = math.clamp(d:Dot(u), -hu, hu), math.clamp(d:Dot(v), -hv, hv)
		local corner = centre + u * (if cu < 0 then -hu else hu) + v * (if cv < 0 then -hv else hv)
		local x = if hu - math.abs(cu) > hv - math.abs(cv) then u else v
		local matrix = CFrame.fromMatrix(corner, -x:Cross(normal), normal)
		local size = sizeIn(part.ExtentsSize, matrix:Inverse() * ecf)
		return matrix, Vector3.new(size.X, 0, size.Z), centre + u * d:Dot(u) + v * d:Dot(v)
	end

	handlers._surface = surface

	-- DraggerContext.getHandleScale
	function handlers._handleScale(at: Vector3): number
		local cam = workspace.CurrentCamera
		return -math.sin(math.rad(cam.FieldOfView)) * cam.CFrame:PointToObjectSpace(at).Z
			* (if game:GetEngineFeature("NextGenDraggersEnabledFeature")
				then 0.033 * settings().Studio.DraggerScaleFactor else 0.05)
	end

	-- DragHelper.raycast / getMouseTarget: the StudioSelectable group, past CanQuery-off parts.
	local function cast(cam: Camera, x: number, y: number, w: number, h: number, skip: { Instance })
		local ray = cam:ViewportPointToRay(handlers._point(x, y, w, h))
		local params = RaycastParams.new()
		params.BruteForceAllSlow = true
		params.CollisionGroup = "StudioSelectable"
		params.FilterDescendantsInstances = skip
		local hit = workspace:Raycast(ray.Origin, ray.Direction * 10000, params)
		-- isGoodRaycastResult. A missed ray may extend the previous plane.
		if hit and (hit.Distance ~= hit.Distance or hit.Normal ~= hit.Normal) then return nil end
		return hit, ray
	end

	-- getSummonTarget reuses the same unfiltered hit for the raw fallback.
	function handlers._summon(a)
		local cam = workspace.CurrentCamera
		local hit, ray = cast(cam, a[1], a[2], a[3], a[4], {})
		if not hit then return false end
		local part, pos = hit.Instance, hit.Position
		if part:IsA("Terrain") then return {CFrame.new(pos):GetComponents()} end
		local cf = part.CFrame
		local target = part:GetPivot().Rotation + pos
		local p, edge = closestEdge(hit, true)
		if p then
			local ref = if math.abs(edge.X) > 0.9 then Vector3.zAxis else Vector3.xAxis
			local basis = CFrame.fromMatrix(Vector3.zero, edge, edge:Cross(ref).Unit)
			target = cf * (basis * primary(basis):Inverse() + p)
		end
		local pt = cam:WorldToViewportPoint(target.Position)
		local v = cam.ViewportSize
		local margin = 3 * handlers._handleScale(target.Position) * settings().Studio.DraggerSummonMarginFactor
		if pt.X >= 0 and pt.X <= v.X and pt.Y >= 0 and pt.Y <= v.Y and ray.Unit:Distance(target.Position) < margin then
			return {target:GetComponents()}
		end
		return {(cf.Rotation + pos):GetComponents()}
	end

	-- SelectionInfo.getLocalBoundingBox: the last selected root's pivot and the box of every
	-- part in that frame; several roots centre the frame on the box.
	local function localBox(s: any, alignment: CFrame?): (CFrame?, Vector3, Vector3)
		local basis, roots = nil, 0
		for _, item in Selection:Get() do
			if s.rootSet[item] then
				basis, roots = item, roots + 1
			end
		end
		if not basis and #s.atts == 0 then return nil, Vector3.zero, Vector3.zero end
		if not basis then roots = #s.atts end
		local cf = alignment or (if basis then basis:GetPivot() else s.aStart[1])
		local lo, hi = Vector3.one * math.huge, -Vector3.one * math.huge
		for _, p in s.parts.p do
			local pcf, size = p.CFrame, p.Size
			if not alignment and not p:IsA("FormFactorPart") then
				pcf, size = p.ExtentsCFrame, p.ExtentsSize
			end
			local rel = cf:Inverse() * pcf
			local e = sizeIn(size, rel) * 0.5
			lo, hi = lo:Min(rel.Position - e), hi:Max(rel.Position + e)
		end
		for _, a in s.atts do
			local at = cf:PointToObjectSpace(a.WorldPosition)
			lo, hi = lo:Min(at), hi:Max(at)
		end
		local offset = (lo + hi) * 0.5
		if alignment or roots > 1 then
			return cf * CFrame.new(offset), Vector3.zero, hi - lo
		end
		return cf, offset, hi - lo
	end

	local function round(v: number, g: number): number
		return math.floor(v / g + 0.5) * g
	end

	local function surfaceOffset(cam, onFace, loc, off, size, faceSize, grid, shift, matrix)
		local reach, scale = 0, nil
		if not shift and faceSize.X > 0 and Dragger.PartSnapEnabled then
			reach = math.sin(math.rad(cam.FieldOfView)) * -cam.CFrame:PointToObjectSpace(onFace).Z * 0.02
				* settings().Studio.DraggerSoftSnapMarginFactor
			if matrix and game:GetEngineFeature("NextGenDraggersEnabledFeature") then
				scale = settings().Studio.DraggerScaleFactor
			end
		end
		local center = loc + off
		local x, z, a, b, c, d = api.surfaceSnap(if shift then 0 else grid, reach,
			loc.X, loc.Z, center.X, center.Z, size.X, size.Z, faceSize.X, faceSize.Z,
			matrix, cam, scale)
		return CFrame.new(loc.X + x, 0.5 * size.Y - off.Y, loc.Z + z), a, b, c, d
	end

	-- FreeformDragger queries geometry only while the pointer is moving.
	function handlers._constraintTarget(s)
		local a,cam = s.point,workspace.CurrentCamera
		local hit,ray = cast(cam,a[1],a[2],a[3],a[4],s.skip)
		if not ray then return end
		local gizmo = Studio:GizmoRaycast(ray.Origin,ray.Direction*10000,s.params)
		local other = gizmo and gizmo.Instance
		local existing = other and other~=s.initial and other:IsA("Attachment") and s.class~="Attachment"
		local part = hit and hit.Instance
		if not part then
			if existing then return other,other.WorldCFrame end
			return
		end
		local grid = not a[5] and Dragger.LinearSnapEnabled and Dragger.LinearSnapIncrement or 0
		local m,face,pos = surface(hit,grid)
		local show = not Studio.DraggerSolveConstraints and settings().Studio.DraggerShowTargetSnap
		local loc = m:PointToObjectSpace(pos)
		local offset,u,v,w,t = surfaceOffset(cam,pos,loc,Vector3.zero,Vector3.zero,face,grid,a[5],if show then m else nil)
		if show then
			handlers._snapGuide(s,m,loc,face,grid,hit,u,v,w,t)
		else
			handlers._clearGuides(s)
		end
		local base = m * offset
		local rel = m.Rotation:Inverse()
		if Studio.AlignDraggedObjects and not a[6] then rel = primary(rel) end
		base *= rel
		if not s.initial and s.normal~=hit.Normal then
			s.normal,s.rotation = hit.Normal,base.Rotation
		end
		local at = existing and not s.initial and other.WorldPosition or base.Position
		return existing and other or part,CFrame.new(at)*(s.rotation or base.Rotation)*s.tilt
	end

	function handlers._pivotHit(a)
		local owner=Selection:Get()[1]
		local result={snap=Studio.PivotSnapToGeometry,own=false}
		if not owner or handlers._pivotStatus(owner) then return result end
		if #a==3 then return handlers._pivotTouch(owner,Vector3.new(table.unpack(a)),result) end
		local hit,ray=cast(workspace.CurrentCamera,a[1],a[2],a[3],a[4],{})
		if result.snap then
			handlers._clearGuides()
			local part=hit and hit.Instance
			if not part or part==workspace.Terrain then return result end
			result.own=part==owner or part:IsDescendantOf(owner)
			if not result.own then
				local size=part.Size
				result.bounds={{part.CFrame:GetComponents()},{size.X,size.Y,size.Z}}
			end
		else
			local m,face,pos=surface(hit,a[5],ray,handlers._pivotFrame)
			if not m then return result end
			handlers._pivotFrame=m
			local loc=m:PointToObjectSpace(pos)
			local offset,u,v,w,t=surfaceOffset(workspace.CurrentCamera,pos,loc,Vector3.zero,Vector3.zero,face,a[5],false,m)
			local target=handlers._snapGuide(nil,m,loc,face,a[5],hit,u,v,w,t) or m*offset
			local cf=target*primary(target:Inverse()*CFrame.new(table.unpack(a[6])))
			result.surface={cf:GetComponents()}
		end
		return result
	end

	handlers._dragWorkplane = function(dx, dy, dz, grid, align, ...)
		local s = ensureDragSession()
		if not s or #s.parts.p == 0 then return end
		local plane = CFrame.new(...)
		if not s.workplane then
			local basis = if #s.parts.p == 1 then s.parts.p[1].CFrame
				elseif align then align:ToObjectSpace(plane) else plane
			local bounds, _, size = localBox(s, basis)
			if not bounds then return end
			s.workplane = {bounds = if align then align * bounds else bounds, size = size}
		end
		local delta = Vector3.new(dx, dy, dz)
		local f = s.workplane
		local x, z = api.workplaneSnap(plane:ToObjectSpace(f.bounds + delta), f.size, grid)
		delta -= plane:VectorToWorldSpace(Vector3.new(x, 0, z))
		if align then applyPose(s, nil, align + delta) else applyPose(s, delta, nil) end
	end

	handlers._dragFreeform = function(
		px: number, py: number,
		x: number, y: number,
		w: number, h: number,
		shift: boolean, alt: boolean, tilt: boolean?
	)
		local s = ensureDragSession()
		if not s then
			return
		end
		local cam = workspace.CurrentCamera
		local grid = Dragger.LinearSnapIncrement
		local f = s.freeform
		if not f then
			-- DraggerSchemaCore/dispatchWorldClick.buildFreeformDragInfo: the press point, on the
			-- clicked surface and grid-snapped in its frame, in the bounding box's frame.
			local bounds, offset, size = localBox(s)
			if not bounds then return end
			local press = handlers._dragPoint
			handlers._dragPoint = nil
			if not press then
				local hit = cast(cam, px, py, w, h, {})
				if not hit or not hit.Instance then return end
				local m = surface(hit,if Dragger.LinearSnapEnabled then grid else 0)
				local at = m:PointToObjectSpace(hit.Position)
				local y = if Dragger.UseBoundingBoxes then 0 else at.Y
				if Dragger.LinearSnapEnabled then
					at = Vector3.new(round(at.X, grid), y, round(at.Z, grid))
				else
					at = Vector3.new(at.X, y, at.Z)
				end
				press = m:PointToWorldSpace(at)
			end
			local point = bounds:PointToObjectSpace(press)
			s.center = bounds
			f = { bounds = bounds, offset = offset, size = size, point = point, skip = Selection:Get(),
				turn = CFrame.identity, tail = CFrame.new(-point) * bounds:Inverse() }
			s.freeform = f
		end
		if s.physical then
			local ray = cam:ViewportPointToRay(handlers._point(x, y, w, h))
			local point, normal = f.bounds:PointToWorldSpace(f.point), -cam.CFrame.LookVector
			local t = (point - ray.Origin):Dot(normal) / ray.Direction:Dot(normal)
			if t >= 0 and t < math.huge then applyPose(s, ray.Origin + ray.Direction * t - point, nil) end
			return
		end
		local step = if Dragger.LinearSnapEnabled and not shift then grid else 0
		local hit, ray = cast(cam, x, y, w, h, f.skip)
		local m, faceSize, onFace = surface(hit,step,ray,f.target)
		if not m then return end
		f.target = m
		local rel = m:Inverse() * f.bounds
		rel = if Studio.AlignDraggedObjects and not alt then primary(rel) else rel.Rotation
		if tilt ~= nil then
			if f.base then
				f.fromBase, f.fromTurn = f.base, f.turn
				f.start, f.duration = os.clock(), settings().Studio.DraggerTiltRotateDuration
				if not f.spin then
					-- FreeformDragger._animationCallback interpolates the base and turn
					-- separately. The dragged point stays fixed in the selection frame.
					f.spin = Run.Heartbeat:Connect(function()
						local t = if f.duration > 0 then (os.clock() - f.start) / f.duration else 1
						if t >= 1 then
							f.spin:Disconnect()
							f.spin = nil
							applyPose(s, nil, f.base * f.turn * f.tail)
						else
							local a = if t < 0.5 then 8*t^4 else 1 - 8*(1-t)^4
							applyPose(s, nil, f.fromBase:Lerp(f.base,a) * f.fromTurn:Lerp(f.turn,a) * f.tail)
						end
					end)
				end
			end
			f.turn = api.attachmentTurn(m * rel, cam.CFrame, tilt, m) * f.turn
		end
		local rotated = rel * f.turn
		local size = sizeIn(f.size, rotated)
		local loc = m:PointToObjectSpace(onFace)
		local off = rotated:VectorToWorldSpace(f.offset - f.point)
		local show = settings().Studio.DraggerShowTargetSnap
		local offset,a,b,c,d = surfaceOffset(cam,onFace,loc,off,size,faceSize,step,shift,m)
		if show then
			handlers._snapGuide(f,m,loc,faceSize,step,hit,a,b,c,d)
		elseif f.guides then
			handlers._clearGuides(f)
		end
		f.base = m * offset * rel
		local point = settings().Studio.DraggerShowDraggedPoint and step > 0 and not a
		handlers._draggedPoint(f, if point then f.base * f.turn else nil, m)
		if not f.spin then applyPose(s, nil, f.base * f.turn * f.tail) end
	end

	-- A turn by R or T is done at once when something else begins.
	handlers._dragSettle = function()
		local f = dragSession and dragSession.freeform
		if f and f.spin then
			f.spin = f.spin:Disconnect()
			applyPose(dragSession, nil, f.base * f.turn * f.tail)
		end
	end

	-- DraggingParts and DraggingHandle.processSelectionChanged: Ctrl+D or Ctrl+A with the button
	-- down. What was dragged stays there, and what is selected now goes on from there. A copy is
	-- one step with the way before it. With nothing selected the drag is over: undone, if no
	-- action took the selection.
	handlers._dragOn = function(s)
		handlers._dragSettle()
		local f = s.freeform
		if f then handlers._clearGuides(f) end
		if handlers._making and s.recording then
			History:FinishRecording(s.recording, Enum.FinishRecordingOperation.Commit)
			s.recording, s.moved = nil, false
		end
		dragSession = nil
		local n = ensureDragSession()
		if not n then
			dragSession = s
			return handlers._dragEnd("", false, false, 0, false)
		end
		local pose = s.pose or CFrame.identity
		if s.mover then s.mover:Destroy() end
		dragOptions(n, s.label, s.physical, s.collisions, s.size, s.size and pose * s.center)
		n.recording, n.moved = s.recording, s.moved
		if f then
			local bounds, offset, size = localBox(n)
			if not bounds then return end
			local point = bounds:PointToObjectSpace(pose * f.bounds * f.point)
			n.center = bounds
			n.freeform = { bounds = bounds, offset = offset, size = size, point = point, skip = Selection:Get(),
				turn = CFrame.identity, tail = CFrame.new(-point) * bounds:Inverse() }
		else
			n.total = pose * (s.total or CFrame.identity)
			n.from, n.workplane = n.total:Inverse(), s.workplane
			n.fromScale, n.fromAnchor = s.scale or s.fromScale, s.anchor or s.fromAnchor
			if s.scale then n.size = s.size * s.scale / (s.fromScale or Vector3.one) end
		end
	end
end
end)()

-- DraggerToolModel.render's Portal: the handle views' adornments, laid out by the shell (22 numbers
-- each, as Message::Handles has them), in CoreGui's DraggerUI folder. Not Archivable, so neither a
-- save nor Play's copy of the place takes it; it goes when no handle shows.
do
	local KINDS = {
		"CylinderHandleAdornment", "ConeHandleAdornment", "BoxHandleAdornment",
		"SphereHandleAdornment", "WireframeHandleAdornment", "CylinderHandleAdornment",
		"LineHandleAdornment", "BoxHandleAdornment",
	}
	local Dragger = game:GetService("DraggerService")
	local pool = { folder = nil :: Folder?, items = {} :: { any }, last = {} :: { number }, indicator = nil :: boolean? }
	-- Whether list[a..b] differs from the last list: a drag moves the handles, so mostly only CFrames change.
	local function changed(list: { number }, last: { number }, a: number, b: number): boolean
		for k = a, b do
			if list[k] ~= last[k] then
				return true
			end
		end
		return false
	end
	handlers._handles = function(list: { number })
		local n = #list // 22
		local summoned = list[(n-1)*22+1] == 7
		if not summoned and pool.indicator ~= nil then
			Dragger.ShowPivotIndicator, pool.indicator = pool.indicator, nil
		end
		handlers._pivotOverlay(list)
		if summoned and pool.indicator == nil then
			pool.indicator, Dragger.ShowPivotIndicator = Dragger.ShowPivotIndicator, false
		end
		if n == 0 then
			if pool.folder then
				pool.folder:Destroy()
			end
			pool.folder, pool.items, pool.last = nil, {}, {}
			return
		end
		local folder = pool.folder or Instance.new("Folder")
		if not pool.folder then
			folder.Name, folder.Archivable = "DraggerUI", false
			folder.Parent = game:GetService("CoreGui")
			pool.folder = folder
		end
		local items, last = pool.items, pool.last
		local pivot = #list % 22 == 1
		local pivotChanged = pivot ~= (#last % 22 == 1)
		for i = 1, n do
			local o = (i - 1) * 22
			local item = items[i]
			-- A new item has no last values: every property is set, then it is parented.
			local fresh = not item or last[o + 1] ~= list[o + 1]
			local old = if fresh then {} else last
			if fresh then
				if item then
					item:Destroy()
				end
				item = Instance.new(KINDS[list[o + 1] + 1])
				item.Archivable, item.Adornee = false, workspace.Terrain
				item.AdornCullingMode = Enum.AdornCullingMode.Never
				items[i] = item
			end
			if changed(list, old, o + 2, o + 13) then
				item.CFrame = CFrame.new(table.unpack(list, o + 2, o + 13))
			end
			if changed(list, old, o + 14, o + 16) then
				if list[o + 1] == 6 then
					item.Length, item.Thickness = list[o + 14], list[o + 15]
				elseif list[o + 1] == 4 then
					local extent = Vector3.new(list[o + 14], list[o + 15], list[o + 16])
					item:Clear()
					item:AddLine(-extent, extent)
				elseif list[o + 1] == 3 then
					item.Radius = list[o + 14]
				elseif list[o + 1] == 2 or list[o + 1] == 7 then
					item.Size = Vector3.new(list[o + 14], list[o + 15], list[o + 16])
				else
					item.Radius, item.Height = list[o + 14], list[o + 15]
					if list[o + 1] == 0 or list[o + 1] == 5 then
						item.InnerRadius = list[o + 16]
					end
				end
			end
			if changed(list, old, o + 17, o + 19) or pivotChanged then
				item.Color3 = if list[o + 1] == 4 then settings().Studio.DraggerPassiveColor
					elseif list[o + 1] == 7 then (if list[o + 17] == 1 then settings().Studio.DraggerActiveColor else settings().Studio.DraggerPassiveColor)
					elseif list[o + 1] == 3 and pivot then handlers._pivotColor()
					else Color3.new(list[o + 17], list[o + 18], list[o + 19])
			end
			if changed(list, old, o + 20, o + 22) then
				item.Transparency, item.AlwaysOnTop = list[o + 20], list[o + 21] ~= 0
				if list[o + 1] == 5 then
					item.Angle, item.ZIndex = list[o + 22], 0
				else
					item.ZIndex = list[o + 22]
				end
			end
			if fresh then
				item.Parent = folder
			end
		end
		for i = #items, n + 1, -1 do
			items[i]:Destroy()
			items[i] = nil
		end
		pool.last = list
	end
end

-- Additional engine bindings are appended by load_services.
