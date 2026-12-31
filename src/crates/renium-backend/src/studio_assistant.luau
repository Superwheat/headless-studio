-- Access only enabled skills registered by Studio. The content is returned as text.
local function assistantSkills(name)
	local http = game:GetService("HttpRbxApiService")
	local url = "https://apis.roblox.com/studio-assistant/v1/skills/assets?limit=100"
	local cursor, names = "", {}
	repeat
		local data = H:JSONDecode(http:GetAsyncFullUrl(url .. cursor))
		for _, asset in data.assets or {} do
			if asset.isDisabled or not asset.name then continue end
			if name == asset.name then
				local id = string.format("%.0f", asset.assetId)
				local delivery = "https://assetdelivery.roblox.com/v1/asset/?id=" .. id .. "&permissionContext=ignoreUniverse"
				-- Asset delivery is a content host, outside HttpRbxApiService's API domains.
				local waiting = coroutine.running()
				H:RequestInternal({Url = delivery, Method = "GET"}):Start(function(_, response)
					task.defer(waiting, response)
				end)
				local response = coroutine.yield()
				local status = response and response.StatusCode or 0
				assert(status == 200, "Skill document HTTP " .. status)
				return response.Body:gsub("^%-%-%-\r?\n.-\n%-%-%-\r?\n", "")
			end
			table.insert(names, asset.name)
		end
		cursor = if data.cursor and data.cursor ~= "" then "&cursor=" .. H:UrlEncode(data.cursor) else ""
	until cursor == ""
	if name then error("No enabled skill named " .. name) end
	return table.concat(names, "\n")
end

function studioTools.skill(a)
	return {text = assistantSkills(a.skill_name)}
end

function studioTools.list_skills()
	local ok, names = pcall(assistantSkills)
	return {text = if ok then names else "Unable to list custom skills in Studio"}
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
