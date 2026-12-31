-- What JSON cannot hold goes as its text, also in a table: a part, inf, a byte that is no letter.
local function plain(v, seen)
	local kind = type(v)
	if kind == "table" and seen[v] ~= true then
		-- A few tables that hold one another many times can stand for trillions of copies.
		-- Each is converted once, and `size` is the least that JSONEncode will write for all its uses.
		if seen[v] then return seen[v] end
		local cycles, size, deep = seen.cycles, 1, 1
		-- An array with n entries has every key from 1 to n. A hole and a named key
		-- can cancel out in the count while JSONEncode drops the named key.
		local t, n, array = {}, 0, true
		for _ in next, v do
			n += 1
			if rawget(v, n) == nil then array = false break end
		end
		seen[v] = true
		for k, x in next, v do
			local key = if array then k else plain(tostring(k), seen)
			if not array and t[key] ~= nil then error("two table keys have the same text", 0) end
			local value = plain(x, seen)
			t[key] = value
			if type(value) == "table" then
				local of = seen[value]
				size += of.X + 1
				deep = math.max(deep, of.Y + 1)
			else
				size += if type(value) == "string" then #value + 3 else 2
			end
			if not array then size += #key + 3 end
			if size > 0x10000000 then error("it is over 256 MB", 0) end
		end
		-- The reply puts three more around it, and many programs read 127 at most.
		if deep > 124 then error("tables lie in one another more than 124 deep", 0) end
		-- A cycle is told where it comes back to a table around it, so the text of
		-- the tables in it depends on the way there.
		seen[v] = if seen.cycles == cycles then t else nil
		seen[t] = Vector3.new(size, deep, 0)
		return t
	elseif kind == "table" then
		seen.cycles = (seen.cycles or 0) + 1
	elseif kind == "nil" or kind == "boolean" or kind == "buffer" or kind == "number" and v - v == 0 then
		return v
	end
	v = tostring(v)
	if #v > 0x10000000 then error("it is over 256 MB", 0) end
	return if utf8.len(v) then v else (string.gsub(v, "[\128-\255]", function(c)
		return string.format("\\x%02X", string.byte(c))
	end))
end
