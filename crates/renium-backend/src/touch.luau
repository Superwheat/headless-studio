--!optimize 2
-- UnbindAllActions in forget.rs covers the game's bindings. The client's core
-- bindings also hold their service and callbacks alive after Stop.
game.Close:Once(function()
	local actions = game:FindService("ContextActionService")
	if actions then
		for name in actions:GetAllBoundCoreActionInfo() do
			actions:UnbindCoreAction(name)
		end
	end
end)

-- MultitouchEmulator/Bin/Common/setup: forward the play client's two touch positions.
local event = ...
local step, first, reading
-- setup.updateCircles only overwrites positions supplied by the bridge.
local second = Vector2.zero
local function hide()
	if first then
		first = nil
		event()
	end
end
local function show(a, b)
	if not a then
		return hide()
	end
	if a == first and b == second then
		return
	end
	first, second = a, b
	event(a.X, a.Y, b.X, b.Y)
end
-- Without a plugin bridge, track the client's live InputObjects in contact order.
if not plugin then
	local input = game:GetService("UserInputService")
	local touches = {}
	local function refresh()
		if not touches[2] then
			return hide()
		end
		show(touches[1].Position, touches[2].Position)
	end
	input.TouchStarted:Connect(function(touch)
		table.insert(touches, touch)
		refresh()
	end)
	input.TouchMoved:Connect(refresh)
	input.TouchEnded:Connect(function(touch)
		local index = table.find(touches, touch)
		if index then
			table.remove(touches, index)
			refresh()
		end
	end)
	input.WindowFocusReleased:Connect(function()
		table.clear(touches)
		hide()
	end)
	return
end
local bridge = plugin:GetPluginComponent("StudioDeviceEmulator")
local function update()
	local owner = step
	if not owner or reading == owner then
		return
	end
	reading = owner
	local ok, points = pcall(bridge.GetTouchPositionsAsync, bridge)
	if step == owner then
		reading = nil
		if ok then
			show(points[1], points[2] or second)
		end
	end
end
local function toggle(enabled)
	if enabled and not step then
		step = game:GetService("RunService").RenderStepped:Connect(update)
		update()
	elseif not enabled and step then
		step:Disconnect()
		step, reading = nil, nil
		hide()
	end
end
local connection = bridge.MultiTouchEnabled:Connect(toggle)
plugin.Unloading:Connect(function()
	connection:Disconnect()
	toggle(false)
end)
