local skillUrl = "https://apis.roblox.com/studio-assistant/v1/skills/assets"

local function skillAssets()
	local http = game:GetService("HttpRbxApiService")
	local cursor, assets = "", {}
	repeat
		local data = H:JSONDecode(http:GetAsyncFullUrl(skillUrl .. "?limit=100" .. cursor))
		for _, asset in data.assets or {} do
			if asset.name then assets[asset.name] = asset end
		end
		cursor = if data.cursor and data.cursor ~= "" then "&cursor=" .. H:UrlEncode(data.cursor) else ""
	until cursor == ""
	return assets
end

local function skillBody(asset)
	local id = string.format("%.0f", asset.assetId)
	local delivery = "https://assetdelivery.roblox.com/v1/asset/?id=" .. id .. "&permissionContext=ignoreUniverse"
	local waiting = coroutine.running()
	H:RequestInternal({Url = delivery, Method = "GET"}):Start(function(_, response)
		task.defer(waiting, response)
	end)
	local response = coroutine.yield()
	local status = response and response.StatusCode or 0
	assert(status == 200, "Skill document HTTP " .. status)
	return (response.Body:gsub("^%-%-%-\r?\n.-\n%-%-%-\r?\n", ""))
end

function studioTools.skill(a)
	local asset = skillAssets()[a.skill_name]
	assert(asset and not asset.isDisabled, "No enabled skill named " .. a.skill_name)
	return {text = skillBody(asset)}
end

function studioTools.list_skills()
	local ok, assets = pcall(skillAssets)
	local function settings(key)
		return plugin:GetPluginComponent("AssistantApplication"):GetUserSettingsAsync(key)
	end
	local function names(key)
		local read, value = pcall(settings, key)
		return if read and type(value) == "table" then value else {}
	end
	pcall(game.DefineFastString, game, "AssistantSkillsAllowlist", "")
	local read, folders = pcall(game.GetFastString, game, "AssistantSkillsAllowlist")
	return {
		assets = if ok then assets else nil,
		disabled = names("AssistantDisabledSkills"), enabled = names("AssistantEnabledSkills"),
		folders = if read then folders else nil,
	}
end

local function saveSkill(id, name, description, body, disabled)
	local text = "---\nname: " .. name .. "\ndescription: " .. description .. "\n---\n" .. body
	local result = game:GetService("PublishService"):CreateAssetOrAssetVersionAndPollAssetWithTelemetryAsyncWithAddParamErrorJson(text, {
		AssetId = id, AssetName = name, Description = description, AssetType = Enum.AssetType.TextDocument,
		CreatorType = Enum.AssetCreatorType.User, CreatorId = game:GetService("StudioService"):GetUserId(),
		ContentType = "application/octet-stream", Token = "", AdditionalParameters = {},
	})
	if id == 0 then id = if type(result) == "table" then result.AssetId else result end
	assert(type(id) == "number" and id > 0, "Studio did not return a skill asset")
	local asset = {assetId = id, name = name, description = description, isDisabled = disabled}
	local http = game:GetService("HttpRbxApiService")
	local ok = pcall(function() http:PostAsyncFullUrl(skillUrl, H:JSONEncode({assets = {asset}})) end)
	assert(ok, "The document was saved, but Assistant could not sync the skill")
end

function studioTools.create_skill(a)
	local name = a.skill_name
	assert(not skillAssets()[name], 'A skill named "' .. name .. '" already exists.')
	saveSkill(0, name, a.skill_description, a.skill_body, false)
	return {text = 'Skill "' .. name .. '" created successfully. It is now available in the Skills tab under Personal.'}
end

function studioTools.edit_skill(a)
	local assets = skillAssets()
	local old = assets[a.skill_name]
	assert(old, 'Skill "' .. a.skill_name .. '" not found.')
	local name = a.new_name or a.skill_name
	assert(not assets[name] or assets[name] == old, 'A skill named "' .. name .. '" already exists.')
	saveSkill(old.assetId, name, a.new_description or old.description, a.new_skill_body or skillBody(old), old.isDisabled == true)
	return {text = 'Skill "' .. name .. '" updated successfully.', structuredContent = {skillName = name}}
end

function studioTools.submit_feedback(a)
	local feedback = a.feedback
	local lower = feedback:lower()
	assert(not (lower:find("%S+@%S+") or lower:find("%d%d%d%d%d%d%d%d%d")
		or lower:find("bearer%s+") or lower:find("private key") or lower:find("password%s*[:=]")
		or lower:find("token%s*[:=]") or lower:find("key%s*[:=]") or lower:find("secret%s*[:=]")),
		"Remove personal details and credentials from feedback first")
	local field = Enum.TelemetryStandardizedField
	local accepted = game:GetService("TelemetryService"):LogEvent({
		eventName = "StudioAssistantMcpFeedback", description = "Studio MCP feedback",
		backends = {Enum.TelemetryBackend.EventIngest, Enum.TelemetryBackend.Points},
		lastUpdated = {26, 11, 5}, throttlingPercentage = 10000,
	}, {
		customFields = {feedback = feedback, feedbackCharacters = #feedback, clientName = "Headless Studio",
			timestampMilliseconds = DateTime.now().UnixTimestampMillis},
		standardizedFields = {field.AddPlaceId, field.AddUniverseId, field.AddPlaceInstanceId, field.AddSessionInfo},
	})
	assert(accepted, "Studio did not accept feedback")
	return {text = "Studio accepted the feedback."}
end

-- The four parts of an action URI belong together. GetAsync supplies
-- the live check marks, which can differ from those in the catalog.
local function toggles(a)
	local actions = plugin:GetPluginComponent("Actions")
	local list, uris = {}, {}
	for _, item in actions:ListAsync() do
		local u = item.Uri
		if not (item.Checkable and u and u.PluginId and u.ItemId)
			or item.Enabled == false or item.Visible == false then continue end
		if a and (u.PluginId ~= a.plugin_id or u.ItemId ~= a.item_id
			or (a.data_model and u.DataModel ~= a.data_model)
			or (a.plugin_type and (u.PluginType or "Feature") ~= a.plugin_type)) then continue end
		table.insert(list, item)
		table.insert(uris, u)
	end
	local states = if #uris > 0 then actions:GetAsync(uris) else {}
	for i, item in list do
		local u = item.Uri
		list[i] = {dataModel=u.DataModel, pluginType=u.PluginType or "Feature",
			pluginId=u.PluginId, itemId=u.ItemId, text=item.Text, open=(states[i] or item).Checked == true}
	end
	if not a then return {actions=list} end
	assert(#list > 0, "No available toggle with these ids. Call list_plugin_actions.")
	assert(#list == 1, "Several toggles match. Supply data_model and plugin_type.")
	local row = list[1]
	if row.open ~= (a.open ~= false) then
		actions:ActivateAsync(uris[1])
		row.open = actions:GetAsync(uris)[1].Checked == true
		assert(row.open == (a.open ~= false), "Studio did not change this toggle")
	end
	return {action=row}
end

function studioTools.list_plugin_actions()
	return toggles()
end

function studioTools.open_plugin(a)
	return toggles(a)
end

function studioTools.list_plugin_guis(a)
	local guis = {}
	for _, entries in game:GetService("PluginManagementService"):ListPluginGuisAsync() do
		for _, uri in entries do
			if uri.ItemId then guis[uri.ItemId] = uri end
		end
	end
	local rows = {}
	for _, panel in a.panels do
		if not panel.open then continue end
		local uri = guis[panel.id] or {}
		table.insert(rows, {plugin_gui_id=panel.id, plugin=uri.PluginId or panel.title,
			dataModel=uri.DataModel or "Edit", type=uri.PluginType, title=panel.title})
	end
	return {guis=rows}
end
