local editor = game:GetService("ScriptEditorService")
local function source(item)
	assert(item:IsA("LuaSourceContainer"), "Not a script: " .. item:GetFullName())
	return editor:GetEditorSource(item)
end

if op == "script_read" then
	local content = source(resolve(a.target_file))
	local lines = content:split("\n")
	local first, last = a.start_line_one_indexed, a.end_line_one_indexed_inclusive
	if a.should_read_entire_file ~= false then
		assert(not first and not last, "Set should_read_entire_file to false for a range")
		if content == "" then return "" end
		first, last = 1, #lines
	end
	assert(first and last and first <= last and first <= #lines, "Invalid line range")
	local out = {}
	for i = first, math.min(last, #lines) do
		table.insert(out, string.format("%6d→%s", i, lines[i]))
	end
	return table.concat(out, "\n")
end

if op == "multi_edit" then
	local parent, name = resolve(a.file_path, true)
	assert(name ~= "" and #a.edits > 0, "Provide a script name and at least one edit")
	local item = parent:FindFirstChild(name)
	assert(item or a.className, "className is required to create a script")
	local before = if item then source(item) else ""
	local content = before
	-- Check the whole sequence before changing the editor or parenting a new script.
	for i, edit in a.edits do
		local old, new = edit.old_string, edit.new_string
		assert(type(old) == "string" and type(new) == "string" and old ~= new, "Invalid edit " .. i)
		assert(edit.replace_all == nil or type(edit.replace_all) == "boolean", "Invalid replace_all")
		if old == "" then
			assert(i == 1 and content == "", "Only an empty script can take an empty old_string")
			content = new
		elseif edit.replace_all then
			local parts = content:split(old)
			assert(#parts > 1, "No match for edit " .. i)
			content = table.concat(parts, new)
		else
			local first, last = content:find(old, 1, true)
			assert(first, "No match for edit " .. i)
			content = content:sub(1, first - 1) .. new .. content:sub(last + 1)
		end
	end
	if item then
		editor:UpdateSourceAsync(item, function(current)
			assert(current == before, "The script changed during the edit")
			return content
		end)
	else
		item = Instance.new(a.className)
		item.Name, item.Source = name, content
		item.Parent = parent
	end
	return string.format("%s (%s) with %d edits applied", item:GetFullName(), item.ClassName, #a.edits)
end

local function visible(item)
	local path = item:GetFullName()
	return not (path:match("^CoreGui") or path:match("^PlayerGui") or path:match("^LoadedCode"))
end

local terms = {}
for word in (a.keywords or ""):lower():gmatch("[^,%s]+") do table.insert(terms, word) end
local function matches(item)
	if a.instance_type and a.instance_type ~= "" and not item:IsA(a.instance_type) then return false end
	if #terms == 0 then return true end
	local name = item.Name:lower()
	for _, word in terms do
		if name:find(word, 1, true) then return true end
	end
	return false
end

if op == "script_search" or op == "script_grep" then
	local out = {}
	local query = if op == "script_grep" then a.query:lower() else nil
	for _, item in game:GetDescendants() do
		if not item:IsA("LuaSourceContainer") or not visible(item) then continue end
		local path = item:GetFullName()
		if query then
			local ok, content = pcall(source, item)
			if not ok then continue end
			for i, line in content:split("\n") do
				if line:lower():find(query) then
					table.insert(out, string.format("Path: %s | Line: %d | %s", path, i, line))
					if #out == 50 then break end
				end
			end
			if #out == 50 then break end
		elseif matches(item) then
			table.insert(out, string.format("Name: %s | Type: %s | Path: %s", item.Name, item.ClassName, path))
			if #out == 10 then break end
		end
	end
	return table.concat(out, "\n")
end

if op == "search_game_tree" then
	local root = if a.path and a.path ~= "" then resolve(a.path) else game
	local level, out = {root}, {}
	local limit, depth = a.head_limit or 200, math.min(a.max_depth or 3, 10)
	for d = 0, depth do
		local below = {}
		for _, item in level do
			if not visible(item) then continue end
			local children = item:GetChildren()
			if matches(item) then
				local row = {name=item.Name, className=item.ClassName, fullPath=item:GetFullName(),
					parentName=if item.Parent then item.Parent.Name else nil}
				if d == depth and #children > 0 then
					local counts, labels, count = {}, {}, 0
					for _, child in children do
						counts[child.ClassName] = (counts[child.ClassName] or 0) + 1
						if matches(child) then count += 1 end
					end
					for class, n in counts do table.insert(labels, n .. " " .. class) end
					table.sort(labels)
					row.childSummary = string.format("%d children (%s)", #children, table.concat(labels, ", "))
					if count > 0 then row.unexploredChildCount = count end
				end
				table.insert(out, row)
				if #out >= limit then return out end
			end
			if d < depth then table.move(children, 1, #children, #below + 1, below) end
		end
		if #below == 0 then break end
		level = below
	end
	return out
end

-- A direct answer to an attribute question needs no generated interpretation.
if op == "attribute" then
	assert(a.attribute, "Supply the attribute name")
	local value = resolve(a.path):GetAttribute(a.attribute)
	assert(value ~= nil, "No such attribute")
	return tostring(value)
end

local function inspect(item)
	-- The agent can read attributes without receiving unrelated properties.
	if op == "inspect" then
		return {name=item.Name, className=item.ClassName, attributes=item:GetAttributes()}
	end
	local props, children = {}, {}
	for _, field in game:GetService("ReflectionService"):GetPropertiesOfClass(item.ClassName) do
		local ok, v = pcall(function() return item[field.Name] end)
		if ok then props[field.Name] = v end
	end
	if op == "properties" then return props end
	for _, child in item:GetChildren() do
		table.insert(children, {name=child.Name, className=child.ClassName, path=child:GetFullName()})
	end
	local row = {name=item.Name, className=item.ClassName, path=item:GetFullName(),
		properties=props, attributes=item:GetAttributes(), children={immediateChildren=children,
			childrenCount=#children, totalDescendants=#item:GetDescendants()}}
	pcall(function() row.uniqueId = tostring(item.UniqueId) end)
	return row
end

-- Siblings can have the same name at any step of a path.
local root, parts, start = pathRoot(a.path)
local found = {root}
for i = start, #parts do
	local below = {}
	for _, parent in found do
		for _, child in parent:GetChildren() do
			if child.Name == parts[i] then table.insert(below, child) end
		end
	end
	found = below
end
assert(#found > 0, "No instance at " .. a.path)
if #found == 1 then return inspect(found[1]) end
local out = {}
for i = 1, math.min(#found, 20) do out[i] = inspect(found[i]) end
return {matches=out, count=#out, totalFound=#found}
