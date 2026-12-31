-- Connects what Studio's Controller Emulator offers, or plays an event of one. `b` is its component of Studio.
local controller
do
local padKeys, padWatch = {}, nil
-- What the keyboard has for a key of a pad, or one way of its stick.
local function shortcut(b, pad, key)
	local code, direction = Enum.KeyCode[key.keyCode], Vector3.new(unpack(key.direction))
	return b:GetKeyboardShortcutAsync(pad, code, direction), code, direction
end
function controller(b, a): boolean
	local id = a.id
	if a.op == "input" then
		b:SendGamepadEventAsync(id, Enum.KeyCode[a.key], Vector3.new(unpack(a.position)), Vector3.new(unpack(a.delta)))
	elseif a.op == "connect" then
		if a.old then
			if a.oldVR then b:DisconnectVRDeviceAsync(a.old) end
			b:DisconnectGamepadAsync(a.old)
		end
		b:SetGamepadEmulationEnabledAsync(id ~= nil)
		if id then
			-- The engine learns a pad's keys when it is connected for the first time, and a game
			-- reads them as it begins: the one already running gets them here.
			padWatch = padWatch or b.GamepadConnected:Connect(function(pad)
				for _, key in padKeys[pad] or {} do
					task.spawn(function()
						local keys, code, direction = shortcut(b, pad, key)
						if keys then b:UpdateKeyMappingAsync(pad, keys, code, direction) end
					end)
				end
				padKeys[pad] = {}
			end)
			padKeys[id] = padKeys[id] or a.keys
			b:ConnectGamepadAsync(id, Enum.GamepadType[a.kind])
			b:SetActiveGamepadAsync(id)
			if a.vr then
				b:ConnectVRDeviceAsync(id, Enum.VRDeviceType.OculusQuest)
				for i, part in { Enum.UserCFrame.Head, Enum.UserCFrame.LeftHand, Enum.UserCFrame.RightHand } do
					task.spawn(function() b:SetVRUserCFrameActiveAsync(part, a.vr[i]) end) -- as Studio's, all in one frame
				end
				b:SetCFrameTranslationSensitivityAsync(a.sensitivity)
			end
		end
	elseif a.op == "typed" then
		-- Of the television's remote Studio names none, though it has some.
		local left, named, found = #a.keys, false, nil
		for _, key in a.keys do
			task.spawn(function()
				local ok, keys = pcall(shortcut, b, id, key)
				if ok and keys and keys[1] then
					named = true
					found = found or table.find(keys, Enum.KeyCode[a.key])
				end
				left -= 1
			end)
		end
		while left > 0 and not found do task.wait() end
		if named and not found then
			local way = '{"controller":"none"} gives the keyboard back'
			error(`as in Studio, a simulated controller takes the keyboard, and {a.name} has no use for {a.key}; {way}`, 0)
		end
	else
		return false
	end
	return true
end
end
