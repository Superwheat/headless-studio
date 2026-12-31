-- ModerationDialog/MainPlugin. The standalone controller owns the restriction
-- and all actions. Only export the fields used by the visible dialog.
if api.standalone then
	task.spawn(function()
		local enabled, show = pcall(game.GetEngineFeature, game, "ModerationDialogEnabled")
		if not enabled or not show then return end
		local controller = plugin:GetPluginComponent("ModerationController")
		local v2 = game:GetEngineFeature("StudioUserModerationV2Migration")
		local token, active, evidenceUrl, imported = 0, nil, nil, nil
		local function releaseImage()
			if imported then imported:Disconnect() end
			imported, evidenceUrl = nil, nil
		end
		plugin.Unloading:Connect(releaseImage)
		-- Reason imports through StartPageService in the standalone DataModel.
		-- Keep the source URL there. Only the dialog's cache key crosses the pipe.
		serve("moderationEvidence", function(request, args)
			if active and args.token == token and evidenceUrl and evidenceUrl ~= "" then
				local manager = game:GetService("StartPageService")
				if imported then imported:Disconnect() end
				local hook
				hook = manager.ImageImportedSignal:Connect(function(url, temporary)
					if imported ~= hook or url ~= evidenceUrl then return end
					hook:Disconnect()
					imported = nil
					handlers.actionIcon(0, H:JSONEncode({uri = args.uri, icon = temporary}), "")
				end)
				imported = hook
				local ok = pcall(function() manager:generateTempUrlInContentProvider(evidenceUrl) end)
				if not ok and imported == hook then releaseImage() end
			end
			send(request, "null", false)
		end)
		local function flag(key)
			pcall(game.DefineFastFlag, game, key, false)
			local ok, value = pcall(game.GetFastFlag, game, key)
			return ok and value
		end
		local function date(iso)
			local t = iso and DateTime.fromIsoDate(iso)
			return t and t:FormatLocalTime("lll", Studio.StudioLocaleId), t and t.UnixTimestampMillis
		end
		local function link(key)
			local ok, value = pcall(function() return game:GetFastString(key) end)
			return if ok then value else nil
		end
		local function showDialog(result)
			if not result or result.RestrictionDoesNotExist then return end
			local restriction = v2 and result.RestrictionInfo
			local info = if v2 then result.ModerationInfo else result
			local deactivated = restriction and restriction.Source == 4
			if info then
				if info.InterventionId == nil then return end
				deactivated = v2 and not flag("StudioModerationUXNewDeactivatedBackend")
					and info.Context and info.Context.SelfServiceDeactivated
			elseif not deactivated then
				return
			end
			local record = info or restriction
			local id = record.InterventionId or record.StartTime
			if active ~= nil and active == id then return end
			local reviewed = date(record.BeginDate or record.StartTime)
			local expires, untilMs = date(record.EndDate)
			local reason = info and info.BadUtterances and info.BadUtterances[1]
			releaseImage()
			local images = reason and flag("ModerationDialogImage")
			if images then
				local evidence = info.Violation and info.Violation.Evidence
				for _, item in (evidence and evidence.Elements or {}) do
					if item.Url then evidenceUrl = item.Url break end
				end
			end
			token += 1
			active = id or token
			event(H:JSONEncode({ ModerationDialog = {
				token = token, v2 = v2, kind = if deactivated then "Deactivated" else record.PunishmentType,
				reviewed = reviewed, expires = expires, untilMs = untilMs, nowMs = DateTime.now().UnixTimestampMillis,
				note = record.MessageToUser, abuse = reason and reason.AbuseType, text = reason and (reason.UtteranceText or ""),
				images = images, image = if evidenceUrl and evidenceUrl ~= "" then "moderation-evidence:" .. token else nil,
				terms = link("ModerationDialogToULink"), guidelines = link("ModerationDialogCommunityGuidelinesLink"),
				appeal = game:GetService("ContentProvider").BaseUrl .. "report-appeals?t_source=studio-nap",
			} }))
		end
		serve("moderationDialog", function(request, args)
			if active and token == args.token then
				releaseImage()
				if args.action == "Reactivate" then controller:ReactivateAsync()
				elseif args.action == "LogOut" then controller:LogoutAsync()
				elseif args.action == "Quit" then controller:QuitAsync()
				end
				if token == args.token then active = nil end
			end
			send(request, "null", false)
		end)
		local signal = if v2 then controller.ShowModerationDialogV2 else controller.ShowModerationDialog
		local lazy = v2 and flag("ModerationDialogStandaloneLazyLoad")
		local signalled = false
		signal:Connect(function(record)
			signalled = true
			showDialog(record)
		end)
		if lazy then
			local ok, payload = pcall(function() return plugin:GetPreinitPayload() end)
			if ok and payload then
				payload.connection:Disconnect()
				if not signalled and payload.restriction then
					showDialog(payload.restriction)
					return
				end
			end
		end
		if token ~= 0 then return end
		-- The host owns the preinit timeout. A signal while a lazy query yields
		-- invalidates its snapshot, even when the signal has no restriction.
		local function query()
			return if v2 then controller:GetRestrictionInfoAsync() else controller:GetModerationInfoAsync()
		end
		signalled = false
		local ok, result = pcall(query)
		if lazy and signalled and token == 0 then
			signalled = false
			ok, result = pcall(query)
		end
		if ok and token == 0 and not signalled then showDialog(result) end
	end)
end
