-- Footer belongs to the standalone host, but its subscriptions live only while a place is shown.
if api.standalone then
	local function flag(key)
		pcall(game.DefineFastFlag,game,key,false)
		local ok,value = pcall(game.GetFastFlag,game,key)
		return ok and value
	end
	do
		local session
		local enabled = flag("EnableFooter")
		local mcp = enabled and flag("MCPClientCountAsASetting")
		local function emit(data) event(H:JSONEncode({Footer=data})) end

		local function subscribe(s)
			local uri = settingUri("Assistant/MCPStatus")
			local previous
			local function publish(v)
				if s ~= session then return end
				local value = v and v.Value
				local status = {value=type(value)=="string" and value or "",
					text=v and type(v.Text)=="string" and v.Text or "",
					tooltip=v and type(v.Tooltip)=="string" and v.Tooltip or ""}
				if previous and previous.value==status.value and previous.text==status.text and previous.tooltip==status.tooltip then return end
				previous = status
				emit({status=status})
			end
			local ok,err = pcall(function()
				local settings = plugin:GetPluginComponent("Settings")
				local signal = settings:BindAsync(uri)
				if session ~= s then return end
				table.insert(s.hooks,signal:Connect(publish))
				local v = settings:GetAsync({uri})[1]
				if not previous then publish(v) end
			end)
			if not ok and session==s then warn("Footer could not read MCPStatus: "..tostring(err)) end
		end

		-- Preserve the exact Uri and dmId for ItemViewedAsync. Sequence numbers also break
		-- ties in newest-first order without shipping the whole queue on each update.
		local sequence = 0
		local function attach(s)
			local ok,bridge = pcall(function() return plugin:GetPluginComponent("DialogManagerUIBridge") end)
			if not ok or not bridge then return end
			s.bridge = bridge
			local multi = game:GetEngineFeature("StudioDialogManagerMultiDataModel")
			local function key(uri,dm)
				return H:JSONEncode({multi and tostring(dm) or "",uri.DataModel or "",uri.PluginType or "",
					uri.PluginId or "",uri.Category or "",uri.ItemId or ""})
			end
			local function watch(signal,cb)
				table.insert(s.hooks,signal:Connect(function(...)
					if s == session then cb(...) end
				end))
			end
			local function update(uri,p,dm,add)
				local id = key(uri,dm)
				local row = s.tasks[id]
				if not row then
					if not add then return end
					sequence += 1
					row = {id=sequence,uri=uri,dm=dm}
					s.tasks[id],s.byId[sequence] = row,row
				end
				local title,progress,result = p.Title or row.title,p.Progress or row.progress,p.Result or row.result
				if row.sent and row.title==title and row.progress==progress and row.result==result then return end
				row.sent,row.title,row.progress,row.result = true,title,progress,result
				emit({task=row.id,title=p.Title,progress=p.Progress,result=p.Result})
			end
			watch(bridge.AddQueueItem,function(uri,p,dm) update(uri,p,dm,true) end)
			watch(bridge.UpdateQueueItem,update)
			watch(bridge.RemoveQueueItem,function(uri,dm)
				local id = key(uri,dm)
				local row = s.tasks[id]
				if row then
					s.tasks[id],s.byId[row.id] = nil,nil
					emit({remove=row.id})
				end
			end)
			local function snack(uri,p,dm,show)
				emit({snack=key(uri,dm):gsub(" ","_"),show=show,message=p.Message,action=p.ActionButtonText,kind=p.Type})
			end
			watch(bridge.ShowSnackbar,function(uri,p,dm) snack(uri,p,dm,true) end)
			watch(bridge.UpdateSnackbar,snack)
			watch(bridge.HideSnackbar,function(uri,dm) emit({snack=key(uri,dm):gsub(" ","_"),dismiss=true}) end)
		end

		local function show()
			if session then return end
			local s = {hooks={}, tasks={}, byId={}}
			session = s
			emit({mount=mcp})
			attach(s)
			if mcp then task.spawn(subscribe,s) end
		end
		local function hide()
			local s = session
			if not s then return end
			session = nil
			for _,hook in s.hooks do hook:Disconnect() end
			emit({hide=true})
		end
		serve("footer",function(request,a)
			local s = session
			-- A local document in the native shell need not have a Qt place
			-- panel or a nonzero GameId. Its document events own the same session.
			if a.open == false then
				hide()
			elseif a.open then
				if mcp ~= a.mcpSetting then hide() end
				mcp = a.mcpSetting
				show()
			elseif s and a.view then
				local row = s.byId[a.view]
				if row then s.bridge:ItemViewedAsync(row.uri,row.dm) end
			elseif s and a.clear then
				for key,row in s.tasks do
					if row.result=="Complete" then s.tasks[key],s.byId[row.id] = nil,nil end
				end
				emit({clear=true})
			elseif s and a.mcp then
				plugin:GetPluginComponent("Actions"):ActivateAsync({
					DataModel="Standalone",PluginId="Assistant",Category="Actions",ItemId="OpenMcpSettings",
				})
			end
			reply(request,"Committed")
		end)
		if plugin then plugin.Unloading:Connect(hide) end
		if not enabled then return end
		local ok,manager = pcall(function() return plugin:GetPluginComponent("PlaceManager") end)
		if ok and manager then
			manager.PlaceDocPanelShown:Connect(show)
			manager.PlaceDocPanelClosed:Connect(hide)
			local read,opened = pcall(function() return manager:IsPlaceDocumentOpen() end)
			if (read and opened) or game.GameId~=0 then show() end
		else
			show()
		end
	end
end
