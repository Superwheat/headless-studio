-- Plays input in the 3D view or a plugin panel, a frame apart. The Mac plugin
-- supplies a VirtualInput adapter. The engine script uses VirtualInputManager.
local send, request, events, panel, guiId, adapter, drag, notify, clock, pose, studio = ...
local U = game:GetService("UserInputService")
local run = game:GetService("RunService")
local vim = if adapter then nil else game:GetService("VirtualInputManager")
local buttons = { left = 0, right = 1, middle = 2 }
local states = { down = 0, move = 1, up = 2 }
local pad = 1
local window: any = game
-- How many fingers were lifted that the scripts have not heard of.
local lifted = 0
local hears = U.InputEnded:Connect(function(input)
	if input.UserInputType == Enum.UserInputType.Touch then
		lifted -= 1
	end
end)
-- The gamepad is there from its first event until the test ends.
local function plug()
	if not _G.ReniumGamepad then
		vim:HandleGamepadConnect(pad)
		_G.ReniumGamepad = true
		if not adapter then -- On Mac the host disconnects the controller on Stop.
			game.Close:Connect(function()
				vim:HandleGamepadDisconnect(pad)
			end)
		end
		task.wait()
	end
end
-- What Studio's Controller Emulator connects: its number and type for each, whether it is a headset with
-- its two controllers, and the keys that not all have.
local STICKS = { "Thumbstick1", "Thumbstick2", "ButtonL3", "ButtonR3" }
local FACE = { "ButtonA", "ButtonB", "ButtonX", "ButtonY", "ButtonL1", "ButtonL2", "ButtonR1", "ButtonR2", "ButtonStart" }
local CROSS = { "DPadUp", "DPadDown", "DPadLeft", "DPadRight" }
local PADS = {
	Generic = { id = 101, keys = { STICKS, FACE, CROSS, { "ButtonSelect" } } },
	PS4 = { id = 102, kind = "PS4", keys = { STICKS, FACE, CROSS, { "ButtonSelect" } } },
	PS5 = { id = 103, kind = "PS5", keys = { STICKS, FACE, CROSS, { "ButtonSelect" } } },
	XboxOne = { id = 104, kind = "XboxOne", keys = { STICKS, FACE, CROSS, { "ButtonSelect" } } },
	Quest2 = { id = 105, headset = true, keys = { STICKS, FACE } },
	Quest3 = { id = 106, headset = true, keys = { STICKS, FACE } },
	GenericHandheld = { id = 107, keys = { STICKS, FACE, CROSS, { "ButtonSelect" } } },
	TVRemote = { id = 108, keys = { CROSS, { "Return", "Escape" } } },
}
local PARTS = { Head = 0, LeftHand = 1, RightHand = 2 }
local function has(name, key)
	for _, some in PADS[name].keys do
		if table.find(some, key) then return true end
	end
	return false
end
-- They belong to Studio's own interface, in another DataModel, which is asked here and waited for.
local function ask(args)
	local job = studio(H:JSONEncode(args))
	local done, why
	repeat
		task.wait()
		done, why = studio(job)
	until done
	if why then error(why, 0) end
end
-- The keys of a controller, those of a stick once for each way.
local function keysOf(new)
	local keys = {}
	for _, some in new.keys do
		for _, key in some do
			local ways = if key:find("^Thumbstick") then { { 0, 1, 0 }, { 0, -1, 0 }, { 1, 0, 0 }, { -1, 0, 0 } } else { { 0, 0, 1 } }
			for _, way in ways do
				table.insert(keys, { keyCode = key, direction = way })
			end
		end
	end
	return keys
end
local function change(new)
	local old = PADS[_G.ReniumController]
	return { op = "connect", id = new and new.id, old = old and old.id, oldVR = old and old.headset }
end
local function connect(name)
	if _G.ReniumGamepad then
		vim:HandleGamepadDisconnect(pad)
		_G.ReniumGamepad = nil
	end
	if not _G.ReniumControllers then
		_G.ReniumControllers = true
		game.Close:Connect(function()
			if _G.ReniumController then studio(H:JSONEncode(change()), true) end
		end)
	end
	local new = PADS[name]
	local args: any = change(new)
	_G.ReniumController = if new then name else nil
	if new then
		args.kind = new.kind or "Unknown"
		args.vr = new.headset and { true, true, true }
		args.sensitivity = 5
		args.keys = keysOf(new)
	end
	ask(args)
end
local function press(key, at)
	ask({ op = "input", id = PADS[_G.ReniumController].id, key = key, position = { at.X, at.Y, at.Z }, delta = { 0, 0, 0 } })
end
local locked = false
local function releaseCursor()
	if locked and U.MouseBehavior == Enum.MouseBehavior.LockCurrentPosition then
		U.MouseBehavior = Enum.MouseBehavior.Default
	end
	locked = false
end
-- While the game or Studio holds the cursor still, the hand moves on. A finger is never held: the game's
-- camera locks the mouse for one that turns it.
local function held()
	return window == game and not _G.ReniumFinger and (U.MouseBehavior ~= Enum.MouseBehavior.Default
		or run:IsEdit() and U:IsMouseButtonPressed(Enum.UserInputType.MouseButton2))
end
-- Input counts from the corner of the whole screen, as a picture does. What scripts are told counts from
-- inside a phone's edges, that of an interface also from below the top bar.
local insets = game:GetService("GuiService")
local function pointer()
	if window ~= game then
		return window:GetRelativeMousePosition()
	end
	local safe, whole = insets:GetInsetArea(Enum.ScreenInsets.DeviceSafeInsets), insets:GetInsetArea(Enum.ScreenInsets.None)
	return U:GetMouseLocation() + safe.Min - whole.Min
end
-- VirtualInputManager moves the pointer but leaves Touch as the last input, so
-- Studio keeps the cursor hidden. VirtualInput reports a mouse move to the game.
local virtual
local function position(x, y)
	virtual = virtual or U:CreateVirtualInput()
	virtual:SendMousePosition(Vector2.new(x, y))
end
local function move(x, y)
	local from = _G.ReniumHand
	_G.ReniumHand = Vector2.new(x, y)
	if _G.ReniumDrag and drag(panel, x, y, states.move) then return end
	if held() then
		-- Studio holds the cursor during a right drag in Edit, but without a window
		-- it ignores the delta unless the lock lasts through the next frame.
		if U.MouseBehavior == Enum.MouseBehavior.Default then
			locked = true
			U.MouseBehavior = Enum.MouseBehavior.LockCurrentPosition
		end
		vim:SendMouseMoveDeltaEvent(x - from.X, y - from.Y, game)
	elseif adapter or window ~= game or run:IsEdit() or _G.ReniumFinger or not pcall(position, x, y) then
		-- VirtualInput refuses some targets, including the game's CoreGui, and moves no finger.
		vim:SendMouseMoveEvent(x, y, window)
	end
end
-- The TextBox that has the focus. The service knows none of a panel's.
local function typing()
	if window == game then
		return U:GetFocusedTextBox()
	end
	for _, box in window:GetDescendants() do
		if box:IsA("TextBox") and box:IsFocused() then
			return box
		end
	end
	return nil
end
-- The share of the free room that lies before a text.
local BEFORE = { Left = 0, Top = 0, Center = 0.5, Right = 1, Bottom = 1 }
-- Clip the rotated corners against the four edges of the view. The mean of
-- the remaining vertices is inside the button, even if only a tip sticks out.
local function rotated(at, size, angle, from, to)
	if size.X <= 0 or size.Y <= 0 then return from, from end
	local c = at + size / 2
	local r = math.rad(angle)
	local x = Vector2.new(math.cos(r), math.sin(r))
	local y = Vector2.new(-x.Y, x.X) * (size.Y / 2)
	x *= size.X / 2
	local points = { c - x - y, c + x - y, c + x + y, c - x + y }
	for i, n in { Vector2.xAxis, Vector2.yAxis, -Vector2.xAxis, -Vector2.yAxis } do
		local edge = n:Dot(if i <= 2 then from else to)
		local inside = {}
		local prev = points[#points]
		for _, p in points do
			local a, b = n:Dot(prev) - edge, n:Dot(p) - edge
			if (a > 0) ~= (b > 0) then table.insert(inside, prev:Lerp(p, a / (a - b))) end
			if b > 0 then table.insert(inside, p) end
			prev = p
		end
		if #inside == 0 then return from, from end
		points = inside
	end
	local a, b, sum = to, from, Vector2.zero
	for _, p in points do
		a, b, sum = a:Min(p), b:Max(p), sum + p
	end
	return a, b, sum / #points
end
-- What holds the interfaces over the 3D view, from the top.
local function layers()
	local player = game:GetService("Players").LocalPlayer
	return { game:GetService("CoreGui"), if player then player:FindFirstChild("PlayerGui") else game:GetService("StarterGui") }
end
-- Whoever clicked a box that something else covers learns what took the click.
local clicked
local function taker()
	if window == game and clicked then
		local at = clicked + insets:GetInsetArea(Enum.ScreenInsets.None).Min
		for _, layer in layers() do
			for _, gui in layer:GetGuiObjectsAtPosition(at.X, at.Y) do
				if gui.Active then
					return `; {gui:GetFullName()} lies on top where the click went`
				end
			end
		end
	end
	return ""
end
-- What the window shows that has a text or can be pressed, each with the middle of the part in view.
local function shown()
	local whole = if window == game then insets:GetInsetArea(Enum.ScreenInsets.None) else Rect.new(Vector2.zero, window.AbsoluteSize)
	local list = {}
	local function walk(of, from, to)
		for _, gui in of:GetChildren() do
			if gui:IsA("ScreenGui") then
				if gui.Enabled and gui.ClipToDeviceSafeArea and gui.ScreenInsets ~= Enum.ScreenInsets.None then
					local safe = insets:GetInsetArea(Enum.ScreenInsets.DeviceSafeInsets)
					walk(gui, from:Max(safe.Min - whole.Min), to:Min(safe.Max - whole.Min))
				elseif gui.Enabled then
					walk(gui, from, to)
				end
			elseif not gui:IsA("GuiObject") then
				if not gui:IsA("LayerCollector") then
					walk(gui, from, to)
				end
			elseif gui.Visible and not (gui:IsA("CanvasGroup") and gui.GroupTransparency == 1) then
				local at, size = gui.AbsolutePosition - whole.Min, gui.AbsoluteSize
				if gui:IsA("ScrollingFrame") then
					-- The bars intercept clicks even when drawn over the canvas.
					if gui.VerticalScrollBarPosition == Enum.VerticalScrollBarPosition.Left then
						at += Vector2.new(size.X - gui.AbsoluteWindowSize.X, 0)
					end
					size = gui.AbsoluteWindowSize
				end
				local a, b = from:Max(at), to:Min(at + size)
				local box = gui:IsA("TextBox")
				local text = if (box or gui:IsA("TextLabel") or gui:IsA("TextButton")) and gui.TextTransparency < 1
					then gui.ContentText
					else ""
				local written = text:find("%S")
				local show = written or box or gui:IsA("GuiButton")
				local center
				-- Studio draws a text also where its label has no height or no width.
				if
					written
					and math.min(size.X, size.Y) < 1
					and not (gui.ClipsDescendants or gui.TextScaled or gui.TextWrapped and size.X < 1)
				then
					local bounds = gui.TextBounds
					local corner = at + (size - bounds) * Vector2.new(BEFORE[gui.TextXAlignment.Name], BEFORE[gui.TextYAlignment.Name])
					a, b = from:Max(corner), to:Min(corner + bounds)
				elseif show and (a ~= at or b ~= at + size) and gui.AbsoluteRotation % 180 ~= 0 then
					a, b, center = rotated(at, size, gui.AbsoluteRotation, from, to)
				end
				if show and a.X < b.X and a.Y < b.Y then
					local middle, size = center or (a + b) / 2, b - a
					table.insert(list, {
						class = gui.ClassName,
						name = H.whole(gui.Name),
						text = H.whole(text),
						placeholder = if box and text == "" then H.whole(gui.PlaceholderText) else nil,
						at = { math.floor(middle.X), math.floor(middle.Y) },
						size = { math.round(size.X), math.round(size.Y) },
					})
				end
				if (gui.ClipsDescendants or gui:IsA("CanvasGroup")) and gui.AbsoluteRotation == 0 then
					walk(gui, a, b)
				else
					walk(gui, from, to)
				end
			end
		end
	end
	local size = whole.Max - whole.Min
	if window ~= game then
		walk(window, Vector2.zero, size)
	else
		for _, of in layers() do
			walk(of, Vector2.zero, size)
		end
	end
	return list
end
-- Where the one thing is whose text or else whose name this is.
local function place(what)
	local list = shown()
	for _, key in { "text", "placeholder", "name" } do
		local one
		for _, v in list do
			if v[key] == what then
				local off = if one then Vector2.new(v.at[1] - one.at[1], v.at[2] - one.at[2]):Abs() else nil
				if off and (off.X * 2 > one.size[1] or off.Y * 2 > one.size[2]) then
					error(`"{what}" is shown at {H:JSONEncode(one.at)} and at {H:JSONEncode(v.at)}; say which as [x, y]`, 0)
				end
				one = one or v
			end
		end
		if one then
			return one.at
		end
	end
	return nil
end
-- The same, once it has come and stands still for three frames: a panel may only just open or slide in.
local function find(what)
	local till, last, still = os.clock() + 5, nil, 0
	while true do
		local at = place(what)
		still = if at and last and at[1] == last[1] and at[2] == last[2] then still + 1 else 0
		if still == 2 or os.clock() > till then
			return at or error(`"{what}" is not shown`, 0)
		end
		last = at
		task.wait()
	end
end
-- What is wrong with an event, before any of them is played.
local function pair(v)
	return type(v) == "table" and #v == 2 and type(v[1]) == "number" and type(v[2]) == "number"
end
local function integer(v)
	return type(v) == "number" and v % 1 == 0
end
local function trigger(e)
	return e.at ~= nil and (e.key == "ButtonL2" or e.key == "ButtonR2")
end
local function pulled(v)
	return type(v) == "table" and #v == 1 and type(v[1]) == "number" and v[1] >= 0 and v[1] <= 1
end
local function numbers(v)
	if v == nil then return true end
	if type(v) ~= "table" or #v ~= 3 then return false end
	for _, n in v do
		if type(n) ~= "number" then return false end
	end
	return true
end
-- The controller that the events before this one leave connected.
local controller = _G.ReniumController
local function wrong(e)
	if type(e) ~= "table" then return "it is no object" end
	if e.controller ~= nil or e.part ~= nil then
		if panel ~= "" or run:IsEdit() or not run:IsClient() then return "only the client of a test has a controller" end
	end
	if e.controller ~= nil then
		if e.controller ~= "none" and not PADS[e.controller] then
			return "`controller` is Generic, PS4, PS5, XboxOne, Quest2, Quest3, GenericHandheld, TVRemote or none"
		end
		controller = if e.controller ~= "none" then e.controller else nil
	elseif e.part ~= nil then
		if not PARTS[e.part] then return "`part` is Head, LeftHand or RightHand" end
		if not (numbers(e.at) and numbers(e.turn)) then return "`at` and `turn` of a part are [x, y, z]" end
		if not (game:GetService("VRService").VREnabled or controller and PADS[controller].headset) then
			return "nobody wears a headset; begin with {\"controller\":\"Quest3\"}"
		end
		return nil
	elseif controller and type(e.key) == "string" and (e.key:find("^Button") or e.key:find("^DPad") or e.key:find("^Thumbstick")) and not has(controller, e.key) then
		return `{controller} has no {e.key}`
	end
	local action
	for _, k in { "key", "mouse", "touch", "wheel", "text", "wait", "look", "controller" } do
		if e[k] ~= nil then
			if action then return `put {action} and {k} in separate events` end
			action = k
		end
	end
	return if e.state ~= nil and not states[e.state] then "`state` is down, move or up"
		elseif e.instance_path and (type(e.instance_path) ~= "string" or e.at or e.by or panel ~= "") then "instance_path takes a path in the viewport instead of at or by"
		elseif trigger(e) and not pulled(e.at) then "`at` of a trigger is [a number from 0 to 1]"
		elseif e.at ~= nil and type(e.at) ~= "string" and not trigger(e) and not pair(e.at) then "`at` is [x, y] or what is written there"
		elseif e.by ~= nil and not pair(e.by) then "`by` is [x, y]"
		elseif e.at and e.by then "use either `at` or `by`"
		elseif e.wait ~= nil and (type(e.wait) ~= "number" or e.wait < 0) then "`wait` is a nonnegative number of seconds"
		elseif e.text ~= nil and type(e.text) ~= "string" then "`text` is a string"
		elseif e.touch ~= nil and not integer(e.touch) then "`touch` is an integer"
		elseif e.wheel ~= nil and not integer(e.wheel) then "`wheel` is an integer"
		elseif e.key ~= nil and (type(e.key) ~= "string" or not Enum.KeyCode:FromName(e.key)) then "`key` is a name of Enum.KeyCode, as W, Space or Return"
		elseif e.key and e.state == "move" and not e.key:find("^Thumbstick") then "a key goes down or up"
		elseif e.mouse ~= nil and not buttons[e.mouse] then "`mouse` is left, right or middle"
		elseif e.look ~= nil and (e.look ~= true or #events ~= 1) then "use `look` separately"
		elseif not action and e.state ~= "move"
		then "it has no `key`, `mouse`, `touch`, `wheel`, `text`, `wait`, `controller` or `part`"
		else nil
end
local focused, blurred
local function playAll()
	events = H:JSONDecode(events)
	if type(events) ~= "table" then
		error("`events` is a list of events", 0)
	end
	for i, e in events do
		local why = wrong(e)
		if why then
			error(`event {i}, {H:JSONEncode(e)}: {why}; none was played`, 0)
		end
	end
	if panel ~= "" then
		window = nil
		for _, gui in game:GetService("PluginGuiService"):GetChildren() do
			if gui:IsA("PluginGui") and guiId(gui) == panel then window = gui end
		end
		if not window then
			error(`the panel {panel} is not there`, 0)
		end
	end
	if adapter then vim = adapter(window) end
	-- Several heartbeats can pass without a render step. Only the latter takes queued
	-- input, and two moves or notches of the wheel in the same one count as one.
	-- What frames and waits take longer on a busy computer is not held against a finger's gesture.
	local stepped = false
	local function step()
		stepped = true
		if clock then clock(1 / 60) end
		run.PreRender:Wait()
	end
	-- The player's controls forget held keys on either focus event, even when
	-- IsKeyDown still says true. Finish the sequence so its releases still run.
	local heldKeys, interrupted = {}, nil
	local function focusChanged()
		interrupted = interrupted or next(heldKeys)
	end
	local function keyEvent(key, down)
		-- A simulated controller or headset takes the whole keyboard. A key does there what Studio
		-- gave it, and the game hears of no key.
		local name = _G.ReniumController
		local simulated = PADS[name]
		local headset = game:GetService("VRService").VREnabled or simulated and simulated.headset
		if down and simulated and not headset then
			ask({ op = "typed", id = simulated.id, name = name, key = key.Name, keys = keysOf(simulated) })
		end
		local taken = simulated or headset
		if not taken and U:IsKeyDown(key) == down then
			if not down and heldKeys[key] then interrupted = key end
			return
		end
		if not focused then
			focused = U.WindowFocused:Connect(focusChanged)
			blurred = U.WindowFocusReleased:Connect(focusChanged)
		end
		if not down then heldKeys[key] = nil end
		-- VirtualInput belongs to this DataModel. The global manager may still
		-- point at the other side of Solo. Only it can send CoreGui shortcuts.
		local sent, why
		if not adapter then
			virtual = virtual or U:CreateVirtualInput()
			sent, why = pcall(virtual.SendKey, virtual, down, key, false)
			if not sent and not string.find(why, "CoreGUI", 1, true) then error(why, 0) end
		end
		if not sent then vim:SendKeyEvent(down, key.Name, false, window) end
		if taken then
			step()
			step() -- what the controller makes of it
			return
		end
		local till = os.clock() + 1
		repeat step() until U:IsKeyDown(key) == down or os.clock() >= till
		if U:IsKeyDown(key) ~= down then
			error(`Studio did not receive {key.Name} {if down then "down" else "up"}`, 0)
		end
		if down then heldKeys[key] = true end
	end
	local finger
	for _, e in events do
		if e.instance_path then
			local target = game
			for i, name in e.instance_path:split(".") do
				if i == 1 and name == "game" then continue end
				if i == 1 and name == "LocalPlayer" then
					target = game:GetService("Players").LocalPlayer
				elseif i == 1 and name:lower() == "workspace" then
					target = workspace
				else
					target = target:FindFirstChild(name)
				end
				assert(target, "No instance at " .. e.instance_path)
			end
			local point
			if target:IsA("GuiObject") then
				point = target.AbsolutePosition + target.AbsoluteSize / 2 - insets:GetInsetArea(Enum.ScreenInsets.None).Min
			else
				local onScreen
				point, onScreen = workspace.CurrentCamera:WorldToViewportPoint(target:GetPivot().Position)
				assert(onScreen, e.instance_path .. " is outside the viewport")
			end
			e.at = {math.round(point.X), math.round(point.Y)}
		elseif type(e.at) == "string" then
			e.at = find(e.at)
		end
		if e.touch and window ~= game then
			-- Studio takes fingers in the 3D view only. Over a panel one is the left mouse button.
			if finger and finger ~= e.touch then
				error(`a panel takes one finger at a time, and {finger} is still down`, 0)
			end
			finger = if e.state == "down" or finger and e.state == "move" then e.touch else nil
			e.mouse, e.touch = "left", nil
		end
		-- Between Studio's look at its input and the step, a finger would be seen a frame late, in the
		-- middle of the wait that follows.
		if e.touch and clock and not stepped then step() end
		local controller = e.key and _G.ReniumController and has(_G.ReniumController, e.key)
		local padButton = e.key and (e.key:find("^Button") or e.key:find("^DPad"))
		local keyboard = e.key and not controller and not padButton and not e.key:find("^Thumbstick")
			and window == game and not run:IsEdit()
		if notify and not _G.ReniumDrag and (keyboard or e.mouse or e.wheel or (e.state == "move" and not e.touch and not e.key)) then
			local turning = held()
			if notify(panel, keyboard or turning or e.mouse and (not e.state or e.state == "down")) then
				step()
				-- Let WindowFocused reset the keyboard and apply the mouse lock first.
				if turning or keyboard then step() end
			end
		end
		local mouse = pointer()
		-- A finger leaves the pointer where it was.
		if not _G.ReniumHand or not (held() or _G.ReniumDrag or _G.ReniumFinger) then
			_G.ReniumHand = mouse
		end
		local by = e.by or { 0, 0 }
		local x, y = unpack(e.at or { _G.ReniumHand.X + by[1], _G.ReniumHand.Y + by[2] })
		if e.mouse or e.touch then clicked = Vector2.new(x, y) end
		local function to(state)
			if controller then
				press(e.key, if state == "down" then Vector3.zAxis else Vector3.zero)
			elseif padButton then
				plug()
				vim:HandleGamepadButtonInput(pad, e.key, if state == "down" then 1 else 0)
			elseif e.key then
				vim:SendKeyEvent(state == "down", e.key, false, window)
			elseif e.touch then
				lifted += if state == "up" then 1 else 0
				vim:SendTouchEvent(e.touch, states[state], x, y)
			elseif state == "move" then
				move(x, y)
			else
				local target = window
				if drag and e.mouse == "left" then
					if state == "down" and window ~= game then
						_G.ReniumDrag = window
						drag(panel, x, y, states.down)
					elseif state == "up" and _G.ReniumDrag then
						-- A drop goes to the target, but the release goes to the source.
						if drag(panel, x, y, states.up) then target = _G.ReniumDrag end
						_G.ReniumDrag = nil
					end
				end
				if _G.ReniumFinger and e.mouse == "left" and state == "up" then
					_G.ReniumFinger = nil
					lifted += 1
				end
				vim:SendMouseButtonEvent(x, y, buttons[e.mouse], state == "down", target, 1)
			end
		end
		-- An event that only brings its place along moves no mouse: nothing is entered or left on the way, and
		-- a part that the camera has brought under the mouse since does not hear the click.
		if (e.mouse or e.wheel) and e.state ~= "move" then
			move(x, y)
			step()
			if held() then
				x, y = mouse.X, mouse.Y
			end
		end
		if e.look then
			return shown()
		elseif e.controller then
			-- The game would not hear of the release of a key that is still held.
			for _, key in U:GetKeysPressed() do
				keyEvent(key.KeyCode, false)
			end
			connect(e.controller)
		elseif e.part then
			local part = Enum.UserCFrame[e.part]
			local service = game:GetService("VRService")
			local now = service:GetUserCFrame(part)
			local turn = if e.turn
				then CFrame.fromOrientation(math.rad(e.turn[1]), math.rad(e.turn[2]), math.rad(e.turn[3]))
				else now.Rotation
			local at = if e.at then Vector3.new(unpack(e.at)) else now.Position
			local to = turn + at
			-- The engine smooths how a hand turns: it arrives after some frames, like a real one held still.
			local till = os.clock() + 1
			while true do
				pose(PARTS[e.part], to:GetComponents())
				now = service:GetUserCFrame(part)
				if now.LookVector:Dot(to.LookVector) + now.UpVector:Dot(to.UpVector) > 1.99999 or os.clock() > till then break end
				task.wait()
			end
		elseif e.wait then
			if clock then clock(e.wait) end
			task.wait(e.wait)
		elseif e.key and e.key:find("^Thumbstick") then
			local at = e.at or { 0, 0 }
			if _G.ReniumController then
				press(e.key, Vector3.new(at[1], at[2], 0))
			else
				plug()
				vim:HandleGamepadAxisInput(pad, e.key, at[1], at[2], 0)
			end
		elseif trigger(e) then
			if _G.ReniumController then
				press(e.key, Vector3.new(0, 0, e.at[1]))
			else
				plug()
				vim:HandleGamepadAxisInput(pad, e.key, 0, 0, e.at[1])
			end
		elseif e.text then
			-- A box has the focus some frames after its click.
			local till = os.clock() + 2
			while not typing() do
				if os.clock() > till then
					error("no TextBox has the focus, so nothing takes the text" .. taker(), 0)
				end
				task.wait()
			end
			vim:SendTextInputCharacterEvent(e.text, window)
		elseif e.wheel then
			for _ = 1, math.abs(e.wheel) do
				vim:SendMouseWheelEvent(x, y, e.wheel > 0, window)
			end
		elseif e.mouse and (not e.state or e.state == "down")
			and (not adapter or window == game and e.mouse == "left" and U.TouchEnabled) then
			-- Unless set otherwise, Studio drops a press within 16 ms of the button's last.
			-- Listen on the whole window and drain the queue before replacing a missing press.
			local source = if window == game then U else window
			local function closed()
				return window ~= game and (not window.Enabled or not window.Parent)
			end
			local pressed, till = false, os.clock() + 1
			local watch = source.InputBegan:Connect(function(input)
				if input.UserInputType.Value == buttons[e.mouse] then
					pressed = true
				elseif input.UserInputType == Enum.UserInputType.Touch and e.mouse == "left" then
					-- On a simulated phone Studio makes a finger of the left button.
					pressed, _G.ReniumFinger = true, true
				end
			end)
			repeat
				to("down")
				step()
				if adapter then
					-- The Mac delivers a phone's touch after the first PreRender, even
					-- with MouseEnabled still true. VirtualInput needs no retries.
					step()
					break
				elseif not pressed then
					vim:WaitForInputEventsProcessed()
					step()
				end
			until pressed or closed() or os.clock() >= till
			watch:Disconnect()
			if e.state and (pressed or adapter) then continue end
			to("up")
			if not adapter and not pressed and not closed() then
				step()
				error(`Studio did not receive the {e.mouse} mouse press{if U.MouseEnabled then "" else ". The simulated device has no mouse, and only the left button is a finger there"}`, 0)
			end
		elseif keyboard then
			local key = Enum.KeyCode[e.key]
			if not e.state and U:IsKeyDown(key) then error(`{e.key} is already down`, 0) end
			keyEvent(key, e.state ~= "up")
			if not e.state then
				-- Some render frames have no simulation step. Give the player's
				-- controls a step to act on a tap before sending its release.
				local seen = not run:IsRunning()
				if not seen then
					local tick = run.Stepped:Once(function() seen = true end)
					local till = os.clock() + 1
					repeat task.wait() until seen or not run:IsRunning() or os.clock() >= till
					tick:Disconnect()
				end
				keyEvent(key, false)
				if not seen then error(`the simulation did not step during the {e.key} tap`, 0) end
			end
			continue
		elseif e.state then
			to(e.state)
		else
			to("down")
			step()
			to("up")
		end
		step()
		if locked and not U:IsMouseButtonPressed(Enum.UserInputType.MouseButton2) then releaseCursor() end
	end
	if interrupted then error(`Studio interrupted the {interrupted.Name} press`, 0) end
	-- A finger's last event reaches the scripts a step later than the others, or more on a busy computer.
	local till = os.clock() + 1
	while lifted > 0 and os.clock() < till do
		task.wait()
	end
	-- A panel's Activated handler can open a file dialog on the next step.
	-- Let it take the answer before the request's files expire.
	if window ~= game then step() end
	return nil
end
local function play()
	local ok, said = pcall(playAll)
	releaseCursor()
	hears:Disconnect()
	if focused then focused:Disconnect() blurred:Disconnect() end
	if clock then clock(math.huge) end
	return ok, said
end
if adapter then
	local ok, result = play()
	if not ok then error(result, 0) end
	return result
end
task.spawn(function()
	local ok, said = play()
	-- Acknowledge after the handlers' changes. Input by itself edits nothing.
	local reply = if not ok
		then { Fault = tostring(said) }
		elseif said then { CloudEvent = H:JSONEncode(said) }
		else nil
	send(request, if reply then H:JSONEncode(reply) else "null", true)
end)
