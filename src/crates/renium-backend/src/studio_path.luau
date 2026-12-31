-- Resolve dot paths from the data model selected by the request.
local function pathRoot(path)
	local parts = string.split(path, ".")
	local first = parts[1]
	if first == "game" then return game, parts, 2 end
	if first == "LocalPlayer" then
		return assert(game:GetService("Players").LocalPlayer, "No local player"), parts, 2
	end
	if first == "Workspace" or first == "workspace" then return workspace, parts, 2 end
	return game, parts, 1
end

local function resolve(path, parent)
	local item, parts, start = pathRoot(path)
	for i = start, #parts - (if parent then 1 else 0) do
		item = assert(item:FindFirstChild(parts[i]), "No instance at " .. path)
	end
	return item, parts[#parts]
end
