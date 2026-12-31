-- Studio Settings' values: each entry's descriptor names a property of a settings() object by
-- its class. `values` reads a list of { class, property, descriptor, kind }; `set` writes one,
-- its value fifth, and reads it back.
do
	local setting = api.setting
	-- Studio's dialog reads and writes each value through its descriptor's GetSet, past what a
	-- script may touch (some need RobloxEngine) or hold (QFont, QDir); these kinds go that way.
	local NATIVE = { bool = true, int = true, float = true, double = true, string = true, Color3 = true, QFont = true, QDir = true }
	local function object(class: string): Instance
		return settings():FindFirstChildOfClass(class) or settings():GetService(class)
	end
	local function encode(v: any): any
		local t = typeof(v)
		if t == "EnumItem" then
			local items = {}
			for _, item in v.EnumType:GetEnumItems() do
				table.insert(items, item.Name)
			end
			return { enum = v.Name, items = items }
		elseif t == "NumberRange" then
			return { v.Min, v.Max }
		elseif t == "Rect" then
			return { v.Min.X, v.Min.Y, v.Max.X, v.Max.Y }
		elseif t == "boolean" or t == "number" or t == "string" then
			return v
		end
		return { text = tostring(v) }
	end
	-- The entry `p` after writing `new` when given; `getset` is the spec's GetSet offsets.
	local function access(p: { any }, getset: { number }, new: any?): any
		local ok, v = pcall(function()
			local o = object(p[1])
			if not NATIVE[p[4]] or p[2] == "DisplayLanguage" then
				if new ~= nil then
					local current = o[p[2]]
					local kind = typeof(current)
					o[p[2]] = if kind == "EnumItem" then current.EnumType[new]
						elseif kind == "NumberRange" then NumberRange.new(table.unpack(new))
						elseif kind == "Rect" then Rect.new(table.unpack(new))
						else new
				end
				if p[2] == "DisplayLanguage" then return api.localeName(o[p[2]]) end
				return encode(o[p[2]])
			end
			if type(new) == "string" and (p[4] == "float" or p[4] == "double") then
				local current = setting(o, p[3], p[4], table.unpack(getset))
				local valid, result = pcall(handlers._evaluateProperty, new, current)
				if not valid or not (math.abs(result) < math.huge) then return current end
				new = result
			end
			local args = if type(new) == "table" then new else { new }
			local a, b, c, size, strike, underline = setting(o, p[3], p[4], getset[1], getset[2], getset[3], table.unpack(args))
			if p[4] == "QFont" then
				return { text = a, family = b, style = c, size = size, strike = strike, underline = underline }
			end
			return if p[4] == "Color3" then { color = { a, b, c } } elseif p[4] == "QDir" then { text = a } else a
		end)
		return if ok then v else { error = tostring(v) }
	end
	serve("studioSettings", function(request, a)
		if a.set then
			return reply(request, { StudioSettings = { descriptor = a.set[3], set = { a.set[1], a.set[2], access(a.set, a.value, a.set[5]) } } })
		end
		local values = {}
		for i, p in a.values do
			values[i] = access(p, a.value)
		end
		reply(request, { StudioSettings = { values = values, names = a.names, locale = Studio.StudioLocaleId } })
	end)
	-- Whoever changes a setting, the dialog, a plugin or the command bar, the shell hears its name.
	-- A theme changes some sixty at once: they go together.
	if api.standalone then
		local changed = {}
		api.selectionColors()
		settings().Studio.Changed:Connect(function(name)
			if next(changed) == nil then
				task.defer(function()
					api.selectionColors()
					event(H:JSONEncode({ StudioSettings = { changed = changed } }))
					changed = {}
				end)
			end
			changed[name] = true
		end)
	end
end
