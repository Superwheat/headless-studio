--!optimize 2
-- Roblox didn't say what a player looks like, so the character came with the default looks. Once Roblox
-- answers it gets its own, which leaves the same character as a join with an answer.
local id, busy = ...
local players = game:GetService("Players")
-- A game's own script on a client may have asked.
if not game:GetService("RunService"):IsServer() then return end
-- What is asked below can fail as well, which comes here again.
local runs = busy[id]
busy[id] = os.clock() + 10
if runs then return end

-- Whether it has the default looks, and the game has changed nothing about them.
local function plain(character, humanoid)
	local given = humanoid:GetAppliedDescription()
	local colors = character:FindFirstChildOfClass("BodyColors")
	if not colors or given.Shirt + given.Pants + given.GraphicTShirt ~= 0 then return false end
	for _, i in character:GetChildren() do
		if i:IsA("Accoutrement") or i:IsA("CharacterAppearance") and i ~= colors then return false end
		local limb = if i:IsA("BasePart") then humanoid:GetLimb(i).Name else "Unknown"
		if limb ~= "Unknown" then
			local color = given[limb .. "Color"]:ToHex()
			if given[limb] ~= 0 or i.Transparency ~= 0 or i.Color:ToHex() ~= color or colors[limb .. "Color3"]:ToHex() ~= color then
				return false
			end
		end
	end
	return true
end

task.spawn(function()
	local came, looks = false, nil
	while true do
		local waiting, loading = {}, os.clock() < busy[id]
		-- The players of a test all have the looks of one account.
		for _, player in players:GetPlayers() do
			local character = player.Character
			local humanoid = character and character:FindFirstChildOfClass("Humanoid")
			if player.CharacterAppearanceId ~= id or not humanoid or busy[character] then
				continue
			elseif player:HasAppearanceLoaded() or humanoid.RigType == Enum.HumanoidRigType.R6 then
				-- Without an answer one of R6 never counts as loaded.
				if plain(character, humanoid) then waiting[character] = humanoid end
			else
				loading = true
			end
		end
		if came then
			for character, humanoid in waiting do
				busy[character] = true
				pcall(humanoid.ApplyDescriptionAsync, humanoid, looks)
				busy[character] = nil
			end
		elseif next(waiting) then
			came, looks = pcall(players.GetHumanoidDescriptionFromUserIdAsync, players, id)
			if came then continue end
		end
		if not (loading or next(waiting)) then break end
		task.wait(if next(waiting) then 3 else 0)
	end
	busy[id] = nil
end)
