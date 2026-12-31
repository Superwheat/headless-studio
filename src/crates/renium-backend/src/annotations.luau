-- PlaceAnnotations/Src/Util/zoomToAnnotation
local function fuzz(x)
	return if x >= 0 then math.max(x, 0.1) else math.min(x, -0.1)
end

local function zoomTo(thread)
	assert(thread.Adornee:IsA("PVInstance"), "Adornee type is unsupported.")
	local p, offset = thread:GetAbsolutePosition(), thread.AdorneeOffset
	local params = RaycastParams.new()
	params:AddToFilter({thread.Adornee})
	params.FilterType = Enum.RaycastFilterType.Include
	params.CollisionGroup = "StudioSelectable"
	params.BruteForceAllSlow = true
	local hit = workspace:Raycast(p + offset.Unit, -offset, params)
	local n = if hit then hit.Normal.Unit else -p.Unit
	if math.abs(n.Y) > 0.9 then
		n = Vector3.new(fuzz(n.X), math.sign(n.Y) * 0.9, fuzz(n.Z))
	end
	local camera = workspace.CurrentCamera
	local old = camera.CameraType
	camera.CameraType = Enum.CameraType.Custom
	camera.Focus = CFrame.new(p)
	local info = TweenInfo.new(0.3, Enum.EasingStyle.Circular, Enum.EasingDirection.InOut)
	local tween = game:GetService("TweenService"):Create(camera, info, {CFrame = CFrame.lookAt(p + n * 10, p)})
	tween:Play()
	tween.Completed:Wait()
	camera.CameraType = old
end

local function tags(annotation)
	local ids = annotation.TaggedUsers
	return if ids and ids ~= "" then string.split(ids, ",") else {}
end

local function comment(annotation)
	local created = annotation.CreationTimeUnix
	return {
		name = annotation.Name,
		created = created,
		date = DateTime.fromUnixTimestamp(created):FormatLocalTime("LT MMM D", Studio.StudioLocaleId),
		tags = tags(annotation),
		contents = annotation.Contents,
		author = annotation.AuthorId,
		mine = annotation.AuthorId == Studio:GetUserId(),
	}
end

local function threadRow(service, thread)
	local row = comment(thread)
	local user = tostring(Studio:GetUserId())
	row.mentioned = table.find(row.tags, user) ~= nil
	if not row.mentioned then
		for _, child in thread:GetChildren() do
			if child:IsA("Annotation") and table.find(tags(child), user) then
				row.mentioned = true
				break
			end
		end
	end
	local target = thread.Adornee
	row.target = target and target.Name
	row.class = target and target.ClassName
	row.selected = thread == service.Selected
	row.resolved = thread.Resolved
	row.replies = thread.ReplyCount
	return row
end

-- CoreGui owns projection and culling. Only a change between single and multi
-- rebuilds the badge, other replies only change its text.
local function flagInt(key, default)
	local ok, value = pcall(game.GetFastInt, game, key)
	return if ok then value else default
end

local function disc(parent, class, name, x, width, height, color)
	local node = Instance.new(class)
	node.Name, node.BorderSizePixel = name, 0
	node.AnchorPoint = Vector2.new(.5, .5)
	node.Position, node.Size = UDim2.fromScale(x, .5), UDim2.fromScale(width, height)
	node.BackgroundColor3 = Color3.fromHex(color)
	if class == "TextLabel" then node.Text = "" end
	Instance.new("UICorner", node).CornerRadius = UDim.new(1, 0)
	node.Parent = parent
	return node
end

local function billboard(service, thread, folder, token)
	local multi = thread.ReplyCount > 0
	local ratio = if multi then 1.5 else 1
	local lo = flagInt("AnnotationsPointerMinSize", 0)
	local hi = flagInt("AnnotationsPointerMaxSize", 48)
	local frame = Instance.new("BillboardGui")
	frame.Name = thread:GetStringUniqueId()
	frame.Adornee, frame.StudsOffsetWorldSpace = thread.Adornee, thread.AdorneeOffset
	frame.AlwaysOnTop, frame.Active, frame.Enabled = true, true, service.AnnotationsVisible
	if thread:GetAttribute("IsDraft") then
		frame.Name, frame.Enabled = "Draft", true
		frame:SetAttribute("IsDraft", true)
	end
	frame.Size = UDim2.new(2 * ratio, lo * ratio, 2, lo)
	frame.SizeOffset = Vector2.new(.5, .5)
	local prefix = "rbxasset://textures/PlaceAnnotations/" .. (if multi then "AnnotationMulti" else "AnnotationSingle")
	local button = Instance.new("ImageButton", frame)
	button.Name, button.Image = "Indicator", prefix .. ".png"
	button.BorderSizePixel, button.BackgroundTransparency = 0, 1
	button.Size, button.Position, button.AnchorPoint = UDim2.fromScale(1, 1), UDim2.fromScale(0, 1), Vector2.new(0, 1)
	local bounds = Instance.new("UISizeConstraint", button)
	bounds.MaxSize, bounds.MinSize = Vector2.new(hi * ratio, hi), Vector2.new(lo * ratio, lo)
	local highlight = Instance.new("ImageLabel", button)
	highlight.Name, highlight.Image = "Highlight", prefix .. "Highlight.png"
	highlight.Size, highlight.BorderSizePixel, highlight.BackgroundTransparency = button.Size, 0, 1
	highlight.ImageColor3, highlight.Visible = Color3.fromHex("#2BB1FF"), service.Selected == thread or service.Hovered == thread
	local avatar = disc(button, "ImageLabel", "Avatar", .5 / ratio, .75 / ratio, .75, "#989898")
	avatar.Image = "rbxthumb://type=AvatarHeadShot&id=" .. int(thread.AuthorId) .. "&filters=circular&w=150&h=150"
	local count
	if multi then
		local badge = disc(button, "TextLabel", "ReplyCount", .7, .53, .8, "#FFFFFF")
		local inner = disc(badge, "TextLabel", "ReplyCountInner", .5, .85, .85, "#008BDB")
		count = Instance.new("TextLabel", inner)
		count.Name, count.Text = "ReplyCountText", "+" .. thread.ReplyCount
		count.TextScaled, count.Font = true, Enum.Font.SourceSansBold
		count.BackgroundTransparency, count.TextColor3 = 1, Color3.new(1, 1, 1)
		count.AnchorPoint, count.Position, count.Size = Vector2.new(.5, .5), UDim2.fromScale(.5, .5), UDim2.fromScale(.6, .6)
	end
	button.MouseEnter:Connect(function()
		if service.Mode == Enum.AnnotationEditingMode.None and thread.Contents and thread.Contents ~= "" then
			service.Hovered = thread
		end
	end)
	button.MouseLeave:Connect(function()
		if service.Mode == Enum.AnnotationEditingMode.None and service.Hovered == thread then service.Hovered = nil end
	end)
	button.MouseButton1Click:Connect(function()
		if service.Mode ~= Enum.AnnotationEditingMode.None or service.Hovered ~= thread or service.Selected == thread then return end
		local x, y = handlers._share(workspace.CurrentCamera:WorldToViewportPoint(thread:GetAbsolutePosition()))
		cloudEvent({annotationPin = token, name = thread.Name, x = x, y = y})
	end)
	frame.Parent = folder
	return {frame = frame, highlight = highlight, count = count}
end

-- Only serialize changed cards. A late deferred batch must not enter the next view.
local unwatch, pinFolder, tagCache, placement
local function watchList(service, token)
	local watched, pending = {}, {}
	local folder, pins = Instance.new("Folder"), {}
	pinFolder = folder
	folder.Name, folder.Parent = "PlaceAnnotations", game:GetService("CoreGui")
	local function syncPin(thread)
		local pin = pins[thread]
		local show = watched[thread] and not thread.Resolved and thread.Adornee
		if pin and (not show or (pin.count ~= nil) ~= (thread.ReplyCount > 0)) then
			pin.frame:Destroy()
			pins[thread], pin = nil, nil
		end
		if not show then return end
		if not pin then
			pins[thread] = billboard(service, thread, folder, token)
		else
			pin.frame.Adornee, pin.frame.StudsOffsetWorldSpace = thread.Adornee, thread.AdorneeOffset
			if pin.count then pin.count.Text = "+" .. thread.ReplyCount end
		end
	end
	local function highlight(key)
		local old = service[key]
		return service:GetPropertyChangedSignal(key):Connect(function()
			if pins[old] then pins[old].highlight.Visible = false end
			old = service[key]
			if pins[old] then pins[old].highlight.Visible = true end
		end)
	end
	local hovered, selected = highlight("Hovered"), highlight("Selected")
	local visibility = service:GetPropertyChangedSignal("AnnotationsVisible"):Connect(function()
		for _, pin in pins do pin.frame.Enabled = service.AnnotationsVisible end
	end)
	local function flush()
		if not watched then return end
		local delta = {}
		for name, thread in pending do
			delta[name] = if thread then threadRow(service, thread) else false
		end
		table.clear(pending)
		cloudEvent({annotationDelta = token, rows = delta})
	end
	local function enqueue(thread)
		if not watched then return end
		if not next(pending) then task.defer(flush) end
		pending[thread.Name] = if watched[thread] then thread else false
	end
	local function add(thread)
		if not thread:IsA("Annotation") or watched[thread] then return end
		local function changed() enqueue(thread) end
		watched[thread] = {
			thread.Changed:Connect(function(key)
				if key == "Resolved" or key == "Adornee" or key == "AdorneeOffset" or key == "ReplyCount" then syncPin(thread) end
				if key == "Contents" or key == "Resolved" or key == "ReplyCount" or key == "TaggedUsers"
					or key == "Adornee" or key == "AuthorId" then changed() end
			end),
			thread:GetAttributeChangedSignal("TaggedUsersInThread"):Connect(changed),
			thread.ChildAdded:Connect(changed), thread.ChildRemoved:Connect(changed),
		}
		syncPin(thread)
	end
	local function remove(thread)
		for _, listener in watched[thread] do listener:Disconnect() end
		watched[thread] = nil
		syncPin(thread)
	end
	local added = service.ChildAdded:Connect(function(thread)
		add(thread)
		if watched[thread] then enqueue(thread) end
	end)
	local removed = service.ChildRemoved:Connect(function(thread)
		if watched[thread] then remove(thread) enqueue(thread) end
	end)
	unwatch = function()
		added:Disconnect()
		removed:Disconnect()
		hovered:Disconnect()
		selected:Disconnect()
		visibility:Disconnect()
		if pins[service.Hovered] then service.Hovered = nil end
		for thread in watched do remove(thread) end
		folder:Destroy()
		pinFolder = nil
		if not placement then tagCache = nil end
		watched = nil
		unwatch = nil
	end
	local rows = {}
	for _, thread in service:GetAnnotationThreads() do
		add(thread)
		table.insert(rows, threadRow(service, thread))
	end
	return rows
end

-- Only the open popover observes replies. Coalesce a batch of ChildAdded
-- signals from LoadAnnotationReplies into a single snapshot.
local listeners, requestListener, refreshReplies, unfollow

-- AnnotationPlacementManager #17/#19. Only project while a popover is mounted.
local function follow(annotation, token, singleClick)
	local connections, previous, size = {}
	local function project()
		local camera = workspace.CurrentCamera
		if not camera or not connections then return end
		local point = camera.ViewportSize / 2
		if annotation.Adornee and not singleClick then
			local screen = camera:WorldToViewportPoint(annotation:GetAbsolutePosition())
			point = Vector2.new(screen.X, screen.Y)
		end
		if previous == point and size == camera.ViewportSize then return end
		previous, size = point, camera.ViewportSize
		local x, y = handlers._share(point)
		cloudEvent({annotationPin = token, projection = true, x = x, y = y})
	end
	local function bind()
		if not connections then return end
		for i = #connections, 2, -1 do table.remove(connections):Disconnect() end
		local camera = workspace.CurrentCamera
		if not camera then return end
		table.insert(connections, camera:GetPropertyChangedSignal("ViewportSize"):Connect(project))
		if not singleClick then
			table.insert(connections, camera:GetPropertyChangedSignal("CFrame"):Connect(project))
			table.insert(connections, annotation:GetPropertyChangedSignal("Adornee"):Connect(project))
		end
		project()
	end
	connections[1] = workspace:GetPropertyChangedSignal("CurrentCamera"):Connect(bind)
	bind()
	return function()
		for _, signal in connections do signal:Disconnect() end
		connections = nil
	end
end

-- PlaceAnnotations/Util/toggleAddAnnotation. The cursor can also change via
-- the dock, Escape, plugin deactivation or a successful submit.
local function syncCommentCursor(expected)
	if placement ~= expected then return end
	local actions = plugin:GetPluginComponent("Actions")
	if not actions then return end
	local uri = {DataModel = "Standalone", PluginType = "Unknown", Category = "Actions", PluginId = "PlaceAnnotations", ItemId = "AddAnnotation"}
	local state = actions:GetAsync({uri})[1]
	if placement == expected and state and state.Exists ~= false and state.Checked ~= nil and state.Checked ~= (expected ~= nil) then
		actions:ActivateAsync(uri)
	end
end

local function stopPlacement(keep)
	local p = placement
	if not p then return end
	placement = nil
	if not unwatch then tagCache = nil end
	if p.stopFollowing then p.stopFollowing() end
	if p.move then p.move:Disconnect() end
	if p.deactivate then p.deactivate:Disconnect() end
	if p.highlight then p.highlight:Destroy() end
	if p.mouse then p.mouse.Icon = "" end
	if p.camera then p.camera.CameraType = p.previous end
	if p.pin then p.pin.frame:Destroy() end
	if p.draft and not keep and not p.pending then p.draft:Destroy() end
	p.service.Mode = Enum.AnnotationEditingMode.None
	if p.mouse then pcall(plugin.Deactivate, plugin) end
	task.defer(syncCommentCursor)
end

local function selectionRay(ray)
	local params = RaycastParams.new()
	params.CollisionGroup, params.BruteForceAllSlow = "StudioSelectable", true
	return workspace:Raycast(ray.Origin, ray.Direction * 1000, params)
end

local function beginPlacement(service, token)
	local p = {service = service, token = token}
	placement = p
	service.Selected, service.Mode = nil, Enum.AnnotationEditingMode.PlacingNew
	task.defer(syncCommentCursor, p)
	-- The shell also routes clicks from the native viewport when plugin mouse input is unavailable.
	pcall(function()
		plugin:Activate(true)
		p.mouse = plugin:GetMouse()
		p.mouse.Icon = "rbxasset://textures/PlaceAnnotations/Cursor.png"
		p.deactivate = plugin.Deactivation:Connect(function()
			if placement ~= p then return end
			stopPlacement(false)
			cloudEvent({annotationPlacement = token, cancelled = true})
		end)
		local h = Instance.new("Highlight")
		p.highlight = h
		h.LineThickness, h.ReservedId = 3, Enum.ReservedHighlightId.Hover
		h.OutlineColor, h.OutlineTransparency = Color3.fromRGB(190, 250, 190), .15
		h.FillTransparency, h.DepthMode = 1, Enum.HighlightDepthMode.AlwaysOnTop
		h.Parent = pinFolder
		p.move = p.mouse.Move:Connect(function()
			local hit = selectionRay(p.mouse.UnitRay)
			local target = hit and hit.Instance
			if h.Adornee ~= target then h.Adornee = target end
		end)
	end)
end

local function place(p, point)
	local camera = workspace.CurrentCamera
	if p.draft or not camera then return end
	local hit = selectionRay(camera:ViewportPointToRay(handlers._point(point[1], point[2], 1, 1)))
	if not hit then return end
	local draft = Instance.new("WorkspaceAnnotation")
	draft.AuthorId = Studio:GetUserId()
	draft:SetAttribute("IsDraft", true)
	draft.Adornee = hit.Instance
	draft:SetAdorneeOffsetFromAbsolutePosition(hit.Position)
	p.draft = draft
	p.pin = billboard(p.service, draft, pinFolder, p.token)
	p.service.Mode = Enum.AnnotationEditingMode.WritingNew
	p.stopFollowing = follow(draft, p.token, false)
	if p.move then p.move:Disconnect() p.move = nil end
	if p.highlight then p.highlight:Destroy() p.highlight = nil end
	if p.mouse then p.mouse.Icon = "" end
	game:GetService("Selection"):Set({hit.Instance})
	local ok, lock = pcall(game.GetFastFlag, game, "AnnotationCreationLocksCamera")
	if not ok or lock then
		p.camera, p.previous = camera, camera.CameraType
		camera.CameraType = Enum.CameraType.Scriptable
	end
	return {target = hit.Instance.Name, class = hit.Instance.ClassName,
		maxLength = flagInt("AnnotationsMaxTextLength", 512)}
end

local function closeThread()
	stopPlacement(false)
	if unfollow then unfollow() unfollow = nil end
	if requestListener then requestListener:Disconnect() end
	requestListener, refreshReplies = nil, nil
	if listeners then
		for _, signal in listeners do signal:Disconnect() end
		listeners = nil
	end
end

local function watchThread(service, thread)
	local active, pending = {}, false
	listeners = active
	local function changed()
		if pending then return end
		pending = true
		task.defer(function()
			pending = false
			if listeners ~= active or thread.LoadingReplies then return end
			local replies = {}
			for _, child in thread:GetChildren() do
				if not child:IsA("Annotation") then continue end
				if not active[child] then
					active[child] = child.Changed:Connect(function(key)
						if key == "Contents" or key == "TaggedUsers" then changed() end
					end)
				end
				table.insert(replies, comment(child))
			end
			cloudEvent({
				annotationReplies = thread.Name, replies = replies, count = thread.ReplyCount,
			})
		end)
	end
	table.insert(active, thread.ChildRemoved:Connect(function(child)
		if active[child] then active[child]:Disconnect() active[child] = nil end
		changed()
	end))
	for _, signal in {thread.ChildAdded, thread:GetPropertyChangedSignal("LoadingReplies"),
		thread:GetPropertyChangedSignal("ReplyCount")} do
		table.insert(active, signal:Connect(changed))
	end
	refreshReplies = changed
	if not thread.LoadingReplies and #thread:GetChildren() ~= thread.ReplyCount then
		service:LoadAnnotationReplies(thread, true, true)
	end
	changed()
end

-- AnnotationPopover.OnSubmit and CrossDMCallbacks. The service completes requests
-- asynchronously. Keep the editor draft until the corresponding operation succeeds.
local function mutate(service, args)
	local p = args.placement and placement
	if args.placement and (not p or p.token ~= args.placement or args.action ~= "Create") then return end
	local thread = if p then p.draft else service:FindFirstChild(args.name)
	local target = thread and (if args.child then thread:FindFirstChild(args.child) else thread)
	local action = args.action
	local function finish(status)
		if requestListener then requestListener:Disconnect() end
		requestListener = nil
		if refreshReplies then refreshReplies() end
		if p and placement == p then
			p.pending = false
			if status == "Success" then
				stopPlacement(true)
				pcall(function() service.Selected = thread end)
			end
		end
		cloudEvent({annotationResult = args.token, status = status})
	end
	if not target or not target:IsA("Annotation")
		or ((action == "Delete" or action == "Edit") and target.AuthorId ~= Studio:GetUserId()) then
		finish("ErrorNotFound")
		return
	end
	requestListener = target.RequestCompleted:Connect(function(_, kind, status)
		if kind.Name == action and status ~= Enum.AnnotationRequestStatus.Loading then finish(status.Name) end
	end)
	if action == "Resolve" then
		service:ResolveAnnotation(thread, args.resolved)
	elseif action == "Delete" then
		service:DeleteAnnotation(target)
	elseif action == "Edit" then
		service:EditAnnotation(target.Name, args.contents, args.tags)
	elseif p then
		p.pending = true
		thread.TaggedUsers, thread.Contents = args.tags, args.contents
		service:CreateAnnotation(thread)
	elseif action == "Create" then
		local draft = Instance.new("WorkspaceAnnotation")
		draft.AuthorId = Studio:GetUserId()
		draft:SetAttribute("IsDraft", true)
		draft:SetAttribute("Parent", thread:GetStringUniqueId())
		draft.TaggedUsers = args.tags
		draft.Contents = args.contents
		service:CreateAnnotation(draft)
	end
end

-- useTaggableUsers. Only transmit the five matches, never the group roster.
local function taggableUsers(c)
	local universe = game.GameId
	local developer = "https://develop.roblox.com/"
	local owner = get(developer .. "v1/universes/" .. universe)
	local group = if owner.creatorType == "Group" then tonumber(owner.creatorTargetId) else nil
	local prefix = group and "https://groups.roblox.com/v1/groups/" .. group
	if group and c.group == group and get(prefix).memberCount == c.count then return end
	local permissions = get(developer .. "v2/universes/" .. universe .. "/permissions").data
	local users, roles, count = {}, {}, 0
	local function add(name, id)
		if name and id and not users[name] then users[name], count = tonumber(id), count + 1 end
	end
	if not group then add(owner.creatorName, owner.creatorTargetId) end
	local found = false
	for _, row in permissions do
		if group and tonumber(row.groupId) == group then found = true end
		if row.action == "" then continue end
		if row.userId then add(row.userName, row.userId)
		elseif group and row.rolesetId and tonumber(row.rank) ~= 0 then roles[tonumber(row.rolesetId)] = true end
	end
	if group and not found then
		for _, role in get(prefix .. "/roles").roles do
			if role.rank == 255 then roles[role.id] = true end
		end
	end
	for role in roles do
		local url = prefix .. "/roles/" .. role .. "/users?limit=100&sortOrder=Asc"
		local cursor
		repeat
			if c ~= tagCache then return end
			local page = get(url .. (if cursor then "&cursor=" .. H:UrlEncode(cursor) else ""))
			for _, user in page.data do add(user.username, user.userId) end
			cursor = page.nextPageCursor
		until not cursor or cursor == "" or count >= 5000
	end
	c.users, c.roles, c.group, c.count = users, roles, group, count
end

local function suggestions(c, query)
	local rows, seen = {}, {}
	local function add(name, id)
		seen[name] = true
		table.insert(rows, {name = name, id = id})
	end
	for name, id in c.users do
		if name:lower():find(query, 1, true) then add(name, id) end
		if #rows == 5 then return rows end
	end
	if c.group and c.count >= 5000 and #query > 2 then
		local results = get("https://users.roblox.com/v1/users/search?limit=10&sortOrder=Asc&keyword=" .. H:UrlEncode(query))
		for _, user in results.data do
			if c ~= tagCache or c.query ~= query then break end
			if seen[user.name] or not user.name:lower():find(query, 1, true) then continue end
			local memberships = get("https://groups.roblox.com/v1/users/" .. user.id .. "/groups/roles")
			for _, entry in memberships.data do
				if entry.group.id == c.group and c.roles[entry.role.id] then add(user.name, user.id) break end
			end
			if #rows == 5 then break end
		end
	end
	return rows
end

local function canReport()
	local ok, enabled = pcall(game.GetFastFlag, game, "StudioUserReportingComments4")
	return ok and enabled
end

-- Recheck the preview against the live instance immediately before an explicit submit.
local function submitReport(service, args, finish)
	if not canReport() or utf8.len(args.details) > 1000 then return finish(false) end
	local thread = service:FindFirstChild(args.thread)
	local preview = args.preview
	local target = thread and (if thread.Name == preview.name then thread else thread:FindFirstChild(preview.name))
	if not target or not target:IsDescendantOf(service) then return finish(false, "CommentDeleted") end
	if target.AuthorId ~= preview.author or target.Contents ~= preview.contents or target.CreationTimeUnix ~= preview.created
		or (target.TaggedUsers or "") ~= table.concat(preview.tags, ",") then
		return finish(false, "CommentEdited")
	end
	H:RequestInternal({
		Method = "POST", Url = "https://apis.roblox.com/abuse-reporting/v1/abuse-report",
		Headers = {["Content-Type"] = "application/json"},
		Body = H:JSONEncode({
			abuseVector = "studio_comment", category = args.category, comment = args.details,
			custom = {STUDIO_COMMENT_ID = target:GetStringUniqueId(), STUDIO_CHANNEL_ID = target.ChannelId},
			targetId = target.AuthorId, targetType = "User",
		}),
	}):Start(function(ok, response)
		finish(ok and response.StatusCode >= 200 and response.StatusCode < 300)
	end)
end

serve("annotations", function(request, args)
	local service = game:GetService("AnnotationsService")
	if args.tagMenu then
		if not unwatch and not placement then return send(request, '{"Cloud":200}', false, "{}") end
		if game.GameId == 0 then
			return send(request, '{"Cloud":200}', false, H:JSONEncode({tagMenu = args.tagMenu, unavailable = true}))
		end
		if not tagCache then tagCache = {users = {}} end
		local c = tagCache
		c.query = args.query
		if c.loading then
			send(c.loading, '{"Cloud":200}', false, "{}")
			c.loading, c.token = request, args.tagMenu
			return
		end
		if not c.updated or os.time() - c.updated >= 10 then
			c.loading, c.token = request, args.tagMenu
			c.ok = pcall(taggableUsers, c)
			request, args.tagMenu = c.loading, c.token
			c.loading, c.updated = nil, os.time()
		end
		if c ~= tagCache then return send(request, '{"Cloud":200}', false, "{}") end
		local ok, rows = pcall(suggestions, c, c.query)
		send(request, '{"Cloud":200}', false, H:JSONEncode({tagMenu = args.tagMenu, rows = ok and rows or {},
			unavailable = not c.ok or next(c.users) == nil}))
		return
	end
	if args.report then
		local function finish(success, invalid)
			send(request, '{"Cloud":200}', false, H:JSONEncode({report = args.report, success = success, invalid = invalid}))
		end
		if not pcall(submitReport, service, args, finish) then finish(false) end
		return
	end
	if args.preference then
		local ok, value = pcall(function()
			local user = Studio:GetUserId()
			if args.name then
				local channel = service:FindFirstChild(args.name).ChannelId
				if not args.change then return service:GetChannelPreferenceAsync(user, channel, game.PlaceId).Name end
				service:CreateOrUpdateChannelPreferenceAsync(user, channel, game.PlaceId, Enum.AnnotationChannelContentPreference[args.change])
			else
				if not args.change then return service:GetPlacePreferenceAsync(user, game.PlaceId).Name end
				service:CreateOrUpdatePlacePreferenceAsync(user, Enum.AnnotationPlaceContentPreference[args.change], game.PlaceId)
			end
		end)
		send(request, '{"Cloud":200}', false, H:JSONEncode({preference = args.preference, value = ok and value or nil}))
		return
	end
	if args.begin or args.point then
		local result = {annotationPlacement = args.begin or args.placement}
		local ok = pcall(function()
			if args.begin then
				closeThread()
				beginPlacement(service, args.begin)
			elseif placement and placement.token == args.placement then
				result.draft = place(placement, args.point)
				result.miss = not result.draft
			end
		end)
		if not ok then
			stopPlacement(false)
			result.cancelled = true
		end
		send(request, '{"Cloud":200}', false, H:JSONEncode(result))
		return
	end
	if args.visible ~= nil then
		service.AnnotationsVisible = args.visible
		send(request, '{"Cloud":200}', false, "{}")
		return
	end
	if args.action then
		local ok = pcall(mutate, service, args)
		if not ok then
			if placement then placement.pending = false end
			if requestListener then requestListener:Disconnect() end
			requestListener = nil
			cloudEvent({annotationResult = args.token, status = "ErrorInternalFailure"})
		end
		send(request, '{"Cloud":200}', false, "{}")
		return
	end
	-- Opening or closing just the list does not own the active cursor.
	if not placement or args.close or args.name then closeThread() end
	if args.close or args.unsubscribe then
		if args.unsubscribe and unwatch then unwatch() end
		if args.close then service.Selected = nil end
		send(request, '{"Cloud":200}', false, "{}")
		return
	end
	if args.name then
		local thread = service:FindFirstChild(args.name)
		if thread then
			watchThread(service, thread)
			unfollow = follow(thread, args.projection, args.SingleClick)
		end
		local current = listeners
		local zoom = args.zoom and thread and thread.Adornee ~= nil
		if zoom then zoomTo(thread) end
		if thread and listeners == current then service.Selected = thread end
		local selected = service.Selected
		send(request, '{"Cloud":200}', false, H:JSONEncode({
			selected = selected and selected.Name, annotationZoom = zoom, maxLength = flagInt("AnnotationsMaxTextLength", 512),
			reporting = canReport(),
		}))
		return
	end
	if unwatch then unwatch() end
	local threads = watchList(service, args.watch)
	send(request, '{"Cloud":200}', false, H:JSONEncode({ threads = threads, visible = service.AnnotationsVisible }))
end)
