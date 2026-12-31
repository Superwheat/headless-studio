-- Snapshot the active edit DataModel on demand. Source text stays in the backend.
local randomAudioIds, discoverPlayers
serve("discoverAudio", function(request)
	if randomAudioIds == nil then
		randomAudioIds = game:DefineFastFlag("AudioDiscoveryHandleRandomAssetIds", false)
		discoverPlayers = game:DefineFastFlag("AudioDiscoveryHandleAudioPlayer", false)
	end
	local ok, limit = pcall(game.GetFastInt, game, "AudioDiscoveryPermCheckMaxAssetIdsPerRequest")
	local batch = { universe = game.GameId, creator = game.CreatorId,
		group = game.CreatorType == Enum.CreatorType.Group, permission_limit = if ok then limit else nil,
		items = {}, last = false }
	local function read(x, class)
		if discoverPlayers and class == "AudioPlayer" then
			local content = x.AudioContent
			if content.SourceType == Enum.ContentSourceType.Uri then return content.Uri end
		elseif class == "Sound" then
			return x.SoundId, x.TimeLength
		elseif x:IsA("LuaSourceContainer") then
			if x.Parent.Name:lower() ~= "boombox" then return x.Source end
		elseif class == "StringValue" or class == "IntValue" then
			return tostring(x.Value)
		end
	end
	for _, name in { "Workspace", "ReplicatedFirst", "ReplicatedStorage", "ServerStorage",
		"ServerScriptService", "Lighting", "StarterGui", "StarterPack", "StarterPlayer", "SoundService", "Teams" } do
		for _, x in game:GetService(name):GetDescendants() do
			local class = x.ClassName
			local value, length = read(x, class)
			local assets = value and #value > 0 and api.audioIds(class, value, randomAudioIds)
			if assets then
				table.insert(batch.items, { id = idOf(x), class = class, name = x.Name,
					path = x:GetFullName(), length = length, assets = assets })
				if #batch.items == 128 then
					event(H:JSONEncode({ AudioReferences = batch }), request)
					table.clear(batch.items)
				end
			end
		end
	end
	batch.last = true
	reply(request, { AudioReferences = batch })
end)
