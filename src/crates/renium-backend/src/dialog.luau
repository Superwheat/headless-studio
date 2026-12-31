-- Dialog/Src/Components/DialogSessionManager without its view: the engine's
-- DialogManagerUIBridge owns every dialog session, such as PlaceCloseSaveDecisionHandler's save
-- prompt. The standalone VM relays the bridge's state; the shell draws it and answers with the
-- bridge's own Uri values, as DialogSession's button and escape actions do.
if api.standalone then
	local bridge = plugin:GetPluginComponent("DialogManagerUIBridge")
	-- Keep the engine's own Uri values for UserInteractedAsync.
	local last = { VisibleDialogs = {}, VisibleCustomDialogs = {} }
	local revision = 0
	-- DialogSessionManager offers suppression only behind this flag.
	local ok, suppressible = pcall(game.GetFastFlag, game, "StudioDialogManagerSuppression")
	if not ok then
		ok, suppressible = pcall(game.DefineFastFlag, game, "StudioDialogManagerSuppression", false)
	end
	pcall(game.DefineFastFlag, game, "StudioSafetyNonBlockingDialogs", false)
	local knownSafety, nonBlocking = pcall(game.GetFastFlag, game, "StudioSafetyNonBlockingDialogs")
	local function state()
		revision += 1
		local request = revision
		local snapshot = bridge:GetStateAsync()
		if request ~= revision then return H:JSONEncode(last), true end
		last = snapshot
		for _, d in last.VisibleCustomDialogs do
			d.CustomRevision = revision
			d.Locale = Studio.StudioLocaleId:lower():gsub("_", "-")
			if d.Uri.PluginId == "VirtualFileSystem" then
				d.AgentGrants = game:GetEngineFeature("VirtualFileSystemAgentGrants")
			elseif d.Uri.PluginId == "Safety" and d.Uri.ItemId == "AgeGatingDialog" then
				d.NonBlocking = knownSafety and nonBlocking
			end
		end
		for _, d in last.VisibleDialogs do
			if not (ok and suppressible) then
				d.Properties.Suppression = nil
			elseif d.Properties.Suppression ~= nil then
				d.SuppressionLocale = Studio.StudioLocaleId:lower():gsub("_", "-")
			end
		end
		return H:JSONEncode(last)
	end
	local queued = false
	local function publish()
		queued = false
		local ok, value, stale = pcall(state)
		if stale then return end
		event(H:JSONEncode(if ok then { DialogState = value } else { Fault = tostring(value) }))
	end
	local function refresh()
		if queued then return end
		queued = true
		task.defer(publish)
	end
	for _, signal in { bridge.ShowDialog, bridge.ShowCustomDialog, bridge.UpdateDialog, bridge.DestroyDialog } do
		signal:Connect(refresh)
	end
	refresh()
	local function safetyAction(d, a)
		local function browse(key, path)
			pcall(game.DefineFastString, game, key, path or "")
			local base = if path then game:GetService("ContentProvider").BaseUrl else ""
			game:GetService("BrowserService"):OpenBrowserWindow(base .. game:GetFastString(key))
		end
		local function open()
			game:GetService("StartPageService"):openPlace(d.Input.placeId, d.Input.universeId, false, true)
		end
		if d.Uri.ItemId == "BuildSealedDialog" then
			if a.selected == "primary" then open()
			elseif a.selected == "tertiary" then browse("BuildSealLearnMoreLink") end
		elseif d.Uri.ItemId == "AgeGatingDialog" then
			local action = a.safetyAction
			if action == "Continue" then
				browse("StudioSafetyVerifyAgeUrlPath", "my/account?creatorCollaboration")
			elseif action == "AddTF" then
				task.spawn(function()
					plugin:GetPluginComponent("Actions"):ActivateAsync({
						DataModel = "Standalone", PluginId = "TeamCreateCollaborators", Category = "Actions", ItemId = "Toggle",
					})
				end)
			elseif action == "AskParent" or action == "GetPermission" or action == "AskAgain" then
				browse("ParentalControlsStudioCollabSettingUrlPath", "my/account#!/privacy/Communication/StudioCollaboration")
			elseif action == "ViewDetails" then
				browse("StudioRestrictedCountryDetailsLink")
			elseif action == "RemindMeLater" and d.NonBlocking and a.suppress then
				open()
			end
		end
	end
	serve("dialog", function(request, a)
		-- StudioFoundation/Util/StudioUri.equals. A dialog can disappear or move between
		-- the last rendered frame and this call. Never apply its click to a different action.
		local function sameUri(x, y)
			return x and y and x.DataModel == y.DataModel and x.PluginType == y.PluginType
				and x.PluginId == y.PluginId and x.Category == y.Category and x.ItemId == y.ItemId
		end
		if a.custom then
			-- A new request may reuse the same widget URI. Only resolve the one shown.
			for _, d in last.VisibleCustomDialogs or {} do
				if d.CustomRevision == a.custom and sameUri(d.Uri, a.uri) and d.DataModelId == a.dmId then
					d.CustomRevision = nil
					if d.Uri.PluginId == "Safety" then safetyAction(d, a) end
					bridge:ResolveCustomDialogAsync(d.Uri, a.selected, d.DataModelId)
					break
				end
			end
			return reply(request, { DialogState = state() })
		end
		if a.config then
			for _, d in last.VisibleCustomDialogs do
				if not sameUri(d.Uri, a.uri) or d.DataModelId ~= a.dmId or d.Uri.PluginId ~= "CreatorConfig"
					or d.Input.session ~= a.config then continue end
				local confirmed = a.button == "PrimaryButton"
				local choice
				if d.Uri.ItemId == "CancelPublishDialog" then choice = confirmed
				elseif d.Uri.ItemId == "PublishAsDialog" then choice = a.completed == true
				elseif d.Uri.ItemId == "PublishDialog" then choice = if confirmed then { message = a.message } else nil
				else continue end
				bridge:ResolveCustomDialogAsync(d.Uri, choice, d.DataModelId)
				break
			end
			return reply(request, { DialogState = state() })
		end
		for i, d in last.VisibleDialogs do
			if a.uri then
				if not sameUri(d.Uri, a.uri) or d.DataModelId ~= a.dmId then continue end
			elseif i ~= a.index then
				continue
			end
			local props = d.Properties
			local button = a.button and props[a.button]
			local selected = if a.button then button and not button.Disabled and button.Uri
				else props.EscapeButtonUri
			if selected and (not a.selected or sameUri(selected, a.selected)) then
				bridge:UserInteractedAsync(d.Uri, {
					SelectedButtonUri = selected,
					WasSuppressionRequested = if ok and suppressible then a.suppress == true else nil,
				}, d.DataModelId)
			end
			break
		end
		reply(request, { DialogState = state() })
	end)

	-- CancellableDialog/Src/Util/recordDialogRequest, which the engine's preinit runs with its
	-- CancellableDialogManager: MainPlugin's state goes to the shell, which draws the dialog.
	-- The plugin never loads, so its Bin/Standalone flag check is made here.
	local known, newDialog = pcall(game.GetFastFlag, game, "NewOpenPlaceDialog")
	handlers._recordDialogRequest = function(mgr)
		local open = { title = "", subtitle = "", status = "", enabled = false, cancelButtonEnabled = true,
			cancelRequested = false, imageRbxId = "", session = 0 }
		local function set(change)
			local changed = false
			for k, v in change do
				if open[k] ~= v then
					open[k], changed = v, true
				end
			end
			if changed and not (known and newDialog) then
				event(H:JSONEncode({ CancellableDialog = open }))
			end
		end
		mgr.UpdateTitleText:Connect(function(t) set({ title = t }) end)
		mgr.UpdateSubtitleText:Connect(function(t) set({ subtitle = t }) end)
		mgr.UpdateStatusText:Connect(function(t)
			if not open.cancelRequested then
				set({ status = t })
			end
		end)
		mgr.ShowDialog:Connect(function(p)
			set({ session = open.session + 1, enabled = true, cancelButtonEnabled = true, title = p.Title, subtitle = p.Subtitle,
				status = p.Status, cancelRequested = false })
			-- The engine goes on once the dialog is painted. The shell paints it beside the engine.
			task.spawn(function() mgr:OnDialogShownAsync() end)
		end)
		mgr.HideDialog:Connect(function()
			set({ enabled = false, title = "", subtitle = "", status = "" })
		end)
		mgr.DisableCancel:Connect(function() set({ cancelButtonEnabled = false }) end)
		mgr.UpdateImage:Connect(function(id) set({ imageRbxId = id }) end)
		serve("cancellableDialog", function(request, a)
			if a.session ~= open.session or not open.enabled or not open.cancelButtonEnabled then
				reply(request, { CancellableDialog = open })
				return
			end
			open.cancelRequested = true
			reply(request, { CancellableDialog = open })
			mgr:CancelAsync()
		end)
		mgr:OnPluginInitializedAsync()
	end
elseif not api.test and not api.child then
	-- LegacyChatDeprecation/Bin/Asset and MainPlugin.init run once per edit
	-- document. DefineFastFlag returns the live setting with the plugin's default.
	local ok, enabled = pcall(game.DefineFastFlag, game, "EnableLegacyChatDeprecation", false)
	if ok and enabled then
		task.defer(function()
			if not Run:IsEdit() then return end
			local chat = game:GetService("Chat")
			local text = game:GetService("TextChatService")
			local custom = #chat:GetDescendants() > 0
			if text.ChatVersion == Enum.ChatVersion.TextChatService and not custom then return end
			local _, fix = pcall(game.DefineFastFlag, game, "FixRemindMeButtonStall", false)
			local function dialog()
				return { LegacyChatDeprecation = { custom, Studio.StudioLocaleId } }
			end
			serve("selectChatVersion", function(request)
				-- The secondary action reads ChatVersion again, even for
				-- "Remind me later". It selects the service, never migrates it.
				if text.ChatVersion == Enum.ChatVersion.LegacyChatService then
					game:GetService("Selection"):Set({ text })
				elseif fix ~= true then
					-- Without the fix, Enabled stays true and useEffect reopens it.
					return reply(request, dialog())
				end
				acknowledge(request)
			end)
			event(H:JSONEncode(dialog()))
		end)
	end
end
