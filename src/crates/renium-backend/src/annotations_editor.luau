-- AnnotationsEditor keeps saved notes in the edit DataModel, separate from cloud comments.
local session
local function disconnect()
	if session then
		for _, listener in session.listeners do listener:Disconnect() end
		table.clear(session.listeners)
		if session.layer then session.layer:Destroy() end
		session.layer, session.tip, session.project = nil, nil, nil
		session.draftPin, session.projectDraft = nil, nil
	end
end

local function folder(storage)
	local root
	for _, child in storage:GetChildren() do
		if child.Name ~= "RBX_ANNOTATIONS" then continue end
		if not child:IsA("Folder") or child:GetAttribute("owner") ~= "AnnotationsEditor"
			or child:GetAttribute("schemaVersion") ~= 1 then
			return nil, "RBX_ANNOTATIONS is already used by another system. Rename it and try again."
		end
		if root then return nil, "Multiple annotation folders exist. Keep one RBX_ANNOTATIONS folder and try again." end
		root = child
	end
	return root
end

local function visibleSurface(origin, direction)
	local params = RaycastParams.new()
	params.CollisionGroup = "StudioSelectable"
	params.BruteForceAllSlow = true
	while true do
		local hit = workspace:Raycast(origin, direction * 10000, params)
		if not hit or hit.Instance:IsA("Terrain") or hit.Instance.Transparency < 1 then return hit end
		params:AddToFilter(hit.Instance)
	end
end

local function moveToNote(note)
	local view = H:JSONDecode(note:GetAttribute("view")).camera
	local camera = workspace.CurrentCamera
	if not view or not camera then return end
	local transform = CFrame.new(table.unpack(view.transform))
	local hit = visibleSurface(transform.Position, transform.LookVector)
	camera.CFrame = transform
	camera.Focus = CFrame.new(transform.Position + transform.LookVector * (hit and hit.Distance or 100))
	camera.FieldOfView = view.fieldOfView
end

local function targetName(ref)
	assert(ref:IsA("ObjectValue"))
	local a = ref:GetAttributes()
	assert(type(a.name) == "string" and type(a.className) == "string" and type(a.path) == "string")
	return a.name
end

local function contextLabel(note)
	local labels = {}
	for _, child in note:GetChildren() do
		if not child:IsA("Configuration") then continue end
		local kind = child:GetAttribute("kind")
		if kind == "selection" then
			assert(child.Targets:IsA("Folder"))
			local targets = child.Targets:GetChildren()
			for _, ref in targets do targetName(ref) end
			labels[1] = tostring(#targets) .. (if #targets == 1 then " object selected" else " objects selected")
		elseif kind == "comment" then
			local hit = H:JSONDecode(child:GetAttribute("context")).hit
			labels[2] = if hit then "Comment on " .. targetName(child.HitTarget) else "Comment in empty space"
		elseif kind == "pen" then
			local count = #H:JSONDecode(child:GetAttribute("context")).strokes
			labels[3] = tostring(count) .. (if count == 1 then " drawing stroke" else " drawing strokes")
		end
	end
	local parts = {}
	for i = 1, 3 do if labels[i] then table.insert(parts, labels[i]) end end
	return table.concat(parts, " · ")
end

local function readNote(note)
	local a = note:GetAttributes()
	assert(a.schemaVersion == 1 and type(a.id) == "string" and type(a.prompt) == "string"
		and type(a.status) == "string" and type(a.captureMode) == "string"
		and type(a.timestamp) == "number" and type(a.userId) == "number" and type(a.placeId) == "number")
	local anchor = H:JSONDecode(a.anchor)
	if anchor.kind == "world" then assert(note.AnchorTarget:IsA("ObjectValue")) end
	H:JSONDecode(a.view)
	local time = if type(a.modifiedTimestamp) == "number" then a.modifiedTimestamp else a.timestamp
	return {
		id = a.id, prompt = a.prompt, preview = (a.prompt:gsub("%s*[\r\n]+%s*", " ")),
		done = a.status == "done", modified = time, context = contextLabel(note),
		date = DateTime.fromUnixTimestampMillis(time):FormatLocalTime("LT MMM D", Studio.StudioLocaleId or "en-us"),
	}
end

local function anchorFor(note)
	local a = H:JSONDecode(note:GetAttribute("anchor"))
	local p, offset = a.position, a.localPosition
	if a.kind == "world" then
		local part = note.AnchorTarget.Value
		return Vector3.new(p.x, p.y, p.z), part and part:IsA("BasePart") and part,
			offset and Vector3.new(offset.x, offset.y, offset.z)
	end
	local view = H:JSONDecode(note:GetAttribute("view"))
	if not view.camera then return Vector2.new(p.x, p.y) end
	local frame = CFrame.new(table.unpack(view.camera.transform))
	local tan = math.tan(math.rad(view.camera.fieldOfView) / 2)
	local direction = frame:VectorToWorldSpace(Vector3.new(
		(2 * p.x - 1) * tan * view.viewport.x / view.viewport.y, (1 - 2 * p.y) * tan, -1
	).Unit)
	local hit = visibleSurface(frame.Position, direction)
	if not hit then return frame.Position + direction * 100 end
	local part = hit.Instance
	return hit.Position, part, not part:IsA("Terrain") and part.CFrame:PointToObjectSpace(hit.Position)
end

local function marker(s, note, row)
	local function shape(parent, class, x, y, w, h, color, radius)
		local node = Instance.new(class)
		node.BorderSizePixel, node.BackgroundColor3 = 0, color
		node.AnchorPoint, node.Position = Vector2.new(0.5, 0.5), UDim2.fromScale(x, y)
		node.Size, node.Parent = UDim2.fromScale(w, h), parent
		Instance.new("UICorner", node).CornerRadius = UDim.new(radius or 0.5, 0)
		return node
	end
	local white = Color3.new(1, 1, 1)
	local pin = shape(s.layer, "ImageButton", 0, 0, 0, 0, white)
	pin.Name = if note then "AnnotationsSavedMarker" else "AnnotationsDraftMarker"
	pin.AutoButtonColor = false
	pin.Size, pin.AnchorPoint = UDim2.fromOffset(32, 32), Vector2.new(0, 1)
	pin.UICorner.BottomLeftRadius = UDim.new(0, 4)
	local face = shape(pin, "Frame", 0.5, 0.5, 0.72, 0.72, Color3.fromRGB(103, 151, 244))
	face.ClipsDescendants = true
	shape(face, "Frame", 0.5, 0.9, 0.65, 0.4, Color3.fromRGB(71, 139, 94))
	local head = shape(face, "Frame", 0.5, 0.48, 0.65, 0.65, Color3.fromRGB(250, 215, 99), 0.25)
	for _, x in {0.33, 0.67} do shape(head, "Frame", x, 0.42, 0.13, 0.13, Color3.fromRGB(38, 43, 50)) end
	if row.done then
		pin.BackgroundTransparency = 0.45
		for _, node in pin:GetDescendants() do
			if node:IsA("Frame") then node.BackgroundTransparency = 0.45 end
		end
		local badge = shape(pin, "TextLabel", 0.9, 0.1, 0.5, 0.5, s.success)
		badge.Name, badge.Text, badge.TextColor3 = "AnnotationsResolvedBadge", "✓", s.emphasis
		local border = Instance.new("UIStroke", badge)
		border.ApplyStrokeMode, border.Color, border.Thickness = Enum.ApplyStrokeMode.Border, white, 2
	end
	local focus = Instance.new("UIStroke", pin)
	focus.Enabled, focus.Thickness, focus.Color = false, 2, s.accent
	pin.MouseEnter:Connect(function()
		if (note and s.active == note) or (s.ink and s.ink.stroke) then return end
		local tip = s.tip
		tip.Text = (if row.done then "✓  " else "") .. row.preview
		tip.Parent, tip.Visible = pin, true
	end)
	pin.MouseLeave:Connect(function()
		if s.tip and s.tip.Parent == pin then s.tip.Visible = false end
	end)
	if note then
		pin.Activated:Connect(function()
			if s.active ~= note then cloudEvent({annotationEditor = {token = s.token, openNote = row.id}}) end
		end)
	else
		pin.Active = false
	end
	return pin
end

-- Cache raycasts and local offsets. Camera motion only projects visible categories.
local function watchPins(s, rows, watch)
	if #rows == 0 and not s.draft then return end
	local camera = workspace.CurrentCamera
	watch(workspace:GetPropertyChangedSignal("CurrentCamera"))
	if not camera then return end
	local layer = Instance.new("ScreenGui")
	layer.Name, layer.IgnoreGuiInset, layer.ResetOnSpawn = "AnnotationsSavedPins", true, false
	layer.Enabled = not s.saving
	layer.DisplayOrder, layer.Parent = 2, game:GetService("CoreGui")
	local tip = Instance.new("TextLabel", layer)
	tip.AnchorPoint, tip.Position = Vector2.new(0, 0.5), UDim2.new(1, 8, 0.5, 0)
	tip.Size, tip.AutomaticSize, tip.TextWrapped = UDim2.fromOffset(0, 0), Enum.AutomaticSize.XY, true
	tip.BackgroundColor3, tip.TextColor3, tip.Visible = s.surface, s.emphasis, false
	Instance.new("UISizeConstraint", tip).MaxSize = Vector2.new(320, math.huge)
	local markers = {}
	s.layer, s.tip = layer, tip
	local function project(m)
		local draft = m == s.draft
		local open = not draft and s.active == m.note
		local show = draft or open or (s.pins and m.row.done == s.resolved)
		local pos = m.position
		if draft and not pos then
			local size, pad = camera.ViewportSize, s.inset
			local p = if m.size then m.mouse / m.size * size else m.mouse
			pos = Vector2.new(math.clamp(p.X, pad, math.max(pad, size.X - 32 - pad)),
				math.clamp(p.Y, 32 + pad, math.max(32 + pad, size.Y - s.bottom)))
			m.projected = pos
		elseif show then
			if typeof(pos) == "Vector2" then
				pos *= camera.ViewportSize
			else
				if m.offset and m.part and m.part:IsDescendantOf(workspace) then
					pos = m.part.CFrame:PointToWorldSpace(m.offset)
				end
				pos, show = camera:WorldToViewportPoint(pos)
			end
		end
		if draft then
			local pin = s.draftPin or marker(s, nil, {preview = "New note"})
			s.draftPin = pin
			local point = show and UDim2.fromOffset(pos.X, pos.Y)
			if m.last == point then return end
			m.last, pin.Visible = point, show
			if show then pin.Position = point end
			local x, y = handlers._share(pos)
			cloudEvent({annotationEditor = {token = s.token, anchor = "", hidden = not show, x = x, y = y}})
			return
		end
        local point = show and UDim2.fromOffset(pos.X, pos.Y)
        if not open then
            m.openPoint = nil
        elseif point ~= m.openPoint then
            m.openPoint = point
            local x, y = handlers._share(pos)
            cloudEvent({annotationEditor = {token = s.token, anchor = m.row.id, hidden = not show, x = x, y = y}})
        end
        if not show then
            if m.pin and m.pin.Visible then m.pin.Visible = false end
			return
		end
		local pin = m.pin or marker(s, m.note, m.row)
		m.pin = pin
        if point ~= pin.Position then pin.Position = point end
		if not pin.Visible then pin.Visible = true end
		if open ~= pin.UIStroke.Enabled then
			pin.UIStroke.Enabled = open
			if tip.Parent == pin then tip.Visible = false end
        end
	end
	for _, row in rows do
		local note = s.notes[row.id]
		local ok, position, part, offset = pcall(anchorFor, note)
		if not ok then continue end
		local m = {note = note, row = row, position = position, part = part, offset = offset}
		table.insert(markers, m)
		if part and offset then
			local function moved() project(m) end
			watch(part:GetPropertyChangedSignal("CFrame"), moved)
			watch(part.AncestryChanged, moved)
		end
	end
	s.project = function()
		for _, m in markers do project(m) end
	end
	s.projectDraft = function()
		if s.draft then project(s.draft) end
	end
	local function moved()
		if s.layer == layer and (s.pins or s.active) then s.project() end
		if s.layer == layer and s.draft then project(s.draft) end
	end
	for _, key in {"CFrame", "ViewportSize", "FieldOfView"} do
		watch(camera:GetPropertyChangedSignal(key), moved)
	end
	s.project()
	if s.draft then
		s.draft.last = nil
		s.projectDraft()
	end
end

local function refresh(s)
	if session ~= s then return end
	disconnect()
	s.pending = false
	local function changed()
		if s.pending then return end
		s.pending = true
		task.defer(refresh, s)
	end
	local function watch(signal, callback)
		table.insert(s.listeners, signal:Connect(callback or changed))
	end
	local function rootChanged(child)
		if child.Name == "RBX_ANNOTATIONS" then changed() end
	end
	watch(s.storage.ChildAdded, rootChanged)
	watch(s.storage.ChildRemoved, rootChanged)
	local root, rows = folder(s.storage), {}
	s.notes = {}
	if root then
		watch(root.ChildAdded)
		watch(root.ChildRemoved)
		for _, note in root:GetChildren() do
			if not note:IsA("Configuration") then continue end
			watch(note.AttributeChanged)
			local ok, row = pcall(readNote, note)
			if ok then
				s.notes[row.id] = note
				table.insert(rows, row)
			end
		end
	end
	if s.active and s.notes[s.active:GetAttribute("id")] ~= s.active then s.hide() end
	-- NotesList.isNewer is the final order, superseding NoteStore's creation order.
	table.sort(rows, function(a, b)
		return if a.modified == b.modified then a.id > b.id else a.modified > b.modified
	end)
	cloudEvent({annotationEditor = {token = s.token, rows = rows}})
	watchPins(s, rows, watch)
end

local function holdCamera(camera, invalid)
	local pose, focus, mode = camera.CFrame, camera.Focus, camera.CameraType
	local size, fov, axis = camera.ViewportSize, camera.FieldOfView, camera.FieldOfViewMode
	local connections = {}
	local function hold()
		if not connections then return end
		if workspace.CurrentCamera ~= camera or size ~= camera.ViewportSize or camera.FieldOfViewMode ~= axis
			or math.abs(camera.FieldOfView - fov) >= 0.001 then
			invalid()
		elseif camera.CameraType ~= Enum.CameraType.Scriptable or camera.CFrame ~= pose or camera.Focus ~= focus then
			camera.CameraType, camera.CFrame, camera.Focus = Enum.CameraType.Scriptable, pose, focus
		end
	end
	camera.CameraType = Enum.CameraType.Scriptable
	for _, prop in {"CFrame", "Focus", "CameraType", "FieldOfView", "FieldOfViewMode", "ViewportSize"} do
		table.insert(connections, camera:GetPropertyChangedSignal(prop):Connect(hold))
	end
	table.insert(connections, workspace:GetPropertyChangedSignal("CurrentCamera"):Connect(hold))
	return function()
		for _, listener in connections do listener:Disconnect() end
		connections = nil
		camera.CameraType = mode
	end
end

local function closeInk(s)
	local ink = s.ink
	if not ink then return end
	s.ink = nil
	ink.release()
	ink.gui:Destroy()
	ink.image:Destroy()
end

local function stopSelection(s)
	if s.selection then s.selection:Disconnect() end
	if s.ancestry then s.ancestry:Disconnect() end
	s.selection, s.ancestry = nil, nil
end

local function syncDraft(s)
	if s.draftMoved then
		s.draftMoved:Disconnect()
		s.draftAncestry:Disconnect()
		s.draftMoved, s.draftAncestry = nil, nil
	end
	local draft = s.draft
	if not draft then
		if s.draftPin then
			if s.tip.Parent == s.draftPin then s.tip.Visible, s.tip.Parent = false, s.layer end
			s.draftPin:Destroy()
			s.draftPin = nil
			if not next(s.notes) then refresh(s) end
		end
		return
	end
	if draft.part and not draft.part:IsA("Terrain") then
		local function moved() if s.projectDraft then s.projectDraft() end end
		s.draftMoved = draft.part:GetPropertyChangedSignal("CFrame"):Connect(moved)
		s.draftAncestry = draft.part.AncestryChanged:Connect(moved)
	end
	if s.projectDraft then s.projectDraft() else refresh(s) end
end

local function stopCapture(s)
	if not s then return end
	if s.hide then s.hide() end
	if s.abortScreenshot then s.abortScreenshot() end
	if s.abortSave then s.abortSave() end
	closeInk(s)
	stopSelection(s)
	s.captures, s.draft = nil, nil
	syncDraft(s)
end

-- NoteDraft retains capture order on replacement. A comment overrides the first anchor.
local function updateCapture(s, kind, value, label)
	local list = s.captures or {}
	local index = #list + 1
	for i, item in list do
		if item.kind == kind then index = i; break end
	end
	if value then
		value.kind, value.label = kind, label
		list[index] = value
	elseif list[index] then
		table.remove(list, index)
	else
		return
	end
	local labels, anchor, objects, strokes = {}, list[1]
	for i, item in list do
		labels[i] = item.label
		if item.comment then anchor = item end
		objects, strokes = objects or item.objects, strokes or item.strokes
	end
	local draft = anchor and table.clone(anchor)
	if draft then draft.objects, draft.strokes = objects, strokes end
	s.captures, s.draft = list, draft
	cloudEvent({annotationEditor = {token = s.token, tool = s.tool, context = table.concat(labels, " · ")}})
	syncDraft(s)
end

local function point(v)
	return {x = v.X, y = v.Y, z = v.Z}
end

-- InkRenderer.append touches only the segment bounds. For overlapping strokes
-- of the same colour, preserve the higher coverage at each pixel.
local function segment(ink, from, to, stroke)
	local size, radius = ink.image.Size, stroke.width * ink.scale / 2
	local c = stroke.color
	local rgb = math.round(c[1] * 255) + math.round(c[2] * 255) * 256 + math.round(c[3] * 255) * 65536
	local a = Vector2.new(from.x, from.y) * size
	local b = Vector2.new(to.x, to.y) * size
	local d, margin = b - a, Vector2.one * (radius + 0.5)
	local lo, hi = a:Min(b) - margin, a:Max(b) + margin
	local x, y = math.max(0, math.floor(lo.X)), math.max(0, math.floor(lo.Y))
	local right, bottom = math.min(size.X - 1, math.ceil(hi.X)), math.min(size.Y - 1, math.ceil(hi.Y))
	if x > right or y > bottom then return end
	local origin, region = Vector2.new(x, y), Vector2.new(right - x + 1, bottom - y + 1)
	local pixels = ink.image:ReadPixelsBuffer(origin, region)
	local len = d:Dot(d)
	for j = y, bottom do
		for i = x, right do
			local center = Vector2.new(i + 0.5, j + 0.5)
			local t = if len > 0 then math.clamp((center - a):Dot(d) / len, 0, 1) else 0
			local alpha = math.round(255 * math.clamp(radius + 0.5 - (center - (a + d * t)).Magnitude, 0, 1))
			local offset = ((j - y) * region.X + i - x) * 4
			if alpha > buffer.readu8(pixels, offset + 3) then
				buffer.writeu32(pixels, offset, rgb + alpha * 0x1000000)
			end
		end
	end
	ink.image:WritePixelsBuffer(origin, region, pixels)
end

local function replay(ink, strokes)
	for _, stroke in strokes do
		for i, p in stroke.points do segment(ink, stroke.points[math.max(1, i - 1)], p, stroke) end
	end
end

local function canvasFor(size)
	local scale = math.min(1, 1024 / math.max(size.X, size.Y))
	local image = game:GetService("AssetService"):CreateEditableImage({
		Size = Vector2.new(math.max(1, math.floor(size.X * scale)), math.max(1, math.floor(size.Y * scale))),
	})
	if not image then return end
	local gui, canvas = Instance.new("ScreenGui"), Instance.new("ImageLabel")
	gui.Name, gui.IgnoreGuiInset, gui.ResetOnSpawn = "AnnotationsEditor", true, false
	canvas.Name, canvas.BackgroundTransparency, canvas.Size = "DrawingCanvas", 1, UDim2.fromScale(1, 1)
	canvas.ImageContent, canvas.Parent = Content.fromObject(image), gui
	gui.Parent = game:GetService("CoreGui")
	return {image = image, gui = gui, canvas = canvas, size = size, scale = scale}
end

local function createInk(s, camera)
	local ink = canvasFor(camera.ViewportSize)
	if not ink then return end
	ink.strokes = {}
	s.ink = ink
	ink.release = holdCamera(camera, function()
		closeInk(s)
		updateCapture(s, "pen")
	end)
	return ink
end

local function draw(s, args)
	local ink = s.ink
	if args.ink == "begin" and not ink then ink = createInk(s, workspace.CurrentCamera) end
	if not ink then return end
	local strokes = ink.strokes
	if args.ink == "undo" then
		if ink.stroke or #strokes == 0 then return end
		table.remove(strokes)
		ink.image:DrawRectangle(Vector2.zero, ink.image.Size, Color3.new(), 1, Enum.ImageCombineType.Overwrite)
		replay(ink, strokes)
	else
		if args.ink == "begin" then
			ink.stroke = {id = H:GenerateGUID(false), color = {235/255, 40/255, 40/255}, width = 3, points = {}}
		end
		if not ink.stroke then return end
		local points = ink.stroke.points
		if args.at then
			local x, y = handlers._point(args.at[1], args.at[2], 1, 1)
			local p = {x = x / ink.size.X, y = y / ink.size.Y}
			segment(ink, points[#points] or p, p, ink.stroke)
			table.insert(points, p)
		end
		if args.ink ~= "finish" then return end
		table.insert(strokes, ink.stroke)
		ink.stroke = nil
	end
	local count = #strokes
	ink.canvas:SetAttribute("AnnotationsStrokeCount", count)
	if count > 0 then
		local points = strokes[count].points
		local last = points[#points]
		updateCapture(s, "pen", {strokes = strokes, size = ink.size, mouse = Vector2.new(last.x, last.y) * ink.size},
			tostring(count) .. (if count == 1 then " drawing stroke" else " drawing strokes"))
	else
		closeInk(s)
		updateCapture(s, "pen")
	end
end

local function commentAt(s, at)
	local camera = workspace.CurrentCamera
	if not camera then return end
	local mouse, size = Vector2.new(handlers._point(at[1], at[2], 1, 1)), camera.ViewportSize
	if mouse.X < 0 or mouse.Y < 0 or mouse.X >= size.X or mouse.Y >= size.Y then return end
	local ray = camera:ViewportPointToRay(mouse.X, mouse.Y)
	local hit = visibleSurface(ray.Origin, ray.Direction)
	local draft = {mouse = mouse, size = size, comment = {x = mouse.X / size.X, y = mouse.Y / size.Y}, hit = hit}
	if hit then
		draft.position = hit.Position
		draft.part = hit.Instance
		if not hit.Instance:IsA("Terrain") then draft.offset = hit.Instance.CFrame:PointToObjectSpace(hit.Position) end
	end
	local label = if hit then "Comment on " .. hit.Instance.Name else "Comment in empty space"
	updateCapture(s, "comment", draft, label)
end

local function selectionAnchor(objects, camera, mouse)
	local roots = {}
	for _, obj in objects do
		if (obj:IsA("BasePart") or obj:IsA("Model")) and obj:IsDescendantOf(workspace) then
			table.insert(roots, obj)
		end
	end
	local size = camera.ViewportSize
	if #roots == 0 then return end
	if mouse.X >= 0 and mouse.Y >= 0 and mouse.X < size.X and mouse.Y < size.Y then
		local params = RaycastParams.new()
		params.FilterType = Enum.RaycastFilterType.Include
		params.FilterDescendantsInstances = roots
		local ray = camera:ViewportPointToRay(mouse.X, mouse.Y)
		local hit = workspace:Raycast(ray.Origin, ray.Direction * 10000, params)
		if hit and not hit.Instance:IsA("Terrain") and hit.Instance.Transparency < 1 then
			return hit.Instance, hit.Position
		end
	else
		mouse = size / 2
	end
	local first, nearest, distance = nil, nil, math.huge
	for _, obj in roots do
		local part = obj
		if obj:IsA("Model") then part = obj.PrimaryPart or obj:FindFirstChildWhichIsA("BasePart", true) end
		if not part or part:IsA("Terrain") then continue end
		first = first or part
		local p, visible = camera:WorldToViewportPoint(part.Position)
		local d = (Vector2.new(p.X, p.Y) - mouse).Magnitude
		if visible and d < distance then nearest, distance = part, d end
	end
	local part = nearest or first
	return part, part and part.Position
end

local function selectTool(s)
	local selection = game:GetService("Selection")
	local function changed()
		if session ~= s or not s.selection or s.saving then return end
		local objects = selection:Get()
		local count = #objects
		if count == 0 and not s.draft then return end
		local mouse = game:GetService("UserInputService"):GetMouseLocation()
		local camera = workspace.CurrentCamera
		local part, position
		if count > 0 and camera then part, position = selectionAnchor(objects, camera, mouse) end
		if s.ancestry then s.ancestry:Disconnect() end
		s.ancestry = part and part.AncestryChanged:Connect(changed)
		if count == 0 then return updateCapture(s, "selection") end
		local offset = part and part.CFrame:PointToObjectSpace(position)
		updateCapture(s, "selection", {objects = objects, part = part, position = position, offset = offset, mouse = mouse},
			tostring(count) .. (if count == 1 then " object selected" else " objects selected"))
	end
	s.selection = selection.SelectionChanged:Connect(changed)
	changed()
end

-- InstanceReference uses server IDs first. A client can only supply an unambiguous path.
local zeroId = "00000000-0000-0000-0000-000000000000"
local function boundsOf(obj)
	if obj:IsA("Terrain") then return end
	if obj:IsA("BasePart") then return obj.CFrame, obj.Size end
	if obj:IsA("Model") then
		local cf, size = obj:GetBoundingBox()
		if size ~= Vector3.zero then return cf, size end
	end
end

local function targetFor(mode, obj, position)
	if mode == "edit" then return obj end
	local names, root, id = {}, obj, zeroId
	while root and root ~= game do
		table.insert(names, 1, root.Name)
		root = root.Parent
	end
	if obj and mode ~= "playClient" then
		local ok, value = pcall(function() return obj.UniqueId end)
		if ok then id = tostring(value) end
	end
	if obj and not position then
		local cf = boundsOf(obj)
		if cf then position = point(cf.Position) end
	end
	return {uniqueId = id, className = obj and obj.ClassName or "", names = root and names or {}, position = position}
end

local function resolve(target)
	if not target then return nil, "none" end
	if target.uniqueId ~= zeroId then
		local ok, obj = pcall(function()
			return game:GetService("UniqueIdLookupService"):GetInstanceByRfc4122String(target.uniqueId)
		end)
		if ok and obj and obj:IsDescendantOf(game) and obj.ClassName == target.className then
			return obj, "uniqueId"
		end
	end
	local obj = game
	for _, name in target.names do
		local match
		for _, child in obj:GetChildren() do
			if child.Name ~= name then continue end
			if match then return nil, "none" end
			match = child
		end
		if not match then return nil, "none" end
		obj = match
	end
	if obj == game or obj.ClassName ~= target.className then return nil, "none" end
	return obj, "path"
end

local function describe(obj)
	return {name = obj.Name, className = obj.ClassName, path = obj:GetFullName()}
end

-- Keep real references for edit captures. Only playtest records cross a JSON boundary.
local function capture(mode, draft, prompt, camera)
	local size, time = camera.ViewportSize, DateTime.now().UnixTimestampMillis
	local metadata = {
		schemaVersion = 1, id = H:GenerateGUID(false), prompt = prompt, status = "pending", timestamp = time,
		modifiedTimestamp = time, userId = Studio:GetUserId(), placeId = game.PlaceId, captureMode = mode,
		view = {viewport = {x = size.X, y = size.Y}, camera = {
			transform = {camera.CFrame:GetComponents()}, fieldOfView = camera.FieldOfView,
			fieldOfViewMode = camera.FieldOfViewMode.Name,
		}},
	}
	local tools, anchor = {}
	if draft.position then
		local part = draft.part
		local offset = draft.offset or (part and not part:IsA("Terrain") and part.CFrame:PointToObjectSpace(draft.position))
		metadata.anchor = {kind = "world", position = point(draft.position), localPosition = offset and point(offset) or nil}
		anchor = targetFor(mode, part, metadata.anchor.position)
	else
		local p = if draft.size then draft.mouse / draft.size else (draft.projected or draft.mouse) / size
		metadata.anchor = {kind = "screen", position = {x = p.X, y = p.Y}}
	end
	if draft.objects then
		local targets, refs = {}, {}
		for i, obj in draft.objects do
			targets[i], refs[i] = describe(obj), targetFor(mode, obj)
		end
		tools.selection = {context = {targets = targets}, targetReferences = refs}
	end
	if draft.comment then
		local comment, hit = {context = {point = draft.comment}}, draft.hit
		if hit then
			local info = describe(hit.Instance)
			info.position, info.normal = point(hit.Position), point(hit.Normal)
			info.localPosition = draft.offset and point(draft.offset)
			comment.context.hit = info
			comment.hitReference = targetFor(mode, hit.Instance, info.position)
		end
		tools.comment = comment
	end
	if draft.strokes then tools.pen = {strokes = draft.strokes} end
	return {metadata = metadata, anchor = anchor, toolContexts = tools}
end

local function buildNote(record, play)
	local a, tools = record.metadata, record.toolContexts
	assert(a.schemaVersion == 1 and (not play or a.captureMode == "playClient" or a.captureMode == "playServer"))
	local note, names = Instance.new("Configuration"), {}
	local function reference(parent, name, target, info)
		local ref = Instance.new("ObjectValue")
		ref.Name = name
		if play then
			local obj, by = resolve(target)
			ref.Value = obj
			ref:SetAttribute("playtestMatchedBy", by)
			local p = target and target.position
			if p then
				local world = Vector3.new(p.x, p.y, p.z)
				ref:SetAttribute("playtestMatchWorldPosition", world)
				if by == "path" then
					local cf, size = boundsOf(obj)
					if cf then
						local v, half = cf:PointToObjectSpace(world), size / 2 + Vector3.one * 0.5
						ref:SetAttribute("playtestMatchInPlace", math.abs(v.X) <= half.X and math.abs(v.Y) <= half.Y and math.abs(v.Z) <= half.Z)
					end
				end
			end
		else
			ref.Value = target
		end
		if info then
			ref:SetAttribute("name", info.name)
			ref:SetAttribute("className", info.className)
			ref:SetAttribute("path", info.path)
		end
		ref.Parent = parent
	end
	for _, key in {"schemaVersion", "id", "prompt", "status", "timestamp", "modifiedTimestamp", "userId",
		"placeId", "captureMode", "refinementReason", "screenshot"} do note:SetAttribute(key, a[key]) end
	note:SetAttribute("view", H:JSONEncode(a.view))
	note:SetAttribute("anchor", H:JSONEncode(a.anchor))
	if a.anchor.kind == "world" then reference(note, "AnchorTarget", record.anchor) end
	local function context(name, kind)
		local child = Instance.new("Configuration")
		child.Name = name
		child:SetAttribute("kind", kind)
		child.Parent = note
		table.insert(names, name)
		return child
	end
	if tools.selection then
		local targets = Instance.new("Folder")
		targets.Name = "Targets"
		targets.Parent = context("Selection", "selection")
		for i, info in tools.selection.context.targets do
			reference(targets, tostring(i), tools.selection.targetReferences[i], info)
		end
	end
	if tools.comment then
		local child, data = context("Comment", "comment"), tools.comment.context
		local hit = data.hit
		if hit then
			reference(child, "HitTarget", tools.comment.hitReference, hit)
			child:SetAttribute("context", H:JSONEncode({point = data.point, hit = {
				position = hit.position, normal = hit.normal, localPosition = hit.localPosition,
			}}))
		else
			child:SetAttribute("context", '{"point":' .. H:JSONEncode(data.point) .. ',"hit":null}')
		end
	end
	if tools.pen then context("Drawing", "pen"):SetAttribute("context", H:JSONEncode(tools.pen)) end
	note.Name = table.concat(names, " + ") .. " - " .. a.userId .. " - " .. a.id:sub(1, 8)
	return note
end

local function persist(record, play)
	local tools = record.toolContexts
	if not (tools.selection or tools.comment or tools.pen) then return "The note has no annotation the editor supports." end
	local storage = game:GetService("ServerStorage")
	local root, err = folder(storage)
	if err then return err end
	local note = buildNote(record, play)
	local recording = History:TryBeginRecording("SaveAnnotation", "Save Annotation")
	if not recording then
		note:Destroy()
		return "Another Studio operation is in progress. Try saving again."
	end
	local ok = pcall(function()
		if not root then
			root = Instance.new("Folder")
			root.Name = "RBX_ANNOTATIONS"
			root:SetAttribute("owner", "AnnotationsEditor")
			root:SetAttribute("schemaVersion", 1)
			root.Parent = storage
		elseif play then
			for _, child in root:GetChildren() do
				if child:GetAttribute("id") == record.metadata.id then
					child.Parent = nil
					break
				end
			end
		end
		note.Parent = root
	end)
	History:FinishRecording(recording, if ok then Enum.FinishRecordingOperation.Commit else Enum.FinishRecordingOperation.Cancel)
	if not ok then
		note:Destroy()
		return "Could not save the annotation. Try again."
	end
end

local function decode(payload, kind)
	if type(payload) ~= "string" then return end
	local ok, message = pcall(H.JSONDecode, H, payload)
	if ok and type(message) == "table" and message.kind == kind and type(message.requestId) == "string" then
		return message
	end
end

-- Keep the Edit receiver only while the playtest editor is open.
local stopReceiving
local function listen()
	local service = game:GetService("PluginConnectionService")
	local test, bound = Enum.PluginConnectionTargetType.Test, {}
	local function bind(conn)
		if conn.Type ~= test or not conn.Connected or bound[conn] then return end
		local request = conn:BindToMessage(function(payload)
			local message = decode(payload, "saveNote")
			if not message or not bound[conn] then return end
			local ok, err = pcall(persist, message.note, true)
			pcall(conn.SendMessage, conn, H:JSONEncode({kind = "saveNoteReply", requestId = message.requestId,
				failure = if ok then err else "The note couldn't be read."}))
		end)
		local state
		local function release()
			request:Disconnect()
			state:Disconnect()
			bound[conn] = nil
		end
		bound[conn] = release
		state = conn:GetPropertyChangedSignal("Connected"):Connect(function()
			if not conn.Connected then release() end
		end)
	end
	local added = service.Connected:Connect(bind)
	stopReceiving = function()
		added:Disconnect()
		for _, release in bound do release() end
		stopReceiving = nil
	end
	for _, conn in service:GetPluginConnectionsOfType(test) do bind(conn) end
end

local function sendToEdit(s, record)
	local disconnected = "This playtest isn't connected to Edit, so the note can't be saved."
	local service = game:GetService("PluginConnectionService")
	local conn = service:GetPluginConnectionsOfType(Enum.PluginConnectionTargetType.Edit)[1]
	if not conn or not conn.Connected then return disconnected end
	local id = H:GenerateGUID(false)
	local payload = H:JSONEncode({kind = "saveNote", requestId = id, note = record})
	local pending, done, failure, keep = Instance.new("BindableEvent")
	local function finish(err, uncertain)
		if done then return end
		done, failure, keep = true, err, uncertain
		pending:Fire()
	end
	local listener = conn:BindToMessage(function(payload)
		local message = decode(payload, "saveNoteReply")
		if message and message.requestId == id and (message.failure == nil or type(message.failure) == "string") then
			finish(message.failure, false)
		end
	end)
	-- Edit may already have stored the screenshot when a reply is lost.
	s.abortSave = function() finish("Edit didn't confirm the note was saved. Try saving again.", true) end
	if not pcall(conn.SendMessage, conn, payload) then finish(disconnected, false) end
	if not done then
		local timer = task.delay(2, s.abortSave)
		pending.Event:Wait()
		if coroutine.status(timer) == "suspended" then task.cancel(timer) end
	end
	s.abortSave = nil
	listener:Disconnect()
	pending:Destroy()
	return failure, keep
end

-- Screenshot.captureAsync waits for two rendered frames. Race just the two
-- bounded waits against close and camera changes.
local function screenshot(s, camera)
	local captures = game:GetService("CaptureService")
	local pending = Instance.new("BindableEvent")
	local timer, finished, path, problem
	local function discard(location)
		pcall(captures.DeleteCapture, captures, location)
	end
	local function finish(location, err)
		if finished then
			if location then discard(location) end
			return
		end
		finished, path, problem = true, location, err
		pending:Fire()
	end
	local function fail()
		finish(nil, "Could not capture the screenshot. Try saving again.")
	end
	s.abortScreenshot = fail
	local release = not s.ink and holdCamera(camera, function()
		finish(nil, "The captured view changed. Try saving again.")
	end)
	local frames = 0
	local render
	render = Run.RenderStepped:Connect(function()
		frames += 1
		if frames ~= 2 or finished then return end
		render:Disconnect()
		task.cancel(timer)
		timer = task.delay(15, fail)
		local ok = pcall(captures.TakeScreenshotCaptureAsync, captures, function(result, image)
			if result ~= Enum.ScreenshotCaptureResult.Success or not image or image.FilePathString == "" then
				fail()
			else
				finish(image.FilePathString)
			end
		end, {UICaptureMode = Enum.UICaptureMode.All})
		if not ok then fail() end
	end)
	timer = task.delay(2, fail)
	pending.Event:Wait()
	if coroutine.status(timer) == "suspended" then task.cancel(timer) end
	render:Disconnect()
	if release then release() end
	s.abortScreenshot = nil
	pending:Destroy()
	return path, problem, discard
end

local function save(s, prompt)
	local camera = workspace.CurrentCamera
	if not camera or camera.ViewportSize.X <= 0 or camera.ViewportSize.Y <= 0 then
		return "The scene viewport is unavailable. Try saving again shortly."
	end
	local draft = s.draft
	local record = capture(s.mode, draft, prompt, camera)
	local path, err, discard, keep
	if draft.comment or draft.strokes then
		path, err, discard = screenshot(s, camera)
		record.metadata.screenshot = path
	end
	if not err and session == s and draft == s.draft then
		if s.readOnly then
			err, keep = sendToEdit(s, record)
		else
			err = persist(record, false)
		end
		if not err then
			stopCapture(s)
			return
		end
	end
	if not keep and path then discard(path) end
	return err or "The captured view changed. Try saving again."
end

-- SavedSelectionOutline and SavedDrawing exist only for the open note.
local function inspect(s, args)
	stopCapture(s)
	local note = s.notes[args.inspect]
	if not note then return end
	local root, listeners, ink = Instance.new("Folder"), {}
	root.Name, root.Parent = "AnnotationsSavedNote", game:GetService("CoreGui")
	s.active = note
	s.hide = function()
		s.active, s.hide = nil, nil
		for _, listener in listeners do listener:Disconnect() end
		root:Destroy()
		if ink then ink.image:Destroy() end
	end
	local drawing
	for _, child in note:GetChildren() do
		local kind = child:GetAttribute("kind")
		if kind == "pen" then
			drawing = child
		elseif kind == "selection" then
			for _, ref in child.Targets:GetChildren() do
				local target = ref:IsA("ObjectValue") and ref.Value
				if not target or not (target:IsA("BasePart") or target:IsA("Model")) then continue end
				local h = Instance.new("Highlight")
				h.Adornee, h.FillTransparency = target, 1
				h.OutlineColor = s.emphasis
				h.DepthMode, h.Parent = Enum.HighlightDepthMode.AlwaysOnTop, root
			end
		end
	end
	if args.zoom or drawing then moveToNote(note) end
	if not drawing then return end
	local view = H:JSONDecode(note:GetAttribute("view"))
	local saved, aspect = view.camera, view.viewport.x / view.viewport.y
	local frame = CFrame.new(table.unpack(saved.transform))
	local strokes = H:JSONDecode(drawing:GetAttribute("context")).strokes
	local camera
	local function update()
		if s.active ~= note then return end
		if not camera then
			if ink then ink.gui.Enabled = false end
			return
		end
		local now = camera.CFrame
		local visible = (now.Position - frame.Position).Magnitude < 0.01
			and now.LookVector:Dot(frame.LookVector) > 0.99999 and now.UpVector:Dot(frame.UpVector) > 0.99999
			and math.abs(camera.FieldOfView - saved.fieldOfView) < 0.01
			and camera.FieldOfViewMode.Name == saved.fieldOfViewMode
		local height = camera.ViewportSize.Y
		if visible and height > 0 and (not ink or ink.size.Y ~= height) then
			if ink then ink.gui:Destroy() ink.image:Destroy() end
			ink = canvasFor(Vector2.new(height * aspect, height))
			if not ink then return end
			ink.gui.Name, ink.gui.Parent = "AnnotationsSavedDrawing", root
			ink.canvas.AnchorPoint, ink.canvas.Position = Vector2.new(0.5, 0), UDim2.fromScale(0.5, 0)
			ink.canvas.Size = UDim2.new(0, ink.size.X, 1, 0)
			replay(ink, strokes)
		end
		if ink and ink.gui.Enabled ~= visible then ink.gui.Enabled = visible end
	end
	local function bind()
		if s.active ~= note then return end
		for i = #listeners, 2, -1 do table.remove(listeners):Disconnect() end
		camera = workspace.CurrentCamera
		if camera then
			for _, key in {"CFrame", "FieldOfView", "FieldOfViewMode", "ViewportSize"} do
				table.insert(listeners, camera:GetPropertyChangedSignal(key):Connect(update))
			end
		end
		update()
	end
	listeners[1] = workspace:GetPropertyChangedSignal("CurrentCamera"):Connect(bind)
	bind()
end

local function change(s, args)
	local root, err = folder(s.storage)
	if err then return err end
	local note
	if root then
		for _, child in root:GetChildren() do
			if child:IsA("Configuration") and child:GetAttribute("id") == args.id then note = child break end
		end
	end
	if not note then return "This note no longer exists." end
	local action = args.action
	if action == "Edit" and not string.find(args.prompt, "%S") then return end
	local recording = History:TryBeginRecording(action .. "Annotation", action .. " Annotation")
	if not recording then return "Another Studio operation is in progress. Try again." end
	local ok = pcall(function()
		if action == "Delete" then note.Parent = nil return end
		if action == "Edit" then
			note:SetAttribute("prompt", args.prompt)
		else
			assert(action == "Resolve" or action == "Reopen")
			note:SetAttribute("status", if action == "Resolve" then "done" else "pending")
		end
		note:SetAttribute("modifiedTimestamp", DateTime.now().UnixTimestampMillis)
	end)
	History:FinishRecording(recording, if ok then Enum.FinishRecordingOperation.Commit else Enum.FinishRecordingOperation.Cancel)
	if not ok then return "Could not change the annotation. Try again." end
end

local function flag(name)
	return select(2, pcall(game.GetFastFlag, game, name)) == true
end

local function annotationNotes(request, args)
	if args.listen ~= nil then
		if stopReceiving then stopReceiving() end
		if args.listen and Run:IsEdit() and flag("EnableAnnotationsEditor_Dev") and flag("AnnotationsEditorPlaytest_Dev") then
			listen()
		end
	elseif args.open then
		stopCapture(session)
		disconnect()
		session = nil
		local mode = if Run:IsEdit() then "edit" elseif Run:IsClient() then "playClient"
			elseif Run:IsServer() then "playServer" else nil
		if mode and flag("EnableAnnotationsEditor_Dev") and args.play == (mode ~= "edit")
			and (not args.play or (flag("AnnotationsEditorPlaytest_Dev")
				and (mode ~= "playServer" or game:GetEngineFeature("StudioPlayServerScreenshotCapture")))) then
			session = {token = request, storage = game:GetService("ServerStorage"), listeners = {}, readOnly = args.play,
				mode = mode, inset = args.inset, bottom = args.bottom,
				pins = true, resolved = false, success = Color3.new(table.unpack(args.success)),
				accent = Color3.new(table.unpack(args.accent)), emphasis = Color3.new(table.unpack(args.emphasis)),
				surface = Color3.new(table.unpack(args.surface))}
			refresh(session)
		else
			cloudEvent({annotationEditor = {token = request, closed = true}})
		end
	elseif session and session.token == args.token then
		if args.close then
			stopCapture(session)
			disconnect()
			session = nil
		elseif args.pins ~= nil then
			session.pins, session.resolved = args.pins, args.resolved
			if session.project then session.project() end
		elseif args.inspect ~= nil then
			local ok = pcall(inspect, session, args)
			if not ok and session.hide then session.hide() end
			if session.project then session.project() end
		else
			if session.readOnly and args.action and args.action ~= "Save" then return send(request, "null", false) end
			if args.tool then
				session.tool = args.tool
				if args.tool == "" or args.tool == "notes" then stopCapture(session) else stopSelection(session) end
				if args.tool == "select" then selectTool(session) end
				send(request, "null", false)
				return
			end
			if args.comment or args.ink then
				if args.ink then draw(session, args) else commentAt(session, args.comment) end
				return send(request, "null", false)
			end
			local err
			if args.action == "Save" then
				if not session.draft or not args.prompt:find("%S") then
					err = "Could not save the annotation. Try again."
				else
					session.saving = true
					if session.layer then session.layer.Enabled = false end
					local ok, problem = pcall(save, session, args.prompt)
					if not session or session.token ~= args.token then return send(request, "null", false) end
					session.saving = false
					if session.layer then session.layer.Enabled = true end
					err = if ok then problem else "Could not save the annotation. Try again."
				end
			elseif Run:IsEdit() then
				err = change(session, args)
			else
				return send(request, "null", false)
			end
			if not err and session.hide then
				session.hide()
				if session.project then session.project() end
			end
			cloudEvent({annotationEditor = {token = session.token, changed = not err, error = err}})
			if not err then return reply(request, "Committed", true) end
		end
	end
	send(request, "null", false)
end
serve("annotationNotes", annotationNotes)
serve("annotationPlayNotes", annotationNotes)
