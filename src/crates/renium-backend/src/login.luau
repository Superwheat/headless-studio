-- The services of the standalone VM while nobody is signed in: see luau/login_page.rs.
local api = ...
local send, event = api.send, api.event
local H = game:GetService("HttpService")
local handlers = {}
local function observe(name, f)
	handlers[name] = function(request, args)
		task.spawn(function()
			f(request, H:JSONDecode(args))
			send(request, "null", false)
		end)
	end
end
local function cloudEvent(data)
	event(H:JSONEncode({ CloudEvent = H:JSONEncode(data) }))
end
function handlers.actionIcon(_, a)
	a = H:JSONDecode(a)
	local image = game:GetService("AssetService"):CreateEditableImageAsync(Content.fromUri(a.icon))
	local size = image.Size
	event(H:JSONEncode({ ActionIcon = { uri = a.uri, size = { size.X, size.Y } } }), 0,
		buffer.tostring(image:ReadPixelsBuffer(Vector2.zero, size)))
	image:Destroy()
end

-- Roblox's login page test decides whether the engine has this bridge. Without it the engine
-- asks for a login with LoginController's signals and offers no Quick Sign-In.
local ok, bridge = pcall(function() return plugin:GetPluginComponent("LoginPluginBridge") end)
bridge = ok and bridge
if bridge then
	bridge.LoginPageRequested:Connect(api.loginRequested)
	task.spawn(function()
		if bridge:HasLoginPageBeenRequestedAsync() then api.loginRequested() end
	end)
end
