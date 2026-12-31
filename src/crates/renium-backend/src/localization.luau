-- LocalizationTools: Util/EmbeddedTableUtil drives LocalizationService, and with
-- EnableLocalizedLocalizationToolsErrorsApi Util/MapEngineErrors localizes import errors
-- before they are warned. Thunks/LoadPluginMetadata reloads on GameId changes.
local function localizationHandler(reply, event, H, send)
	local ENGINE_ERRORS = {
		{ "^Error reading (.-): Missing a Key or Source header column.$", "MissingKeyOrSource" },
		{ "^.+%s(.+)%s?: Missing a Key or Source header column.%s?.*$", "MissingKeyOrSource" },
		{ "^.+%s(.+)%s?: Error opening CSV .-: Invalid UTF%-8. File must be UTF%-8 encoded.%s?.*$", "NonUtf8" },
		{ "^Error opening CSV (.-): Invalid UTF%-8. File must be UTF%-8 encoded.$", "NonUtf8" },
	}
	local service = game:GetService("LocalizationService")
	local localized = game:GetEngineFeature("EnableLocalizedLocalizationToolsErrorsApi")
	local http = game:GetService("HttpRbxApiService")
	local base = game:GetService("ContentProvider").BaseUrl
	local domain = base:match("://[^.]+%.([^/]+)")
	local function url(host, path)
		return "https://" .. host .. "." .. domain .. "/v1/" .. path
	end
	local function get(host, path)
		return H:JSONDecode(http:GetAsyncFullUrl(url(host, path)))
	end
	pcall(game.DefineFastFlag, game, "ImageLocalizationFeatureEnabled", false)
	local cloud, watch = {}
	local function state()
		return { Localization = {
			running = service.IsTextScraperRunning,
			images = game:GetFastFlag("ImageLocalizationFeatureEnabled"),
			id = game.GameId, tableId = cloud.tableId,
			url = base .. "localization/games/" .. game.GameId .. "/configure",
			busy = cloud.busy, message = cloud.message,
		} }
	end
	local function update(message, busy)
		cloud.message, cloud.busy = message, busy
		event(H:JSONEncode(state()))
	end
	-- LoadPluginMetadata. Only a table with languages and a translation role
	-- gets cloud actions. A GameId change invalidates pending requests.
	local function load()
		if game.GameId == 0 then return end
		local current, id = cloud, game.GameId
		local ok, err = pcall(function()
			local languages = {}
			for _, row in get("locale", "locales").data do
				if row.isEnabledForInGameUgc then languages[row.locale.language.languageCode] = true end
			end
			if not next(languages) then return end
			local roles = get("translationroles", "game-localization-roles/games/" .. id .. "/current-user/roles")
			for _, role in roles.data do
				if role == "owner" or role == "collaborator" or role == "translator" then
					if current ~= cloud then return end
					local endpoint = url("gameinternationalization", "autolocalization/games/" .. id .. "/autolocalizationtable")
					local data = H:JSONDecode(http:PostAsyncFullUrl(endpoint, ""))
					current.languages, current.tableId = languages, data.autoLocalizationTableId
					return
				end
			end
		end)
		if not ok then warn(err) end
	end
	local function changed()
		cloud = { gameId = game.GameId }
		event(H:JSONEncode(state()))
		load()
		if watch then event(H:JSONEncode(state())) end
	end

	-- ImageLocalizationSection #3 preserves order, duplicates and empty Image values.
	local function uploadImages()
		if not game:GetFastFlag("ImageLocalizationFeatureEnabled") then return end
		local ids = {}
		for _, node in workspace:GetDescendants() do
			if node:IsA("ImageLabel") or node:IsA("ImageButton") then
				table.insert(ids, node.Image)
			end
		end
		if #ids == 0 then return end
		H:RequestInternal({
			Url = "https://apis.sitetest1.robloxlabs.com/image-localization-api/v1/image-localization/ingest",
			Method = "POST", Headers = { ["Content-Type"] = "application/json" },
			Body = H:JSONEncode({ assetIds = ids, universeId = game.GameId }),
		}):Start(function(ok, response)
			if not ok then
				warn("Error on request: " .. tostring(response))
			elseif not response.Success then
				warn("Error returned: " .. response.StatusCode .. " " .. response.StatusMessage .. " " .. response.Body)
			end
		end)
	end

	local function download(current)
		local entries, cursor = {}, ""
		local path = "localization-table/tables/" .. current.tableId .. "/entries?cursor=%s&gameId=" .. game.GameId
		repeat
			local page = get("localizationtables", path:format(H:UrlEncode(cursor)))
			if current ~= cloud then return end
			for _, row in page.data do
				local key, values = row.identifier, {}
				for _, value in row.translations or {} do
					assert(type(value.locale) == "string")
					values[value.locale] = value.translationText or ""
				end
				table.insert(entries, {
					Key = key.key or "", Source = key.source or "", Context = key.context or "",
					Example = row.metadata and row.metadata.example or "", Values = values,
				})
			end
			cursor = page.nextPageCursor
		until not cursor or cursor == ""
		local tab = Instance.new("LocalizationTable")
		local ok, err = pcall(tab.SetEntries, tab, entries)
		if not ok then
			tab:Destroy()
			error(err)
		end
		return tab
	end

	local function readEntries(tab)
		local ok, rows = pcall(tab.GetEntries, tab)
		tab:Destroy()
		if not ok then error(rows, 0) end
		return rows
	end

	local function prepare(current, replace)
		local tab = service:PromptUploadCSVToGameTable()
		if not tab then return end
		local rows = readEntries(tab)
		if current ~= cloud then return end
		update("ComputingPatchMessage", true)
		local host, id = "gameinternationalization", game.GameId
		local source = get(host, "source-language/games/" .. id).languageCode
		local supported = {}
		for _, lang in get(host, "supported-languages/games/" .. id).data do
			table.insert(supported, lang.languageCode)
		end
		if current ~= cloud then return end
		local limits = { Context = 500, Key = 300, Source = 300, Example = 300, Translation = 300, Locale = 100 }
		for field, default in limits do
			local flag = "LocalizationToolsCloudTable" .. field .. "Length"
			pcall(game.DefineFastInt, game, flag, default)
			limits[field] = game:GetFastInt(flag)
		end
		local previous = download(current)
		if not previous then return end
		return H:JSONEncode({
			rows = rows, old = readEntries(previous), replace = replace, source = source or "",
			supported = supported, languages = current.languages, limits = limits,
			rowMax = game:GetFastInt("LocalizationTableUploadRowMax"),
			translationMax = game:GetFastInt("LocalizationTableUploadTranslationMax"),
		})
	end

	-- UploadCloudTable starts all pages together. Preserve page order when
	-- reporting the rejected identifiers (38) and translations (43).
	local function patch(current, endpoint, pages, labels)
		if #pages == 0 then return end
		assert(cloud == current and current.gameId == game.GameId)
		local waiting, remaining, results = coroutine.running(), #pages, {}
		for i, body in pages do
			H:RequestInternal({
				Url = endpoint, Method = "PATCH", Body = body,
				Headers = { ["Content-Type"] = "application/json" },
			}):Start(function(ok, response)
				results[i] = ok and response
				remaining -= 1
				if remaining == 0 then task.defer(waiting) end
			end)
		end
		coroutine.yield()
		assert(cloud == current and current.gameId == game.GameId)
		local identifiers, translations = {}, {}
		for i = 1, #pages do
			local result = results[i]
			assert(result and result.StatusCode == 200, result and result.StatusMessage)
			if not labels or not result.Body or result.Body == "" then continue end
			for _, entry in H:JSONDecode(result.Body).failedEntriesAndTranslations or {} do
				local code = entry.error and tostring(entry.error.errorCode)
				if code == "38" and entry.identifier then
					table.insert(identifiers, entry.identifier)
				elseif code == "43" and entry.translations then
					for _, value in entry.translations do table.insert(translations, value) end
				end
			end
		end
		if #identifiers + #translations > 0 then
			warn(labels[1])
			if #identifiers > 0 then
				print(labels[2])
				print(identifiers)
			end
			if #translations > 0 then
				print(labels[3])
				print(translations)
			end
		end
	end

	local function apply(current, a)
		local host, id = "gameinternationalization", game.GameId
		local languages = {}
		for _, language in a.languages do
			table.insert(languages, { languageCodeType = "Language", languageCode = language, delete = false })
		end
		if #languages > 0 then
			patch(current, url(host, "supported-languages/games/" .. id), { H:JSONEncode(languages) })
		end
		local endpoint = url("localizationtables", "localization-table/tables/" .. current.tableId .. "?gameId=" .. id)
		patch(current, endpoint, a.pages, a.labels)
		if current == cloud and id == game.GameId then
			local endpoint = url(host, "localizationtable/games/" .. id .. "/assets-generation-request")
			task.spawn(function()
				local ok, err = pcall(http.PostAsyncFullUrl, http, endpoint, "")
				if not ok then warn(err) end
			end)
		end
	end

	return function(request, a, raw)
		if raw ~= "" then a = H:JSONDecode(raw) end
		if a.op == "close" then
			if watch then
				watch:Disconnect()
				watch = nil
			end
			if not cloud.applying then cloud = {} end
		elseif a.op == "state" then
			watch = watch or game:GetPropertyChangedSignal("GameId"):Connect(changed)
			if not cloud.busy or cloud.gameId ~= game.GameId then
				cloud = { gameId = game.GameId }
				load()
			end
		elseif a.op == "images" then
			uploadImages()
		elseif (a.op == "update" or a.op == "replace") and not cloud.busy and cloud.tableId and cloud.tableId == a.tableId then
			local current = cloud
			update("OpenCSVFileMessage", true)
			local ok, data = pcall(prepare, current, a.op == "replace")
			if current == cloud then
				if ok and data then
					current.token = request
					update("ConfirmUploadMessage", true)
					return send(request, '"AssetResult"', false, data)
				end
				local canceled = ok or data == "No file selected"
				if not canceled then warn(data) end
				current.busy = false
				current.message = if canceled then "UploadCanceledMessage" else "UploadFailedMessage"
			end
		elseif cloud.token and cloud.token == a.token and cloud.tableId == a.tableId then
			for _, message in a.warnings or {} do warn(message) end
			if a.op == "apply" then
				local current = cloud
				current.token, current.applying = nil, true
				update("UploadingPatchMessage", true)
				local ok, err = pcall(apply, current, a)
				if current == cloud then
					if not ok then warn(err) end
					current.busy, current.applying = false, false
					current.message = if ok then "UploadCompletedMessage" else "UploadFailedMessage"
					if not watch then cloud = {} end
				end
			elseif a.op == "cancel" or a.op == "invalid" then
				cloud.token, cloud.busy = nil, false
				cloud.message = if a.op == "cancel" then "UploadCanceledMessage" else "UploadFailedMessage"
			end
		elseif a.op == "download" and not cloud.busy and cloud.tableId and cloud.tableId == a.tableId then
			local current = cloud
			update("DownloadingTableMessage", true)
			local ok, err = pcall(function()
				local tab = download(current)
				if not tab then return end
				update("SelectCSVFileMessage", true)
				local saved, problem = pcall(service.PromptDownloadGameTableToCSV, service, tab)
				tab:Destroy()
				if not saved then error(problem) end
			end)
			if current == cloud then
				if not ok then warn(err) end
				cloud.busy = false
				cloud.message = if ok then "TableWrittenToFileMessage" else "DownloadFailedMessage"
			end
		elseif a.op == "toggle" then
			if service.IsTextScraperRunning then service:StopTextScraper() else service:StartTextScraper() end
		elseif a.op == "export" then
			pcall(service.PromptExportToCSVs, service)
		elseif a.op == "import" then
			-- The native CSV reader updates existing tables safely, but parents new
			-- ones outside the DataModel write lock. Create those in Edit first.
			local created = {}
			for _, tableName in a.tables do
				local tab = service:FindFirstChild(tableName)
				if not tab or not tab:IsA("LocalizationTable") then
					tab = Instance.new("LocalizationTable")
					tab.Name = tableName
					tab.Parent = service
					table.insert(created, tab)
				end
			end
			local ok, err = pcall(service.PromptImportFromCSVs, service)
			if not ok then
				for _, tab in created do
					if #tab:GetEntries() == 0 then tab:Destroy() end
				end
			end
			if not ok and err ~= "No file selected" and localized then
				for _, entry in ENGINE_ERRORS do
					local name = string.match(err, entry[1])
					if name then
						err = string.gsub(a.errors[entry[2]], "{1}", function() return name end)
						break
					end
				end
				warn(err)
			end
		end
		reply(request, state())
		return not watch and not cloud.applying
	end
end

local function registerLocalization(serve, reply, event, H, send)
	local handler
	serve("localization", function(request, a, raw)
		handler = handler or localizationHandler(reply, event, H, send)
		local active = handler
		if active(request, a, raw) and active == handler then handler = nil end
	end)
end
