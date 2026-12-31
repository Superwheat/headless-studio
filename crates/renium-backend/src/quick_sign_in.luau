-- LoginPageContent #15/#20. The bridge owns verification. Never export the
-- private key, auth token, URL, or any of the service's failure payloads.
local active, imported, waiting
local function releaseImage()
	if imported then imported:Disconnect() end
	imported = nil
end

observe("quickSignIn", function(request, open)
	if active then send(active, "null", false) end
	active = nil
	releaseImage()
	if waiting then
		pcall(task.cancel, waiting)
		waiting = nil
	end
	if not open or game:GetService("StudioUserService").IsLoggedIn then return end
	if not bridge then
		cloudEvent({loginDevice = { session = request, none = true }})
		return
	end
	local images = game:GetService("StartPageService")
	local ok, copy = pcall(game.DefineFastFlag, game, "StudioLoginPageQuickSignInCodeCopiable", false)
	local revision = 0
	active = request
	waiting = coroutine.running()
	-- AwaitQuickSignInAsync yields until the engine resolves this specific code.
	while active == request do
		pcall(function() bridge:BeginLoginPageFlowAsync() end)
		if active ~= request then return end
		local created, result = pcall(function() return bridge:CreateQuickSignInAsync() end)
		if active ~= request then return end
		if not created or not result or not result.Code or result.Code == "" then break end
		revision += 1
		local uri = "login-device:" .. request .. ":" .. revision
		cloudEvent({ loginDevice = { session = request, uri = uri, code = result.Code, copy = ok and copy } })
		if result.ImagePath and result.ImagePath ~= "" then
			local source = "https://apis.roblox.com/auth-token-service" .. result.ImagePath
			imported = images.ImageImportedSignal:Connect(function(url, temporary)
				if active == request and url == source and uri == "login-device:" .. request .. ":" .. revision then
					releaseImage()
					handlers.actionIcon(0, H:JSONEncode({uri = uri, icon = temporary}), "")
				end
			end)
			pcall(function() images:generateTempUrlInContentProvider(source) end)
		end
		local completed, outcome = pcall(function()
			return bridge:AwaitQuickSignInAsync(result.Code, result.PrivateKey)
		end)
		if active ~= request then return end
		releaseImage()
		local state = completed and outcome and outcome.resultType
		if state ~= "Expired" and state ~= "Cancelled" and state ~= "Validated" then break end
		cloudEvent({loginDevice = { session = request }})
		if state == "Validated" then
			local restarted = pcall(function() bridge:RestartAutomaticLoginWithNewCookieAsync() end)
			if active ~= request then return end
			if not restarted then break end
			active, waiting = nil, nil
			return
		end
	end
	active, waiting = nil, nil
	cloudEvent({loginDevice = { session = request, failed = true }})
end)
