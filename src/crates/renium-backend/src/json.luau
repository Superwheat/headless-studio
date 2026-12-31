-- HttpService for our own messages. Studio's JSON refuses a text in which a letter is cut in two, and
-- games and plugins make such texts (`text:sub(1, i)`). What is left of the letter goes as U+FFFD.
local H
do
	local http = game:GetService("HttpService")
	local function whole(value)
		if type(value) == "table" then
			local copy = {}
			for k, v in value do
				copy[whole(k)] = whole(v)
			end
			return copy
		elseif type(value) ~= "string" or utf8.len(value) then
			return value
		end
		local parts, at = {}, 1
		repeat
			local good, bad = utf8.len(value, at)
			table.insert(parts, string.sub(value, at, if good then #value else bad - 1))
			if not good then
				table.insert(parts, "\u{FFFD}")
				at = bad + 1
			end
		until good
		return table.concat(parts)
	end
	H = setmetatable({
		whole = whole,
		JSONEncode = function(_, value)
			local ok, text = pcall(http.JSONEncode, http, value)
			return if ok then text else http:JSONEncode(whole(value))
		end,
	}, {
		__index = function(_, name)
			return function(_, ...)
				return http[name](http, ...)
			end
		end,
	})
end
