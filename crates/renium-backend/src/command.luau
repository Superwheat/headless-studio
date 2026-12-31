--!optimize 2
-- The command bar in a running test, which Studio runs in the DataModel on view: its own
-- globals without `script` or `plugin`, kept from one command to the next, and no undo history.
local api = ...
-- Studio creates this even on a Solo server that never comes into view.
local run = game:GetService("RunService")
if api.headless and run:IsServer() and not run:IsRunMode() then
	game:GetService("PluginManagementService")
end
-- Renium looks for Studio's publish service on the active test model.
if api.headless and (run:IsClient() or run:IsRunMode()) then
	game:GetService("StudioPublishService")
end
local globals = api.globals()
local env = setmetatable({}, {
	__index = function(_, name)
		if name ~= "script" and name ~= "plugin" then
			return globals[name]
		end
	end,
})

-- After what the command logged, which arrives a step later.
local function reply(request, value)
	api.send(request, H:JSONEncode(value), true)
end

return {
	run = function(request, args, code)
		local echo = H:JSONDecode(args)
		if echo then api.echo("> " .. code) end
		local f, err = api.compile(code, "=CommandBar")
		if not f then
			return reply(request, { Fault = err })
		end
		local command = if echo then setfenv(f, env) else function() f(env, api.commandResult) end
		local ok, result = api.command(coroutine.create(command))
		reply(request, if ok then "Committed" else { Fault = tostring(result) })
	end,
}
