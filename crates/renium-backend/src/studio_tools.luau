-- Studio's start page and the MCP place tools share these lists.
local studioTools = {}
local function studioTool(name, a, event)
	if studioTools[name] then return studioTools[name](a) end
	local function get(url)
		return H:JSONDecode(game:GetService("HttpRbxApiService"):GetAsyncFullUrl(url))
	end
	local api = "https://apis.roblox.com/"
	local develop = "https://develop.roblox.com/v1/"
	local function list()
		local source, size, index = a.source, a.page_size or 25, a.page_index or 0
		local first, count, rows = index * size, 0, {}
		local query = string.lower(a.query or "")
		local function add(row)
			if not string.find(string.lower(row.name), query, 1, true) then return end
			if count >= first and #rows < size then table.insert(rows, row) end
			count += 1
		end

		local creator = ({mine = "User", group = "Group", shared = "Team"})[source]
		if creator then
			local id = if source == "group" then a.group_id else game:GetService("StudioService"):GetUserId()
			local url = api .. "universes/v1/search?creatorType=" .. creator .. "&creatorTargetId=" .. id
				.. "&isArchived=false&isTemplates=false&searchKey=Experiences&surface=StudioStartPage"
				.. "&sortParam=LastUpdated&sortOrder=Desc&PageIndex=" .. index .. "&PageSize=" .. size
			local page = get(if query == "" then url else url .. "&search=" .. H:UrlEncode(a.query))
			for _, row in page.data do
				table.insert(rows, {name = row.name, universe_id = row.id, place_id = row.rootPlaceId,
					creator_name = row.creatorName, updated = row.updated})
			end
			count = page.totalResults or #rows
		elseif source == "groups" then
			for _, row in get(api .. "creator-home-api/v1/groups?surface=StudioStartPage").groups do
				add({name = row.name, group_id = row.id})
			end
		elseif source == "templates" then
			for _, row in get(develop .. "gametemplates").data do
				local u = row.universe
				if u and u.name and u.rootPlaceId then
					add({name = u.name, universe_id = u.id, place_id = u.rootPlaceId, template_type = row.gameTemplateType})
				end
			end
		elseif source == "universe_places" then
			local url = develop .. "universes/" .. a.universe_id .. "/places?limit=100&sortOrder=Asc"
			local cursor
			repeat
				local page = get(if cursor then url .. "&cursor=" .. H:UrlEncode(cursor) else url)
				for _, row in page.data do
					add({name = row.name, place_id = row.id, universe_id = row.universeId})
				end
				cursor = page.nextPageCursor
			until not cursor or cursor == ""
		else
			local start = game:GetService("StartPageService")
			if source == "local" then
				for _, row in start:getLocalGamesFromRegistry() do
					local path = row.FilePath
					-- The Mac edits a temporary copy, or a blank file for this list.
					if a.home and string.find(path, a.home, 1, true) then path = a.original end
					if path then add({name = row.Name, file_path = path, last_opened = row.LastViewed}) end
				end
			else
				for _, row in start:getRecentAPIGamesFromRegistry() do
					add({name = row.Name, universe_id = tonumber(row.Id), last_opened = row.LastViewed})
				end
				if #rows > 0 then
					local ids, roots = {}, {}
					for _, row in rows do table.insert(ids, row.universe_id) end
					for _, u in get(develop .. "universes/multiget?ids=" .. table.concat(ids, "&ids=")).data do
						roots[u.id] = u.rootPlaceId
					end
					for _, row in rows do row.place_id = roots[row.universe_id] end
				end
			end
		end
		return {source = source, page_index = index, page_size = size, total = count,
			has_more = first + size < count, results = rows}
	end
	local function uploadAccess()
		if game:GetEngineFeature("VirtualFileSystemAgentGrants") then
			return game:GetService("PermissionsService"):GetAgentFileAccessGrantsAsync()
		end
		local settings = plugin:GetPluginComponent("AssistantApplication"):GetUserSettingsAsync("approvedUploadDirectories")
		local grants = {}
		for _, path in settings or {} do
			table.insert(grants, {RealPath = path, IsDirectory = true})
		end
		return grants
	end
	if name == "upload_access" then
		local grants = {}
		for _, grant in uploadAccess() do
			table.insert(grants, {path = grant.RealPath, folder = grant.IsDirectory})
		end
		return {grants = grants}
	end
	if name == "get_permissions" then
		local b = plugin:GetPluginComponent("AssistantPermissionsBridge")
		local id = a and (a.experience_id or a.open)
		local target = if not id then "default" elseif id == a.open then "place" else "universe"
		local info, rows, accepted = {permissions = {}}, nil, {}
		if target == "default" then
			info.preset = b:GetSelectedPresetForDefaultAsync()
			info.http_domains = b:GetAllowedHttpDomainsForDefaultAsync()
			rows = b:GetAvailablePermissionsForDefaultAsync()
		else
			info.experience_id, info.is_open = id, target == "place"
			if game:GetEngineFeature("StudioAssistantPermissionsDefaultGrant") then
				info.has_own_permissions = b:HasOwnPermissionsForUniverseAsync(id)
			end
			if info.is_open then
				assert(game.GameId == id, "Studio is editing a different experience")
				info.preset = b:GetSelectedPresetAsync()
				info.http_domains = b:GetAllowedHttpDomainsAsync()
				rows = b:GetAvailablePermissionsAsync()
			else
				info.preset = b:GetSelectedPresetForUniverseAsync(id)
				info.http_domains = b:GetAllowedHttpDomainsForUniverseAsync(id)
				rows = b:GetAvailablePermissionsForUniverseAsync(id)
			end
		end
		local function allowed(key)
			if target == "place" then return b:GetPermissionAsync(key) == "accept" end
			if target == "universe" then return b:GetPermissionForUniverseAsync(id, key) == "accept" end
			local kind = string.match(key, "^([^:]+):") or key
			if not accepted[kind] then accepted[kind] = b:GetAcceptedPermissionsForDefaultAsync(kind) end
			return table.find(accepted[kind], key) ~= nil
		end
		for _, row in rows do
			local scope = string.match(row.key, "^open%-cloud:(.+)$")
			local kind = if scope then "open_cloud" elseif string.match(row.key, "^script%-capability:") then "script_capability" else "other"
			local enabled = allowed(row.key)
			if row.key == "script-capability:Network" then info.network = enabled end
			table.insert(info.permissions, {key = row.key, name = row.name or row.key, description = row.description,
				category = row.category, kind = kind, scope = scope, allowed = enabled})
		end
		local result = {target = target, upload_directories = {}, requests_enabled = false, elicitation_supported = false}
		result[if id then "experience" else "default"] = info
		local ok, grants = pcall(uploadAccess)
		if ok then
			for _, grant in grants do
				if grant.IsDirectory then table.insert(result.upload_directories, grant.RealPath) end
			end
		end
		return result
	end
	if name == "open_cloud_invoke" then
		assert(a.open == game.GameId and a.place == game.PlaceId, "Studio is editing a different place")
		assert(game:GetEngineFeature("StudioAssistantMcpOriginated") and game:GetEngineFeature("StudioAssistantPermissions"),
			"This Studio does not support Open Cloud with MCP permissions.")
		local permissions = plugin:GetPluginComponent("AssistantPermissionsBridge")
		for _, scope in a.scopes or {} do
			if permissions:GetPermissionAsync("open-cloud:" .. scope) ~= "accept" then
				error("Scope '" .. scope .. "' has not been granted in Studio's MCP Permissions.", 0)
			end
		end
		local body, contentType = a.body, "application/json"
		if a.bodyEncoding == "multipart" or a.files and #a.files > 0 then
			local boundary, parts = H:GenerateGUID(false), {}
			local function field(name)
				assert(string.match(name, "^[%w_%.%-]+$"), "Invalid form field name")
				table.insert(parts, "--" .. boundary)
				return 'Content-Disposition: form-data; name="' .. name .. '"'
			end
			if body then
				assert(string.match(body, "^%s*{"), "Multipart body must be a JSON object")
				for k, v in H:JSONDecode(body) do
					table.insert(parts, field(k))
					table.insert(parts, "")
					table.insert(parts, if type(v) == "table" then H:JSONEncode(v) else tostring(v))
				end
			end
			local types = {bmp="image/bmp", fbx="model/fbx", flac="audio/flac", glb="model/gltf-binary", gltf="model/gltf+json",
				jpeg="image/jpeg", jpg="image/jpeg", mov="video/mov", mp3="audio/mpeg", mp4="video/mp4", ogg="audio/ogg",
				png="image/png", rbxm="model/x-rbxm", rbxmx="model/x-rbxmx", tga="image/tga", wav="audio/wav"}
			for _, file in a.files or {} do
				local filename = string.match(file.path, "[^/\\]+$")
				local mime = types[string.lower(string.match(filename, "%.([^.]+)$") or "")]
				assert(mime, "Unsupported upload extension")
				mime = file.contentType or mime
				assert(string.match(mime, "^[%w%.%+%-]+/[%w%.%+%-]+$"), "Invalid upload contentType")
				table.insert(parts, field(file.name) .. '; filename="' .. string.gsub(filename, '[%c"\\]', "_") .. '"')
				table.insert(parts, "Content-Type: " .. mime)
				table.insert(parts, "")
				local ok, limit = pcall(function() return game:GetFastInt("AssistantOpenCloudInvokeMaxFileSize") end)
				local bytes = plugin:GetPluginComponent("AssistantApplication"):ImportFileBinaryAsync(file.path, if ok then limit else 20971520)
				table.insert(parts, bytes)
			end
			table.insert(parts, "--" .. boundary .. "--\r\n")
			body, contentType = table.concat(parts, "\r\n"), "multipart/form-data; boundary=" .. boundary
		end
		-- The fixed chunk runs as an external MCP request. Only Studio handles authorization.
		local bridge = plugin:GetPluginComponent("AssistantBridge")
		local id = bridge:BindCodeAsync([=[
			local a = ...
			local http = game:GetService("HttpService")
			local ok, key = pcall(function() return http:RequestAccessTokenScopesAsync(http:JSONDecode(a.scopes)) end)
			if not ok then return {error = "Studio denied the requested Open Cloud scopes. Check MCP Permissions."} end
			local headers = {["x-api-key"] = key}
			if a.body then headers["Content-Type"] = a.contentType end
			local sent, response = pcall(function()
				return http:RequestAsync({Url = "https://apis.roblox.com" .. a.endpoint, Method = a.method, Headers = headers, Body = a.body})
			end)
			if not sent then return {error = "Studio could not send this Open Cloud request."} end
			local body = response.Body
			local truncated = #body > 50000
			if truncated then body = string.sub(body, 1, utf8.offset(body, 0, 50001) - 1) end
			return {success = response.Success, statusCode = response.StatusCode, statusMessage = response.StatusMessage,
				body = body, truncated = truncated}
		]=], true)
		local result = bridge:RunCodeAsync(id, {method = a.method, endpoint = a.endpoint,
			scopes = H:JSONEncode(a.scopes or {}), body = body, contentType = contentType})
		if result.error then error(result.error, 0) end
		return result
	end
	if name == "list_place" then return list() end
	if name == "save_place" then
		assert(game.PlaceId == a.placeId and game.GameId == a.universeId, "Studio is editing a different place")
		local title, truncated, reason = a.notes
		if title then
			local ok, limit = pcall(function() return game:GetFastInt("PVHMaxTitleChars") end)
			local after = utf8.offset(title, if ok and limit > 0 then limit + 1 else 51)
			if after and after <= #title then
				title, truncated = string.sub(title, 1, after - 1), true
			end
			local valid, result = pcall(get, api .. "place-version-history-api/v1/notes/validate?text=" .. H:UrlEncode(title))
			if not valid or result.isValid ~= true then
				title = nil
				reason = if valid then "Roblox rejected the title." else "Studio could not validate the title."
			end
		end
		-- Save even without edits when a title was requested. Never infer a version from game.PlaceVersion.
		-- Use the same change tracking as publish, so later edits stay unsaved.
		local saver = plugin:GetPluginComponent("PlaceSaver")
		if event then event('"SavingVersion"') end
		local success, saved = pcall(function() return saver:SaveAsync(title ~= nil) end)
		if event then event(H:JSONEncode({SavedVersion = success and saved.Status == "Saved"})) end
		if not success then error(saved, 0) end
		local result = {status = saved.Status, location = saved.Location, message = saved.Message, version = saved.Version}
		if a.notes then
			result.notesTruncated = truncated
			if not reason and saved.Status == "Saved" and saved.Version and saved.Version > 0 then
				local ok = pcall(function()
					plugin:GetPluginComponent("PlaceVersionHistory"):SaveVersionNotesAsync(a.placeId, saved.Version, {Title = title})
				end)
				if not ok then reason = "The version was saved but its title failed. Do not save again to retry." end
			else
				reason = reason or "Studio did not save a version."
			end
			result.notesSaved, result.notesError = reason == nil, reason
		end
		return result
	end
	error("unknown Studio tool", 0)
end
