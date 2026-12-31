-- Rank live objects by name and class. Include source around references to
-- those objects so the model needn't guess a path or fetch files one by one.
if a.afterInput then task.wait(0.25) end
local words, query = {}, a.query:lower()
for word in query:gmatch("[%w_]+") do words[word] = true end
local player = game:GetService("Players").LocalPlayer
local gui = player and player:FindFirstChildOfClass("PlayerGui")
-- Play can be ready before Studio has copied StarterGui into this player.
if a.plan and gui then
	local deadline = os.clock() + 1
	for _, layer in game:GetService("StarterGui"):GetChildren() do
		if layer:IsA("LayerCollector") and not gui:FindFirstChild(layer.Name) then
			if not gui:WaitForChild(layer.Name, math.max(0, deadline - os.clock())) then break end
		end
	end
end
local editor = game:GetService("ScriptEditorService")
local reflection = game:GetService("ReflectionService")
local values = {}

local function describe(item)
	local path = item:GetFullName()
	if gui and item:IsDescendantOf(gui) then
		path = "LocalPlayer.PlayerGui" .. path:sub(#gui:GetFullName() + 1)
	end
	local parts = {item.ClassName, path}
	if a.plan then return table.concat(parts, " ") end
	local function add(kind, key, value)
		local text = tostring(value)
		if #text > 320 or not utf8.len(text) then return end
		if player then
			local id = path .. "." .. key
			values[id] = if values[id] == nil then text else false
		end
		table.insert(parts, kind .. " " .. key .. "=" .. text)
	end
	for key, value in item:GetAttributes() do add("attribute", key, value) end
	for _, field in reflection:GetPropertiesOfClass(item.ClassName) or {} do
		local key = field.Name
		if key == "Source" or key == "Name" or not (words[key:lower()] or key == "Text" or key == "Value") then continue end
		local ok, value = pcall(function() return item[key] end)
		if ok then add("property", key, value) end
	end
	local counts = {}
	for _, child in item:GetChildren() do
		counts[child.ClassName] = (counts[child.ClassName] or 0) + 1
	end
	for class, count in counts do table.insert(parts, string.format("children: %d %s", count, class)) end
	return table.concat(parts, " ")
end

local function mentioned(name)
	return words[name] or (name:find("%W") and query:find(name, 1, true))
end
local function namedPath(item)
	return query:find(item:GetFullName():lower(), 1, true)
end
local rows, scripts, refs, named = {}, {}, {}, {}
local function include(item, weight, term)
	if #rows == 14 and weight <= rows[14].weight then return end
	table.insert(rows, {item=item, weight=weight, term=term})
	table.sort(rows, function(a,b) return a.weight > b.weight end)
	rows[15] = nil
	return true
end
local chat = gui and gui:FindFirstChild("Chat")
local buttons = 0
local roots = if gui then {gui, workspace, game.ReplicatedStorage}
	else {workspace, game.ReplicatedStorage, game.ServerScriptService, game.ServerStorage, game.StarterGui,
		game.StarterPlayer, game.StarterPack, game.ReplicatedFirst, game.Lighting, game.SoundService, game:FindFirstChild("Teams")}
for _, root in roots do
	local items = root:GetDescendants()
	table.insert(items, root)
	for _, item in items do
		if not player and item:IsA("LuaSourceContainer") then
			local name = item.Name:lower()
			if name ~= item.ClassName:lower() and mentioned(name) then named[name] = true end
			table.insert(scripts, item)
			continue
		end
		if a.unit then continue end
		local name, class = item.Name:lower(), item.ClassName:lower()
		local control = root == gui and (item:IsA("GuiButton") or item:IsA("TextBox"))
		if root == gui then
			if chat and item:IsDescendantOf(chat) then continue end
			local layer = item
			while layer ~= gui do
				if (layer:IsA("GuiObject") and not layer.Visible) or (layer:IsA("LayerCollector") and not layer.Enabled) then break end
				layer = layer.Parent
			end
			if layer ~= gui then continue end
			if item:IsA("GuiButton") then buttons += 1 end
		end
		if mentioned(name)
			or (control and item:IsA("TextButton") and words[item.Text:lower()]) then
			refs[name] = (refs[name] or 0) + 1
			include(item, if namedPath(item) then 300 else 100 / refs[name])
		elseif words[class] or words[class .. "s"] then
			if include(item, 4) then refs[name] = 1 end
		elseif control then
			include(item, 1)
		end
	end
end

-- Common names such as Name or List can match hundreds of objects.
-- Find the most distinctive query term across files, even in a named script.
-- Store matches only. Read back the source of the few selected files.
local frequency, hits = {}, {}
for word in words do if #word >= 3 then frequency[word] = 0 end end
for word in refs do if #word > 0 then frequency[word] = 0 end end
for word in named do frequency[word] = 0 end
local function read(item)
	local ok, source = pcall(editor.GetEditorSource, editor, item)
	if not ok then return "" end
	-- Give the test designer signatures, not the implementation it must check.
	if not a.unit then return source end
	local signatures = {}
	for signature in source:gmatch("function%s*[%w_%.:]*%s*%b()") do
		table.insert(signatures, signature)
	end
	return table.concat(signatures, "\n")
end
for _, item in scripts do
	if a.unit and not item:IsA("ModuleScript") then continue end
	local source, found = read(item):lower(), {}
	for word, count in frequency do
		if source:find(word, 1, true) then
			frequency[word] = count + 1
			table.insert(found, word)
		end
	end
	hits[item] = found
end
for item, found in hits do
	local name = item.Name:lower()
	local weight = if namedPath(item) then 300
		elseif named[name] then 120
		elseif a.unit then 1 else 0
	-- For a named file, include its callers but avoid attributing unrelated
	-- code to it merely because one of the search terms matched a comment.
	local relevant = weight > 0 or not next(named)
	local best, term = 0, ""
	for _, word in found do
		if named[word] then relevant = true end
		local score = (#word + (if refs[word] then 5 / refs[word] else 0)) ^ 2 / frequency[word]
		if score > best then best, term = score, word end
	end
	if relevant and (best > 0 or weight > 0) then include(item, weight + math.min(best, 110), term) end
end

-- Prefer a definition to an earlier reference, forward declaration or substring.
local function excerpt(source, term, size)
	if #source <= size then return source end
	local text = source:lower()
	local pos = text:find(term, 1, true) or 1
	if term:match("^[%w_]+$") then
		local id = "%f[%w_]" .. term .. "%f[^%w_]"
		pos = text:find("function%s+[%w_%.:]*" .. id .. "%s*%(")
			or text:find(id .. "%s*=[^=]") or text:find(id) or pos
	end
	local start = math.max(1, pos - 100)
	local last = math.min(#source + 1, start + size)
	return source:sub(utf8.offset(source, 0, start), utf8.offset(source, 0, last) - 1)
end

local lines, length, modules = {}, 0, {}
if player then table.insert(lines, "Visible buttons in game UI: " .. buttons) end
if player and not a.plan then
	local character = player.Character
	local humanoid = character and character:FindFirstChildOfClass("Humanoid")
	local function report(name, value)
		values["LocalPlayer.Character." .. name] = tostring(value)
		table.insert(lines, "Character." .. name .. "=" .. tostring(value))
	end
	if character then
		local p = character:GetPivot().Position
		report("Position", string.format("%.3f, %.3f, %.3f", p.X, p.Y, p.Z))
	else
		table.insert(lines, "No character")
	end
	if humanoid then
		report("Health", humanoid.Health)
		report("Alive", humanoid.Health > 0)
		report("HumanoidState", humanoid:GetState().Name)
	end
end
for _, row in rows do
	local item = row.item
	local line
	if row.term then
		local snippet = excerpt(read(item), row.term, if row.weight > 100 then 800 else 400)
		line = "FILE " .. item:GetFullName() .. " (" .. item.ClassName .. "):\n" .. snippet .. "\nEND FILE"
	else
		line = describe(item)
	end
	if item:IsA("ModuleScript") then table.insert(modules, item:GetFullName()) end
	table.insert(lines, line)
	length += #line
	if length > 1800 then break end
end
return {text=table.concat(lines, "\n"), values=values, modules=modules}
