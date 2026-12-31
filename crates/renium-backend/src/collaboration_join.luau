-- TeamCreateCollaborators is the standalone blocked-join prompt, separate from presence.
if not api.standalone then return end
local function flag(name)
	pcall(game.DefineFastFlag, game, name, false)
	local ok, value = pcall(game.GetFastFlag, game, name)
	return ok and value
end
if not flag("EnableTeamCreateCollaborators6") then return end

local generation, active = 0, nil
local function update(s, fields)
	if s ~= active then return end
	fields.token = s.token
	cloudEvent({ collaborationJoin = fields })
end

local function request(s, path, body, callback)
	local headers = {["Content-Type"] = "application/json", Accept = "application/json"}
	if string.find(path, "^child%-requests") then
		headers["robloxctx-authenticated-userid"] = tostring(Studio:GetUserId())
	end
	H:RequestInternal({
		Method = body and "POST" or "GET",
		Url = body and "https://apis.roblox.com/" .. path or "https://develop.roblox.com/" .. path,
		Headers = headers, Body = body and H:JSONEncode(body),
	}):Start(function(ok, response)
		if active ~= s then return end
		if type(response) ~= "table" then response = {} end
		local decoded, data = pcall(H.JSONDecode, H, response and response.Body or "")
		callback(decoded and data or {}, response and response.StatusCode or 0, ok)
	end)
end

local function profiles(s, data)
	local rows = {}
	s.strangers = 0
	for _, user in data.userInsights or {} do
		local row = { id = user.targetUser, mutual = 0 }
		for _, insight in user.profileInsights or {} do
			if insight.friendshipAgeInsight then
				row.age = DateTime.now().UnixTimestamp - (insight.friendshipAgeInsight.friendsSinceDateTime.seconds or 0)
			end
			if insight.accountCreationDateInsight then
				local created = insight.accountCreationDateInsight.accountCreatedDateTime
				row.year = DateTime.fromUnixTimestamp(created.seconds or 0):FormatLocalTime("YYYY", Studio.StudioLocaleId)
			end
			if insight.mutualFriendInsight then
				for _ in insight.mutualFriendInsight.mutualFriends or {} do row.mutual += 1 end
			end
		end
		if not row.age then s.strangers += 1 end
		table.insert(rows, row)
	end
	update(s, { rows = rows })
end

local function show()
	local info = plugin:GetPluginComponent("ModerationController"):GetCollaborationJoinInfoAsync()
	local result = info and info.collaborationJoinResult or {}
	local caps = result.userCapabilities or {}
	local ids = {}
	if result.success == false then
		for _, user in result.requiresTrustedConnection or {} do
			if user and typeof(user.userId) == "number" then table.insert(ids, user.userId) end
		end
		if #ids == 0 and typeof(result.failedAgainstUserId) == "number" then table.insert(ids, result.failedAgainstUserId) end
	end
	generation += 1
	local universe = info and typeof(info.universeId) == "number" and info.universeId or 0
	local place = info and typeof(info.placeId) == "number" and info.placeId or 0
	local s = { token = generation, ids = ids, universe = universe, place = place, caps = caps,
		snooze = flag("TeamCreateCollaboratorsRemindMeLater") and place ~= 0 }
	active = s
	update(s, { open = true, requires = #ids > 0, link = caps.canUseAddTfLinks == true,
		linked = caps.canUseLinkedParent == true, approved = caps.canCollabAllPcApproved == true, snooze = s.snooze })
end

local function load(s)
	local universe, ids = s.universe, s.ids
	if universe ~= 0 then
		local multi = flag("TeamCreateCollaboratorsUseUniverseMultiget")
		local url = if multi then "v1/universes/multiget?ids=%d" else "v2/universes/%d/configuration"
		request(s, string.format(url, universe), nil, function(data)
			local row = if multi then data.data and data.data[1] else data
			s.name = row and row.name
		end)
	end
	if #ids == 0 then return end
	request(s, "profile-insights-api/v1/multiProfileInsights", {
		userIds = ids, count = 4, rankingStrategy = "tc_info_boost",
	}, function(data) profiles(s, data) end)
	task.spawn(function()
		local users = {}
		for _, u in game:GetService("UserService"):GetUserInfosByUserIdsAsync(ids) do
			users[tostring(u.Id)] = { display = u.DisplayName, name = u.Username }
		end
		update(s, { users = users })
	end)
	if s.caps.canUseAddTfLinks and universe ~= 0 then
		request(s, "team-create-service/v1/GetTrustedFriendsLink", {
			targetUserIds = ids, universeId = universe, actorUserId = Studio:GetUserId(),
		}, function(data)
			s.link = data.link
			if s.link then update(s, { ready = true }) end
		end)
	end
end

serve("collaborationJoin", function(r, args)
	local s = active
	if s and s.token == args.token then
		if args.action == "load" then
			load(s)
		elseif args.action == "close" then
			active = nil
		elseif args.action == "snooze" and s.snooze then
			game:GetService("StartPageService"):openPlace(s.place, s.universe, false, true)
			update(s, { done = true })
		elseif args.action == "copy" and s.link then
			Studio:CopyToClipboard(s.link)
			update(s, { copied = true })
		elseif args.action == "send" and not s.caps.canUseAddTfLinks and not s.pending then
			local linked = s.caps.canUseLinkedParent
			local email = not linked and args.email or nil
			if linked or (email and string.match(email, "^[%w%.%+%-_]+@[%w%-]+%.[%w%.%-]+$")) then
				s.pending = true
				local path = linked and "send-request-to-all-parents" or "send-request-to-new-parent"
				request(s, "child-requests-api/v1/" .. path, {
					email = email, requestType = "BulkAddTrustedConnections",
					requestDetails = { targetUserIds = table.concat(s.ids, ","), gameId = tostring(s.universe) },
				}, function(data, status, ok)
					s.pending = nil
					local reason = data.errors and data.errors[1] and data.errors[1].message or data.message
					update(s, { done = ok and status == 200, status = status, name = s.name,
						challenge = reason == "Challenge required to authorize request",
						strangers = flag("TeamCreateCollaboratorsNotFriendsBanner") and s.strangers or 0 })
				end)
			end
		end
	end
	send(r, "null", false)
end)

task.spawn(function()
	local uri = { DataModel = "Standalone", PluginId = "TeamCreateCollaborators", Category = "Actions", ItemId = "Toggle" }
	local action = { Uri = uri, Enabled = true, Visible = true, Checked = false, Checkable = false }
	plugin:GetPluginComponent("Actions"):CreateAsync(action, true)[1]:Connect(show)
end)
