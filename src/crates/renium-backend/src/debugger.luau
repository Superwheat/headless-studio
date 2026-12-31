--!optimize 2
-- Studio's debugger as its Debugger plugin drives it from the standalone DataModel. Each
-- document breakpoint (a MetaBreakpoint) starts enabled in every session context; a session's
-- connection reports pauses and serves frames, evaluation and stepping. Frames name their
-- scripts by GUID; CrossDMScriptChangeListener names them for the document to resolve.
local api = ...
local sessions = game:GetService("DebuggerConnectionManager")
local metaBreakpoints = game:GetService("MetaBreakpointManager")
local scripts = game:GetService("CrossDMScriptChangeListener")
local ui = game:GetService("DebuggerUIService")
local handlers = {}
local points, names, paused = {}, {}, nil
-- What else stands still: a test's server and client stop each for itself.
local others = {}

local function reply(request, value)
	api.send(request, H:JSONEncode(value), false)
end

local function serve(name, f)
	handlers[name] = function(request, args)
		task.spawn(function()
			local ok, err = pcall(function() f(request, H:JSONDecode(args)) end)
			if not ok then
				reply(request, { Fault = tostring(err) })
			end
		end)
	end
end

-- The connection answers through a callback; wait for it on the calling task.
local function call(f)
	local thread, result = coroutine.running(), nil
	f(function(response)
		result = response
		if coroutine.status(thread) == "suspended" then
			task.spawn(thread)
		end
	end)
	if result == nil then
		coroutine.yield()
	end
	return result
end

-- Studio's Breakpoints window enables a breakpoint per context; a new one has none.
local disabled, scopes = {}, {}
local function enable(point)
	local skip = disabled[point.Id]
	local scope = scopes[point.Id]
	for context = 0, 3 do
		if (not scope or scope[context + 1]) and not (skip and skip[context]) then
			point:SetChildBreakpointEnabledByScriptAndContext(point.Script, context, true)
		end
	end
end

local focused
sessions.FocusChanged:Connect(function(connection)
	focused = connection
end)

local function selectFrame(stop, index)
	local id = stop.thread.ThreadId
	stop.connection:UpdateSelectedFrame(id, index - 1)
	ui:SetCurrentThreadId(id)
	stop.frame = stop.frames[index]
end

local function selectThread(stop, thread)
	local connection = stop.connection
	stop.requested = thread
	if not thread.Populated then
		call(function(done)
			connection:Populate(thread, done)
		end)
		if paused ~= stop or stop.requested ~= thread then
			return
		end
	end
	local frames = thread:GetChildren()
	if stop.thread and #frames == 0 then
		return
	end
	-- A test process's document cannot tell names while it stands still, and finds its scripts by GUID.
	for _, frame in if stop.still then {} else frames do
		if not names[frame.Script] then
			scripts:StartWatchingScriptLine(frame.Script, connection.Id, frame.Line)
		end
	end
	-- Names arrive as events on a later step.
	for _ = 1, if stop.still then 0 else 30 do
		local missing = false
		for _, frame in frames do
			missing = missing or names[frame.Script] == nil
		end
		if not missing then
			break
		end
		task.wait()
	end
	if paused ~= stop or stop.requested ~= thread then
		return
	end
	local stack = {}
	for _, frame in frames do
		table.insert(stack, { path = names[frame.Script] or "", guid = frame.Script, name = frame.FrameName, line = frame.Line })
	end
	-- The Call Stack selects the top frame; Watch evaluates in the selected one.
	stop.thread, stop.frames = thread, frames
	if frames[1] then
		selectFrame(stop, 1)
	end
	api.post("debugStopped", H:JSONEncode({
		paused = true, threads = stop.threads, thread = thread.ThreadId, frames = stack, exception = stop.exception,
	}))
end

local function show(stop)
	paused = stop
	-- DebugConnectionListener lists all threads in connection order, loading only the current one.
	local threads = call(function(done)
		stop.connection:GetThreads(done)
	end):GetArg()
	if paused ~= stop then
		return
	end
	stop.threads = {}
	local thread = threads[1]
	for _, candidate in threads do
		table.insert(stop.threads, { id = candidate.ThreadId, name = candidate.ThreadName })
		if candidate.ThreadId == stop.id then
			thread = candidate
		end
	end
	stop.stood = thread
	if thread then
		return selectThread(stop, thread)
	end
	-- A requested pause between script steps has no thread. It pauses the document too,
	-- which resolves stops, so its state goes to the shell from here.
	api.event('{"Debug":{"paused":true,"line":0,"stack":[]}}')
	api.post("debugStopped", '{"paused":true,"frames":[]}')
end

local function forget(connection)
	for i, stop in others do
		if stop.connection == connection then
			table.remove(others, i)
			break
		end
	end
end

local function onPaused(connection, state)
	forget(connection)
	if paused and paused.connection ~= connection then
		table.insert(others, paused)
	end
	show({
		connection = connection, id = state.ThreadId, still = api.stands(true),
		exception = if state.Reason == Enum.DebuggerPauseReason.Exception then state.ExceptionText else nil,
	})
end

-- A session that ends while stopped (Stop at a breakpoint, an error or a pause) resumes as well:
-- otherwise the shell and the backend keep a stop no thread holds.
local function resumed(connection)
	forget(connection)
	if paused and paused.connection == connection then
		local stepped = paused.stepped
		api.stands(false)
		paused = nil
		-- Most steps stop again within a few frames: the windows go from one stop to the next.
		if stepped then
			task.wait(0.5)
			if paused then
				return
			end
		end
		local other = table.remove(others)
		if other then
			return show(other)
		end
		api.post("debugStopped", '{"paused":false,"frames":[]}')
	end
end

local listeners = {}
local function watch(connection)
	local pause = connection.Paused:Connect(function(state)
		onPaused(connection, state)
	end)
	local resume = connection.Resumed:Connect(function()
		resumed(connection)
	end)
	listeners[connection] = {pause, resume}
end

sessions.ConnectionStarted:Connect(function(connection)
	for _, point in points do
		if point.Enabled then
			enable(point)
		end
	end
	watch(connection)
end)
sessions.ConnectionEnded:Connect(function(connection)
	for _, listener in listeners[connection] or {} do listener:Disconnect() end
	listeners[connection] = nil
	if focused == connection then focused = nil end
	resumed(connection)
end)

-- Constants.GetIntForGST
local contexts = {
	StudioGameStateType_Edit = 0, StudioGameStateType_PlayClient = 1,
	StudioGameStateType_PlayServer = 2, StudioGameStateType_Standalone = 3,
}

-- Limit new connections, including children with different script GUIDs.
-- A changed Trigger At selection also restores newly included contexts.
local function applyContext(point, reset)
	local scope = scopes[point.Id]
	if not scope and not reset then return end
	for state, context in point:GetContextBreakpoints() do
		local gst = contexts[state]
		if gst then
			local enabled = point.Enabled and (not scope or scope[gst + 1] == true)
			for _, child in context.breakpoints do
				if (reset or not enabled) and enabled ~= child.Enabled then
					point:SetChildBreakpointEnabledByScriptAndContext(child.Script, gst, enabled)
				end
			end
		end
	end
end

local function setEnabled(point, enabled)
	disabled[point.Id] = nil
	point:SetEnabled(enabled)
	if enabled then applyContext(point) end
end

-- MetaBreakpointManagerListener and Models/MetaBreakpoint. Keep the manager's
-- id on the engine side. A script GUID and a line identify the document point.
-- The points that have the options they were inserted with.
local watched, inserted = {}, {}
local function changed(point, refresh)
	if points[point.Id] then
		local children = {}
		local guids = { [point.Script] = true }
		watched[point.Id] = guids
		for state, context in point:GetContextBreakpoints() do
			for _, child in context.breakpoints do
				guids[child.Script] = true
				if refresh ~= false then
					scripts:StartWatchingScriptLine(child.Script, context.connectionId, child.Line)
				end
				table.insert(children, {
					context = contexts[state], guid = child.Script, name = names[child.Script] or "",
					enabled = child.Enabled, valid = child.Valid,
				})
			end
		end
		api.post("breakpointInfo", H:JSONEncode({
			meta = point.Id, guid = point.Script, line = point.Line,
			name = names[point.Script], children = children, contexts = scopes[point.Id],
			enabled = point.Enabled, valid = point.Valid, logpoint = point.IsLogpoint,
			condition = point.Condition, log_message = point.LogMessage,
			continue_execution = point.ContinueExecution, remove_on_hit = point.RemoveOnHit,
			inserted = inserted[point.Id],
		}))
	end
end
scripts.GuidNameChanged:Connect(function(guid, name)
	if names[guid] == name or (name == "" and names[guid]) then return end
	names[guid] = name
	for id, guids in watched do
		if guids[guid] then
			changed(points[id], false)
		end
	end
end)
scripts.GuidLineContentsChanged:Connect(function(guid, line, source)
	-- CrossDMScriptChangeListener supplies this line, even with no editor open.
	if next(watched) then
		api.post("breakpointInfo", H:JSONEncode({ guid = guid, line = line, source = (string.gsub(source, "\r$", "")) }))
	end
end)
metaBreakpoints.MetaBreakpointAdded:Connect(function(point)
	enable(point)
	points[point.Id] = point
	api.debuggable(true)
	changed(point)
end)
metaBreakpoints.MetaBreakpointChanged:Connect(changed)
metaBreakpoints.MetaBreakpointSetChanged:Connect(function(point)
	changed(point)
	applyContext(point)
end)
metaBreakpoints.MetaBreakpointRemoved:Connect(function(point)
	points[point.Id] = nil
	api.debuggable(next(points) ~= nil)
	watched[point.Id] = nil
	inserted[point.Id] = nil
	disabled[point.Id] = nil
	scopes[point.Id] = nil
	api.post("breakpointInfo", H:JSONEncode({ meta = point.Id, guid = point.Script, line = point.Line, removed = true }))
end)

-- Watch's rows in the selected frame, and Evaluate at Cursor's. The Variables tab lists the frame's
-- locals, globals and upvalues as LoadStackFrameVariables does (Name, Scope, Value, Data Type);
-- My Watches evaluates each expression (Expression, Value, Data Type).
local truncate = game:DefineFastFlag("DebuggerWatchValueTruncation", false)
local function display(value)
	-- WatchHelperFunctions.truncateValue, before the value crosses the bridge.
	return if truncate and #value > 199996 then string.sub(value, 1, utf8.offset(value, 0, 199997) - 1) .. "..." else value
end

serve("inspect", function(request, a)
	local stop = paused
	local frame = stop and stop.frame
	local rows = {}
	-- A plain value has VariableId 0 and AddChildRowsToVars expands no empty LazyTable.
	-- Keep the engine's VariableId so expanding a node never re-evaluates an expression.
	local function add(v, name, scope)
		local cells = { name, display(v.Value), v.Type }
		if scope ~= "" then
			table.insert(cells, 2, scope)
		end
		local empty = v.Type == "LazyTable" and string.sub(v.Value, -3) == " {}"
		table.insert(rows, { id = if empty then 0 else v.VariableId, line = 0, cells = cells })
	end
	if frame and (a.kind == "Watch" or a.id ~= 0) then
		local function populate(list)
			if not list.Populated then
				call(function(done)
					stop.connection:Populate(list, done)
				end)
			end
			return paused == stop and stop.frame == frame
		end
		local function children(parent, scope)
			if not populate(parent) then return false end
			for _, v in parent:GetChildren() do
				add(v, v.Name, scope)
			end
			return true
		end
		if a.id ~= 0 then
			local v = stop.connection:GetVariableById(a.id)
			if v then
				children(v, a.query)
			end
			return reply(request, { ScriptRows = rows })
		end
		-- Populating the frame itself creates its three lists.
		if not populate(frame) then return reply(request, { ScriptRows = rows }) end
		for _, scope in { "Local", "Global", "Upvalue" } do
			if not children(frame[scope .. "s"], scope) then return reply(request, { ScriptRows = {} }) end
		end
	elseif a.id ~= 0 then
		return reply(request, { ScriptRows = rows })
	end
	for expression in string.gmatch(a.query, "[^\n]+") do
		local v
		if frame then
			local result = call(function(done)
				stop.connection:EvaluateWatch(expression, frame, done)
			end)
			if paused ~= stop or stop.frame ~= frame then
				return reply(request, { ScriptRows = {} })
			end
			if result.Status == Enum.DebuggerStatus.Success then
				v = result:GetArg()
			end
		end
		if v then
			add(v, expression, "")
		else
			table.insert(rows, { id = 0, line = 0, cells = { expression, "", "" } })
		end
	end
	reply(request, { ScriptRows = rows })
end)

-- ResumeScripts and the call stack's steps.
local STEPS = { StepOver = "Step", StepInto = "StepIn", StepOut = "StepOut" }
serve("step", function(request, a)
	if a.ids then
		for _, id in a.ids do
			if points[id] then
				if a.action == "DeleteAllBreakpoints" then
					metaBreakpoints:RemoveBreakpointById(id)
				else
					setEnabled(points[id], a.action.SetAllBreakpoints)
				end
			end
		end
	elseif type(a.action) == "table" then
		local index = a.action.SelectFrame
		local edit = a.action.SetBreakpointFlag or a.action.EditBreakpoint
		if edit then
			local point = metaBreakpoints:GetBreakpointById(edit.meta)
			local patch = edit.edit
			if point and patch == "Delete" then
				metaBreakpoints:RemoveBreakpointById(edit.meta)
			elseif point and edit.flag == "Enabled" then
				setEnabled(point, edit.value)
			elseif point and edit.flag == "ContinueExecution" then
				point:SetContinueExecution(edit.value)
			elseif point and edit.flag == "RemoveOnHit" then
				point:SetRemoveOnHit(edit.value)
			elseif point and patch and (patch.Insert or patch.Configure) then
				local settings = patch.Insert or patch.Configure
				local old, scope = scopes[point.Id], settings.contexts
				local reset = (old == nil) ~= (scope == nil)
				if old and scope then
					reset = old[1] ~= scope[1] or old[2] ~= scope[2] or old[3] ~= scope[3]
				end
				scopes[point.Id] = scope
				if point.Condition ~= settings.condition then point.Condition = settings.condition end
				if point.LogMessage ~= settings.log_message then point.LogMessage = settings.log_message end
				if point.ContinueExecution ~= settings.continue_execution then point:SetContinueExecution(settings.continue_execution) end
				if point.RemoveOnHit ~= settings.remove_on_hit then point:SetRemoveOnHit(settings.remove_on_hit) end
				if point.Enabled ~= settings.enabled then setEnabled(point, settings.enabled) end
				if reset then
					disabled[point.Id] = nil
					applyContext(point, true)
				end
				inserted[point.Id] = inserted[point.Id] or patch.Insert ~= nil
				if reset or patch.Insert then changed(point, false) end
			elseif point and patch and patch.Condition and point.Condition ~= patch.Condition then
				point.Condition = patch.Condition
			elseif point and patch and patch.LogMessage and point.LogMessage ~= patch.LogMessage then
				point.LogMessage = patch.LogMessage
			elseif point and patch and patch.OpenChild then
				-- BreakpointsTable.goToScript uses the child connection and hidden parent line.
				local target = patch.OpenChild
				for state, context in point:GetContextBreakpoints() do
					if contexts[state] == target.context then
						for _, child in context.breakpoints do
							if child.Script == target.guid then
								ui:OpenScriptAtLine(child.Script, context.connectionId, point.Line, true)
								break
							end
						end
					end
				end
			elseif point and patch and patch.Child then
				local child = patch.Child
				local scope = scopes[point.Id]
				if child.enabled and scope and child.context < 3 then
					scope[child.context + 1] = true
				end
				-- BreakpointHelperFunctions enables the parent in an edit connection.
				if child.enabled and focused and focused.Id ~= -1 and not ui:IsConnectionForPlayDataModel(focused.Id) then
					setEnabled(point, true)
				else
					point:SetChildBreakpointEnabledByScriptAndContext(child.guid, child.context, child.enabled)
					if child.guid == point.Script then
						local skip = disabled[point.Id] or {}
						skip[child.context] = not child.enabled
						disabled[point.Id] = skip
					end
				end
			end
		elseif paused and a.action.SelectThread then
			local thread = paused.connection:GetThreadById(a.action.SelectThread)
			if thread then
				selectThread(paused, thread)
			end
		elseif paused and paused.frames and paused.frames[index] then
			selectFrame(paused, index)
		end
	elseif a.action == "Resume" then
		api.stands(false)
		local stop = paused
		if stop and stop.stood then
			stop.connection:Resume(stop.stood, function() end)
		else
			ui:Resume()
		end
		-- Resumed comes only after what waited behind the stop, seconds later while a client loads.
		if stop then
			stop.stepped = nil
			resumed(stop.connection)
		end
	elseif paused and paused.thread then
		api.stands(false)
		paused.stepped = true
		call(function(done)
			paused.connection[STEPS[a.action]](paused.connection, paused.thread, done)
		end)
	end
	reply(request, "Committed")
end)
