-- Local plugin in Edit and on either side of Play.
-- A request carries the previous answer and waits for the next command.
local run = game:GetService("RunService")
local test = game:GetService("StudioTestService")
while not test:GetAttribute("ReniumProcess") do test:GetAttributeChangedSignal("ReniumProcess"):Wait() end
local process = test:GetAttribute("ReniumProcess")
local edit = test.EditModeActive
local side = if edit then "edit" elseif run:IsClient() then "client" else "server"

-- A player can open the game's first store after yielding in PlayerRemoving.
-- Studio closes as soon as the last BindToClose returns. If the server
-- didn't see the stop coming, give those scripts their full time.
-- touchDate in view.mm answers these queries without yielding.
local beforeLeave
if side == "server" and not run:IsRunMode() then
	local players = game:GetService("Players")
	local left, tracked
	beforeLeave = function()
		if not left and game.GameId ~= 0 then os.date("!", 2 ^ 61 + 1024) end
	end
	local function joined(player)
		beforeLeave()
		-- A game can start long-lived tasks and teleport on its own,
		-- without another command or a Stop to refresh the snapshot.
		if process == 0 then player.OnTeleport:Connect(beforeLeave) end
	end
	players.PlayerAdded:Connect(joined)
	for _, player in players:GetPlayers() do joined(player) end
	players.PlayerRemoving:Connect(function()
		if not left then tracked = os.date("!", 2 ^ 61) end
		left = os.clock()
	end)
	game:BindToClose(function()
		if game.GameId == 0 then return end
		repeat task.wait(.05) until not left or os.clock() - left >= 29
			or tracked and os.date("!", 2 ^ 61 + 512)
	end)
end
if side == "client" then
	local players = game:GetService("Players")
	while not players.LocalPlayer do players:GetPropertyChangedSignal("LocalPlayer"):Wait() end
end
local http = game:GetService("HttpService")
-- Studio's own plugins create these. A script can then find them without GetService.
local services = {
	edit = {
		"Lighting", "DraftsService", "TestService", "AnimationFromVideoCreatorService", "GroupService", "HeightmapImporterService",
		"SerializationService", "UGCValidationService", "UserService", "VirtualInputManager", "VisualizationModeService",
	},
	client = { "AnimationFromVideoCreatorService", "InstanceFileSyncService", "UniqueIdLookupService", "VirtualInputManager" },
	server = { "InstanceFileSyncService", "UniqueIdLookupService", "UserService" },
}
for _, names in {
	services[side],
	{ "EncodingService", "InstanceExtensionsService", "PluginManagementService", "ReflectionService", "RemoteCommandService" },
} do
	for _, name in names do
		game:GetService(name)
	end
end
local news, flush = {}
local offline = "Rodium could not reach its local process"

local prefix = if edit then "edit_" elseif side == "client" then "play_" else "pserv_"
-- The common input script handles hit testing, panel coordinates and timing.
-- Studio provides VirtualInput to plugins in the actual target DataModel.
local nativeInput, viewportInput
local function virtualInput(window)
	-- A new VirtualInput releases the fingers still down from the previous request.
	if window == game and viewportInput then return viewportInput end
	local u = game:GetService("UserInputService")
	local v = if window == game then u:CreateVirtualInput() else u:CreateVirtualInput(window)
	local buttons = { Enum.UserInputType.MouseButton1, Enum.UserInputType.MouseButton2, Enum.UserInputType.MouseButton3 }
	local states = { Enum.UserInputState.Begin, Enum.UserInputState.Change, Enum.UserInputState.End }
	local function pad(_, _, key, x, y)
		nativeInput({ panel = if window == game then nil else prefix .. window.Title, gamepad = key, x = x, y = y })
	end
	local function send(event, method, ...)
		local ok, err = pcall(method, v, ...)
		if ok then return end
		-- The active viewport handles CoreGui input, including plugin overlays
		-- on the server and the player's backpack shortcuts and chat box.
		if window ~= game or not string.find(err, "CoreGUI", 1, true) then error(err, 0) end
		event.viewport = true
		if event.mouse then
			local held = 0
			for i, button in buttons do
				if u:IsMouseButtonPressed(button) then held += 2 ^ (i - 1) end
			end
			event.held = held
		end
		nativeInput(event)
	end
	local input = {
		HandleGamepadConnect = function()
			-- A new test client can announce itself before its controller
			-- listener is ready. Don't lose the first press in that gap.
			for _ = 1, 3 do
				pad(nil, nil, "")
				if side ~= "client" then return end
				local till = os.clock() + .25
				repeat
					task.wait()
					if u.GamepadEnabled then return end
				until os.clock() >= till
			end
			error("Studio did not connect the gamepad", 0)
		end,
		HandleGamepadDisconnect = function() nativeInput({ gamepad = false }) end,
		HandleGamepadButtonInput = pad,
		HandleGamepadAxisInput = function(_, _, key, x, y, z) pad(nil, nil, key, x + z, y) end,
		SendMouseMoveEvent = function(_, x, y)
			send({ mouse = 0, x = x, y = y }, v.SendMousePosition, Vector2.new(x, y))
		end,
		SendMouseMoveDeltaEvent = function(_, x, y)
			local by = Vector2.new(x, y)
			local ok, err = pcall(v.SendMouseDelta, v, by)
			if not ok and window == game and side ~= "server" and string.find(err, "not locked", 1, true) then
				-- The game can hold the cursor only in the focused viewport. A
				-- plugin that opened a panel has the focus.
				nativeInput({ viewport = true, focus = true })
				local till = os.clock() + .5
				repeat
					task.wait()
					ok, err = pcall(v.SendMouseDelta, v, by)
				until ok or os.clock() >= till
			end
			if not ok then error(err, 0) end
		end,
		SendMouseButtonEvent = function(_, x, y, b, down)
			send({ mouse = 2 ^ b, x = x, y = y, down = down }, v.SendMouseButton, Vector2.new(x, y), buttons[b + 1], down, 1)
		end,
		SendMouseWheelEvent = function(_, x, y, up)
			v:SendPointerAction(Vector2.new(x, y), { Wheel = if up then 1 else -1 })
		end,
		SendTouchEvent = function(_, finger, state, x, y)
			v:SendTouch(finger, states[state + 1], Vector2.new(x, y))
		end,
		SendKeyEvent = function(_, down, key)
			send({ key = key, down = down }, v.SendKey, down, Enum.KeyCode[key], false)
		end,
		SendTextInputCharacterEvent = function(_, text) send({ text = text }, v.SendTextInput, text) end,
	}
	if window == game then viewportInput = input end
	return input
end

-- The window that the mouse is in, and a plugin's drag between two of them.
local panelId
local function windowTitle(id)
	for _, gui in game:GetService("PluginGuiService"):GetChildren() do
		if gui:IsA("PluginGui") and (if id == "" then gui.Enabled else panelId(gui) == id) then return prefix .. gui.Title end
	end
	return nil
end
local function enter(panel, click)
	local title = windowTitle(panel)
	-- Without an open panel it never leaves the game.
	return title ~= nil and nativeInput({ viewport = true, enter = true, click = click, panel = if panel ~= "" then title else nil }).changed
end
local function drag(panel, x, y, state)
	local title = if panel ~= "" then windowTitle(panel) else nil
	return nativeInput({ viewport = true, drag = state, panel = title, x = x, y = y }).dragging
end

-- The library in Studio reads from this date how long a finger's next frame or wait may take.
local function touchClock(seconds)
	os.date("!", 2 ^ 60 + if seconds == math.huge then 0 else 256 * (1 + math.round(seconds * 1e6)))
end

-- Moves the head or a hand of a simulated headset. The library in Studio tells it by its long axes.
local function pose(part, x, y, z, ...)
	local turn = { ... }
	for i, n in turn do turn[i] = n * 2 ^ 60 end
	game:GetService("VRService"):RequestNavigation(CFrame.new(x, y, z, unpack(turn)), part)
end

function panelId(gui)
	return prefix .. gui:GetDebugId()
end

-- Studio's window for assets on Roblox, with the same code as on Windows. What
-- it hears and calls is for Studio's own plugins. The adapter in Studio gives
-- the thread that shows it our token their rights, and it hands them on to the
-- threads it starts.
local told = Instance.new("BindableEvent")
told.Event:Connect(function()
	if flush then task.delay(.05, flush) end
end)
local assets = coroutine.create(function()
	local studio = game:GetService("StudioService")
	pcall(debug.dumpcodesize, token)
	-- The adapter may not know this Studio.
	if not pcall(function() return studio.OnImportFromRoblox end) then return end
	local function tell(what, value)
		table.insert(news, { [what] = value })
		told:Fire() -- With those rights a test's server may only use the web if the game may.
	end
	local answer
	local function close() answer(function() end, { op = "close", id = 0 }) end
	registerAssetConfig(function(_, serve) answer = serve end, nil, function(back, _, _, text)
		back(string.split(text, "\n")[1])
	end, function(text)
		local job = http:JSONDecode(http:JSONDecode(text).AssetConfig)
		tell("asked", job)
		-- plugins.rs says why avatar items stay here.
		if job.flow ~= "Pick" and not table.find({ "Model", "Animation", "Plugin" }, job.kind) then close() end
	end, studio, http, nil, nil, function() end)
	-- Studio's dialogs, such as the one for a plugin that wants files of the computer.
	-- Studio shows them in a plugin of its own that headless leaves out. All sides in
	-- one process hear of them.
	local ok, bridge = pcall(plugin.GetPluginComponent, plugin, "DialogManagerUIBridge")
	local state
	local last = 0
	local answered = {}
	local function choose(dialog, button)
		-- Studio on the Mac takes no answer that leaves the second one out.
		local answer = { SelectedButtonUri = button.Uri, WasSuppressionRequested = false }
		bridge:UserInteractedAsync(dialog.Uri, answer, dialog.DataModelId)
	end
	local function look()
		last += 1
		local now = last
		local new = bridge:GetStateAsync()
		if now ~= last then return end
		state = new
		for _, dialog in state.VisibleCustomDialogs do dialog.CustomRevision = now end
		tell("dialogs", state)
		if not edit and process == 0 then return end
		-- Studio's work stands still behind a dialog, also one that only tells something.
		for _, dialog in state.VisibleDialogs do
			local props = dialog.Properties
			local button = props.PrimaryButton
			if not button or props.SecondaryButton or props.TertiaryButton then continue end
			local name = H:JSONEncode({ dialog.Uri, dialog.DataModelId })
			if answered[name] then continue end
			answered[name] = true
			tell("dialog", (if props.Title then props.Title .. ": " else "") .. (props.Description or ""))
			task.spawn(function()
				choose(dialog, button)
				-- It has gone, which no event says. The next one can be the same.
				answered[name] = nil
			end)
		end
	end
	if ok then
		bridge.ShowDialog:Connect(look)
		bridge.ShowCustomDialog:Connect(look)
		bridge.DestroyDialog:Connect(look)
	end
	if edit then
		local function list()
			local stored = http:JSONDecode(studio.InstalledPluginData)
			tell("stored", stored)
		end
		studio:GetPropertyChangedSignal("InstalledPluginData"):Connect(list)
		list()
	end
	-- As in Studio's settings window, keep existing values inside Studio.
	local function localSecrets(op)
		local raw = studio.Secrets
		local store = if raw == "" then {} else http:JSONDecode(raw)
		if op ~= "StudioSecretsRead" then
			local write = op.StudioSecretsWrite
			for _, name in write.removed do
				assert(store[name])
				store[name] = nil
			end
			local saved = {}
			for _, row in write.rows do
				local old = row.original and assert(store[row.original])
				saved[row.name] = { row.replacement or old[1], row.domain }
				if row.original then store[row.original] = nil end
			end
			assert(not next(store)) -- Another session added a secret after the read.
			studio.Secrets = http:JSONEncode(saved)
			store = saved
		end
		local names = {}
		for name, pair in store do table.insert(names, { name, pair[2] }) end
		table.sort(names, function(a, b) return a[1] < b[1] end)
		return names
	end
	local devices
	while true do
		local job, caller = coroutine.yield()
		if job.studioTool then
			local work = job.studioTool
			task.spawn(function() job.ok, job.result = pcall(studioTool, work.name, work.args) end)
			continue
		end
		if job.manage then
			task.spawn(function() job.ok, job.result = pcall(managePlugin, job.manage) end)
			continue
		end
		if job.secrets then
			job.ok, job.result = pcall(localSecrets, job.secrets)
			if not job.ok then job.result = "Studio could not read or update the local secrets" end
			continue
		end
		if caller then
			-- A plugin can fill HttpService's queue. Leave all its slots to plugins
			-- and use Studio's own queue for the round trips to our local process.
			local ok = pcall(function()
				http:RequestInternal(job):Start(function(good, response)
					task.defer(caller, good, response)
				end)
			end)
			if not ok then task.defer(caller, false) end
			continue
		end
		if job.controller then
			task.spawn(function()
				local ok, why = pcall(function()
					devices = devices or plugin:GetPluginComponent("StudioDeviceEmulator")
					controller(devices, job.controller)
				end)
				job.done, job.why = true, if ok then nil else why
			end)
			continue
		end
		if job.button then
			for _, dialog in state.VisibleDialogs do
				local button = dialog.Properties[job.button]
				if dialog.Uri.ItemId == job.uri.ItemId and dialog.DataModelId == job.dmId and button then
					task.spawn(choose, dialog, button)
				end
			end
			continue
		end
		if job.custom then
			for _, dialog in state.VisibleCustomDialogs do
				if dialog.CustomRevision == job.custom and dialog.Uri.ItemId == job.uri.ItemId then
					task.spawn(function()
						bridge:ResolveCustomDialogAsync(dialog.Uri, job.selected, dialog.DataModelId)
					end)
				end
			end
			continue
		end
		task.spawn(answer, function(text)
			if job.op ~= "submit" then return end
			local result = http:JSONDecode(text)
			result.request = job.request
			tell("uploaded", result)
			close() -- so that a plugin can ask for the next one
		end, job)
	end
end)
task.spawn(assets)

-- Gives Studio's Controller Emulator a job, or tells whether one is done and what went wrong.
local function devices(job)
	if type(job) ~= "string" then return job.done, job.why end
	local new = { controller = http:JSONDecode(job) }
	task.spawn(assets, new)
	return new
end

-- Studio takes the command bar from Edit as a test starts, and drops what was just entered there.
local waiting
local started = "the test started before the code ran"
local function hasCommandBar()
	for _, doc in game:GetService("ScriptEditorService"):GetScriptDocuments() do
		if doc:IsCommandBar() then return true end
	end
	return false
end

-- Take the result after Studio and the other plugins, at the caret of the active editor.
local function complete(timeout)
	local service, script = game:GetService("ScriptEditorService"), game:GetService("StudioService").ActiveScript
	local document = script and service:FindScriptDocument(script)
	if not document then error("Open a script in Edit before asking for completions", 0) end
	local line, column = document:GetSelectionStart()
	local name, items = http:GenerateGUID(false), nil
	service:RegisterAutocompleteCallback(name, 2147483647, function(q, r)
		if q.textDocument.script == script and q.position.line == line and q.position.character == column then
			items = r.items
		end
		return r
	end)
	local deadline = os.clock() + timeout
	local ok, why = pcall(nativeInput, { complete = true })
	while ok and not items and os.clock() < deadline do task.wait() end
	service:DeregisterAutocompleteCallback(name)
	if not ok then error(why, 0) end
	if not items then error("timed out", 0) end

	local kinds = {
		[2] = "Method", [3] = "Function", [4] = "Function", [5] = "Property", [10] = "Property",
		[7] = "Class", [8] = "Class", [22] = "Class", [13] = "Enum", [20] = "Enum",
		[14] = "Keyword", [15] = "Snippet", [23] = "Event",
	}
	local function range(r)
		return { r.start.line, r.start.character, r["end"].line, r["end"].character }
	end
	local result = table.create(#items)
	for i, item in items do
		local edit = item.textEdit
		result[i] = {
			label = item.label, kind = kinds[item.kind and item.kind.Value] or "Variable",
			detail = (item.detail or ""):gsub("%*error%-type%*", "any"),
			textEdit = edit and {
				newText = edit.newText, insert = range(edit.insert or edit.replace), replace = range(edit.replace or edit.insert),
			},
		}
	end
	return H:JSONEncode({ items = result })
end

-- Compile without executing. Give Play the next step if it starts while we work.
local function prepare(runOnly)
	local start = os.clock()
	local step = start
	for _, s in game:QueryDescendants("LuaSourceContainer") do
		if not test.EditModeActive or os.clock() - start > 10 then break end
		if s:IsA("CoreScript") or (runOnly and s:IsA("LocalScript")) then continue end
		local source = s.Source
		if #source >= 4096 and #source < 1048576 and not pcall(loadstring, source) then break end
		if os.clock() - step > 0.005 then
			task.wait()
			step = os.clock()
		end
	end
end

local waitForSlider, lastReply
local function command(c)
	if c.bar then
		if waitForSlider then waitForSlider() end
		if edit and not test.EditModeActive then error(started, 0) end
		-- The host enters the source directly in Studio. An event in this model
		-- identifies the intended side and receives only the completed result.
		local reply = Instance.new("BindableEvent")
		reply.Name = "ReniumCommand" .. c.id
		reply.Archivable = false
		reply.Parent = test
		waiting = reply
		-- With deferred events the answer can be on its way when this thread goes
		-- on, too late for an Event:Wait() to get it.
		local result, asleep
		reply.Event:Once(function(...)
			result = table.pack(...)
			-- LeaveTest can unload a player while we still wait for the
			-- command bar's acknowledgement or for prints. Keep its answer.
			if side == "client" and process ~= 0 then
				lastReply = if result[1] then { id = c.id, values = result[2] }
					else { id = c.id, error = plain(result[2], {}) }
			end
			if asleep then task.spawn(asleep) end
		end)
		local switch = c.solo and not hasCommandBar()
		local deadline = os.clock() + c.bar
		local ok, err = pcall(function()
			while nativeInput({ ready = c.id, switch = switch }).waiting do task.wait() end
		end)
		-- Studio can run the code even if the acknowledgement is lost.
		-- Its result arrives here independently.
		if (ok or err == offline) and not result then
			local timer = task.delay(c.bar, function() reply:Fire(false, "timed out") end)
			asleep = coroutine.running()
			coroutine.yield()
			if coroutine.status(timer) == "suspended" then task.cancel(timer) end
		end
		waiting = nil
		reply:Destroy()
		if not result then error(err, 0) end
		-- Studio passes prints on in this step or the next one. In Solo the
		-- new side can run a command before Studio moves the bar's document.
		-- A second command would see no document yet and toggle back to the
		-- wrong side.
		task.wait()
		repeat task.wait() until not switch or hasCommandBar() or os.clock() >= deadline
		-- A command can start long-lived scripts after the players join.
		if beforeLeave then beforeLeave() end
		if not result[1] then error(result[2], 0) end
		return result[2]
	elseif c.prepare ~= nil then
		task.defer(prepare, c.prepare)
		return "{}"
	elseif c.complete then
		return complete(c.complete)
	elseif c.preload then
		local p, start = game:GetService("ContentProvider"), os.clock()
		repeat task.wait() until p.RequestQueueSize == 0 or os.clock() - start >= c.preload
		return if p.RequestQueueSize == 0 then "[true]" else "[false]"
	elseif c.settle then
		task.wait()
		task.wait()
		return "[]"
	elseif c.input or c.activate then
		-- Solo draws just one model and connects the viewport's input to it.
		if c.activate and not hasCommandBar() then
			local deadline = os.clock() + c.activate
			-- At the start of Solo both sides can answer before Studio enables the switch.
			while os.clock() < deadline and nativeInput({ activate = true }).waiting do task.wait() end
			repeat task.wait() until hasCommandBar() or os.clock() >= deadline
			if os.clock() >= deadline then error("timed out", 0) end
		end
		local shown = c.input and playInput(nil, nil, c.input, c.panel or "", panelId, virtualInput, drag, enter, touchClock, pose, devices)
		return if shown then H:JSONEncode(shown) else "[]"
	elseif c.count then
		return "[" .. game:GetService("Stats").InstanceCount .. "]"
	elseif c.panels then
		local panels = {}
		for _, gui in game:GetService("PluginGuiService"):GetChildren() do
			if gui:IsA("PluginGui") then
				local id = panelId(gui)
				if id == c.toggle then gui.Enabled = c.open end
				table.insert(panels, { id = id, title = gui.Title, open = gui.Enabled })
			end
		end
		return H:JSONEncode(panels)
	elseif c.manage or c.secrets or c.studioTool then
		assert(coroutine.status(assets) == "suspended", "Studio's own rights are unavailable")
		task.spawn(assets, c)
		while c.ok == nil do task.wait() end
		if not c.ok then error(c.result, 0) end
		return H:JSONEncode(c.result)
	elseif c.cloud then
		-- The same thread asks Roblox as the user.
		assert(coroutine.status(assets) == "suspended", "Studio's request thread is unavailable")
		task.spawn(assets, c.cloud, coroutine.running())
		local ok, response = coroutine.yield()
		if not ok then error("no answer from Roblox", 0) end
		return H:JSONEncode({ status = response.StatusCode, body = response.Body })
	elseif c.session then
		local owner = if game.CreatorType == Enum.CreatorType.User then game.CreatorId else 0
		return H:JSONEncode({ game.PlaceVersion, owner, game:GetService("StudioService"):GetUserId() })
	elseif c.asset then
		task.spawn(assets, c.asset)
		return "[]"
	elseif c.clients then
		test:ExecuteMultiplayerTestAsync(c.clients, {})
	end
end

-- A message that breaks off goes out again as it was. By its number the host knows it, and
-- repeats the reply that was lost instead of acting twice.
local letters, sent = http:GenerateGUID(false), 0
local function post(body)
	sent += 1
	local message = {
		Url = url, Method = "POST",
		Headers = { ["Content-Type"] = "application/json", ["X-Renium"] = token, ["X-Message"] = letters .. sent },
		Body = body,
	}
	for _, pause in { 0, 0.1, 0.2, 0.4, 0.8, 1.6, 3.2 } do
		if pause > 0 then task.wait(pause) end
		local ok, response
		if coroutine.status(assets) == "suspended" then
			task.spawn(assets, message, coroutine.running())
			ok, response = coroutine.yield()
		else
			ok, response = pcall(http.RequestAsync, http, message)
		end
		if ok and response.StatusCode == 200 then
			-- A retired test's last poll has no further command to forward.
			return if response.Body ~= "null" then response.Body else nil
		end
		local why = if type(response) == "table" then response.HttpError or response.StatusCode else response
		message.Headers["X-Again"] = string.sub(string.gsub(tostring(why), "%c", " "), 1, 100)
	end
	-- The client is waiting on its own event for a native reply.
	local lost = http:JSONDecode(body)
	if lost.pid ~= nil and not lost.side then return H:JSONEncode({ native = true, error = offline }) end
	warn(offline)
	return
end

-- What goes along with every message to the host.
local function encode(answer)
	answer.side = side
	if process ~= 0 then
		answer.pid = process
		if side == "client" then answer.side ..= -game.Players.LocalPlayer.UserId end
	end
	answer.news, news = news, {}
	-- A test can start before Studio runs a command meant for Edit. The command
	-- bar belongs to the test then, and the command leaves its number here.
	answer.stray = test:GetAttribute("ReniumStray")
	if answer.stray then test:SetAttribute("ReniumStray", nil) end
	answer.testing = edit and not test.EditModeActive or nil
	if edit then answer.runs = run.RunState ~= Enum.RunState.Stopped end
	return H:JSONEncode(answer)
end

local function respond(c)
	-- Anything that looks up NetworkClient makes it, only Team Create connects it.
	local team = edit and not run:IsServer() and #game:GetService("NetworkClient"):GetChildren() > 0
	local answer = { engine = version(), team = team, placeId = game.PlaceId }
	answer.user = if edit then game:GetService("StudioService"):GetUserId() else nil
	answer.clients = if process ~= 0 then test:GetAttribute("ReniumClients") else nil
	answer.run = side == "server" and run:IsRunMode() or nil
	answer.apart = c.clients and true or nil -- another request waits for commands meanwhile
	if c.id then
		local success, value = xpcall(command, function(message)
			message = tostring(message)
			-- With a line of this script it is a fault here. The rest is meant for the caller.
			return if string.find(message, "ReniumHeadless", 1, true) then debug.traceback(message, 2) else message
		end, c)
		lastReply = nil
		answer.id = c.id
		if success then answer.values = value else answer.error = plain(value, {}) end
	end
	return encode(answer)
end

-- Wait for Studio's local event before sending the next input in a mixed sequence.
local client, received
nativeInput = function(event)
	event.pid = process
	local body = H:JSONEncode(event)
	local reply
	if client then
		received = received or Instance.new("BindableEvent")
		client:SendMessage(body)
		reply = received.Event:Wait()
	else
		reply = http:JSONDecode(assert(post(body)))
	end
	if reply.error then error(reply.error, 0) end
	return reply
end

-- Clients have no HTTP access. Use Studio's private channel between the
-- instances of this plugin, leaving the game's replication tree alone.
-- Leave first use of the service in Edit to the place's plugins until Play.
local connections = if edit then nil else game:GetService("PluginConnectionService")
local solo, soloLevel
local function relayClients()
	if connections then return end
	connections = game:GetService("PluginConnectionService")
	-- A poll per player fills Edit's HTTP pool and queues even the messages
	-- that would release a poll. Route commands over one shared request.
	local players, listening = {}, false
	local function listen()
		while next(players) do
			local reply = post('{"side":"players"}')
			if not reply then break end
			local target = players[http:JSONDecode(reply).player]
			if target and target.Connected then target:SendMessage(reply) end
		end
		listening = false
	end
	connections.Connected:Connect(function(conn)
		if conn.Type ~= Enum.PluginConnectionTargetType.Test then return end
		local pid
		local bound = conn:BindToMessage(function(message)
			if not pid then
				pid = http:JSONDecode(message).pid or 0
				if pid == 0 then
					solo = conn
					local level = soloLevel()
					if level ~= 0 then conn:SendMessage(H:JSONEncode({soloLevel = level})) end
				else
					players[pid] = conn
				end
			end
			if pid ~= 0 and not listening then
				listening = true
				task.defer(listen)
			end
			local reply = post(message)
			-- Renew an idle Solo poll here. Round-tripping through a stuck
			-- player's scheduler can delay a Stop by another script timeout.
			while pid == 0 and reply == "{}" and conn.Connected do
				reply = post('{"renew":true,"side":"client"}')
			end
			if reply and conn.Connected then conn:SendMessage(reply) end
		end)
		-- The function and the connection hold each other, also after the test.
		conn:GetPropertyChangedSignal("Connected"):Once(function()
			bound:Disconnect()
			if solo == conn then solo = nil end
			if players[pid] == conn then players[pid] = nil end
		end)
	end)
end
-- A side can spend the entire wait listening for a command. Send news
-- that didn't leave with a reply without disturbing its pending request.
flush = function(answer)
	if not answer and #news == 0 and not test:GetAttribute("ReniumStray") then return end
	-- What a client says before it is connected goes along with its first request.
	if side == "client" and not (client and client.Connected) then return end
	local body = encode(answer or { flush = true })
	if side == "client" then client:SendMessage(body) else post(body) end
end
if not edit then
	if side == "server" and process == 0 then
		-- On Stop or teleport let the host release this place's polls while
		-- the plugin can still receive their replies. Unloading is too late.
		game:BindToClose(function() flush({ flush = true, leaves = true }) end)
	end
	plugin.Unloading:Connect(function() flush(lastReply) end)
	test:GetAttributeChangedSignal("ReniumStray"):Connect(flush)
end
if side == "client" then
	local editType = Enum.PluginConnectionTargetType.Edit
	local conn = connections:GetPluginConnectionsOfType(editType)[1]
	while not conn or conn.Type ~= editType do conn = connections.Connected:Wait() end
	client = conn
	-- A Heartbeat callback that never yields can take the full script time
	-- on every step of shutdown. Only shorten a stuck Solo client's next
	-- steps, once Stop is requested. Server close handlers keep their time.
	local stopping, expired, watch
	local function limit()
		if stopping and expired then
			watch:Disconnect()
			game:GetService("ScriptContext"):SetTimeout(0.05)
		end
	end
	if process == 0 then
		-- Studio can prefix a timeout with the script's name and line number.
		local timeout = "Script timeout: exhausted allowed execution time"
		watch = game:GetService("LogService").MessageOut:Connect(function(message, kind)
			if kind == Enum.MessageType.MessageError and (message == timeout or message:match(":%d+: " .. timeout .. "$")) then
				expired = true
				run.Heartbeat:Once(function() expired = false end)
				limit()
			end
		end)
	end
	conn:BindToMessage(function(message)
		local c = http:JSONDecode(message)
		if c.soloLevel then return playQuality(c.soloLevel, true) end
		if c.stopping then
			stopping = true
			limit()
			return
		end
		if c.native then received:Fire(c) else conn:SendMessage(respond(c)) end
	end)
	conn:SendMessage(respond({}))
	return
elseif edit then
	local restoreQuality
	restoreQuality, waitForSlider, soloLevel = watchQuality("mac")
	run:GetPropertyChangedSignal("RunState"):Connect(function() post(encode({ flush = true })) end)
	-- Another plugin (including rbx) can start Play without a host request.
	test:GetPropertyChangedSignal("EditModeActive"):Connect(function()
		if not test.EditModeActive then
			relayClients()
			if waiting and not waiting:GetAttribute("Begun") then
				waiting.Parent = nil -- the code can't find it now, and doesn't run later either
				waiting:Fire(false, started)
			end
			return
		end
		restoreQuality()
		local reply = post('{"ended":true}')
		local stray = reply and http:JSONDecode(reply).stray
		-- The test took this command, so nothing else here will answer it.
		if waiting and stray and waiting.Name == "ReniumCommand" .. stray then waiting:Fire(false, "") end
	end)
end

-- Stop and Close must get through even while a timed-out script is
-- yielding inside respond, possibly waiting for an event that never fires.
task.defer(function()
	local channel = if edit then '{"side":"close"}' else '{"side":"stop"}'
	while true do
		local reply = post(channel)
		if not reply then return end
		local c = http:JSONDecode(reply)
		if c.close then
			test:SetAttribute("ReniumClosed", true)
			return
		elseif c.stop then
			-- EndTest needs a value. The adapter takes this one out again: Studio's Stop gives none.
			test:EndTest("ReniumStop")
			return
		elseif c.stopping and solo and solo.Connected then
			solo:SendMessage(reply)
		end
	end
end)

-- The first server poll tells the host that Play is ready. Keep the
-- independent Stop channel above available while Studio starts physics.
if side == "server" then
	if process ~= 0 then
		local players = game:GetService("Players")
		local function counted(player)
			if player.UserId < 0 then post(H:JSONEncode({ counted = -player.UserId, pid = process })) end
		end
		players.PlayerAdded:Connect(counted)
		for _, player in players:GetPlayers() do task.defer(counted, player) end
	end
	while not run:IsRunning() do task.wait() end
end
local body = respond({})
local dressing = {} -- the characters that get their looks just now
while true do
	local reply = post(body)
	if not reply then return end
	local c = http:JSONDecode(reply)
	if edit and not c.id and not test.EditModeActive then
		test:GetPropertyChangedSignal("EditModeActive"):Wait()
	end
	if c.relay then relayClients() end
	for _, user in c.looks or {} do giveLooks(user, dressing) end
	if c.clients then
		-- The edited place remains available while its children run.
		relayClients()
		task.defer(function() post(respond(c)) end)
		body = respond({})
	else
		body = respond(c)
	end
end
