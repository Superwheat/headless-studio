-- AssetQualityValidation/Bin/Asset. Retain engine meshes locally and create
-- adornments lazily for the selected row. Never dispose of a user's folder.
local visuals, generation = nil, 0
local function resetVisuals()
	generation += 1
	if not visuals then return end
	for _, part in visuals.parts do part:Destroy() end
	if visuals.folder and #visuals.folder:GetChildren() == 0 then visuals.folder:Destroy() end
	visuals = nil
end
if not api.test and plugin then plugin.Unloading:Connect(resetVisuals) end

local function meshInfo(root, dynamic, name)
	local base = if dynamic then root:FindFirstChild("Head", true)
		elseif root:IsA("Model") then root.PrimaryPart else root
	local frame = if base and base:IsA("BasePart") then base.CFrame else CFrame.identity
	name = name:gsub("_OuterCage$", ""):gsub("_InnerCage$", "")
	while name do
		local part = root:FindFirstChild(name, true)
		if part and part:IsA("BasePart") then
			if not part:IsA("MeshPart") then break end
			local scale = if part.MeshSize.Magnitude > 0 then part.Size / part.MeshSize else Vector3.one
			return if dynamic then frame else part.CFrame, scale
		end
		name = name:match("^(.*)_")
	end
	return frame, Vector3.one
end

local function newPart(name, frame, size, transparency)
	local part = Instance.new("Part")
	part.Name, part.CFrame, part.Size, part.Transparency = name, frame, size, transparency
	part.Anchored, part.CanCollide, part.CanQuery, part.CanTouch, part.Archivable = true, false, false, false, false
	return part
end

local rgb = Color3.fromRGB
local bad, wire = rgb(255, 64, 64), rgb(128, 128, 128)
local palette = { bad, rgb(64, 255, 64), rgb(64, 160, 255), rgb(255, 224, 64),
	rgb(224, 64, 255), rgb(64, 255, 224), rgb(255, 128, 32) }
local landmarks = { left_eye_landmark_positions = bad, right_eye_landmark_positions = palette[3],
	mouth_landmark_positions = rgb(64, 200, 64) }

local function adorn(part, class, frame, color, z)
	local a = Instance.new(class)
	a.Adornee, a.CFrame, a.Color3, a.ZIndex = part, frame, color, z
	a.AlwaysOnTop, a.Archivable, a.Parent = true, false, part
	return a
end
local function point(part, p, color, radius, scale)
	if type(p) == "table" then p = Vector3.new(p.x or p.X or 0, p.y or p.Y or 0, p.z or p.Z or 0) end
	if typeof(p) == "Vector3" then
		adorn(part, "SphereHandleAdornment", CFrame.new(p * scale), color, 2).Radius = radius
	end
end

local function shapes(part, data, color, scale)
	local count = 0
	for _, shape in data.values do
		if count >= 256 then
			warn(("[AssetQualityValidation] drawing only the first %d of %d %s"):format(count, #data.values, data.type))
			break
		end
		if type(shape) ~= "table" or typeof(shape.center) ~= "Vector3" then continue end
		local size = if data.type == "boxes" then shape.size
			elseif data.type == "spheres" and type(shape.radius) == "number" then Vector3.one * (shape.radius * 2)
			elseif data.type == "ellipsoids" and typeof(shape.radii) == "Vector3" then shape.radii * 2 else nil
		if typeof(size) ~= "Vector3" then continue end
		local volume = newPart(data.type, part.CFrame * CFrame.new(shape.center * scale), size * scale, 0.7)
		volume.Color, volume.Material, volume.CastShadow, volume.Locked = color, Enum.Material.SmoothPlastic, false, true
		if data.type ~= "boxes" then
			local mesh = Instance.new("SpecialMesh")
			mesh.MeshType, mesh.Parent = Enum.MeshType.Sphere, volume
		end
		volume.Parent = part
		count += 1
	end
end

local function heatmap(v, part, mesh, faces)
	local green, yellow = landmarks.mouth_landmark_positions, palette[4]
	local stops = { green, green:Lerp(yellow, 2/3), yellow:Lerp(bad, 1/3), bad }
	local colors = {}
	for _, face in faces do
		local bin = face[5] + 1
		local id = colors[bin] or mesh:AddColor(stops[bin], 1)
		colors[bin] = id
		mesh:SetFaceColors(face[4], { id, id, id })
	end
	local image = game:GetService("AssetService"):CreateMeshPartAsync(Content.fromObject(mesh))
	if visuals ~= v then image:Destroy() return end
	image.Name, image.CFrame = part.Name .. "_Heatmap", part.CFrame
	image.Anchored, image.CanCollide, image.CanQuery, image.CanTouch, image.Archivable = true, false, false, false, false
	image.Parent = part
end

local function wireframe(part, ref, indices, kind, scale)
	local mesh = ref.editableMesh
	local ids = if kind == "faces" then ref.faceIds else ref.vertexIds
	local marked, faces = {}, {}
	for _, index in indices do
		local id = ids and ids[index + 1]
		if not id then continue end
		table.insert(marked, id)
		if kind ~= "faces" then point(part, mesh:GetPosition(id), bad, 0.012, scale) end
	end
	for _, face in mesh:GetFaces() do
		local ok, vertices = pcall(mesh.GetFaceVertices, mesh, face)
		if ok and vertices then
			vertices[4] = face
			table.insert(faces, vertices)
		end
	end
	local normal, errors = api.validationEdges(faces, marked, kind)
	for pass, edges in { normal, errors } do
		for i = 1, #edges, 2 do
			local p, q = mesh:GetPosition(edges[i]) * scale, mesh:GetPosition(edges[i + 1]) * scale
			local length = (q - p).Magnitude
			if length > 0 then
				local line = adorn(part, "LineHandleAdornment", CFrame.new(Vector3.zero, (q - p).Unit) + p,
					if pass == 1 then wire else bad, 1)
				line.Length, line.Thickness = length, 2
			end
		end
	end
	if kind == "incident" then
		local v = visuals
		task.spawn(function()
			local ok, err = pcall(heatmap, v, part, mesh, faces)
			if not ok and visuals == v then warn("[AssetQualityValidation] FaceColorHeatmap failed:", err) end
		end)
	end
end

local function showOverlay(plan)
	local v = visuals
	if not v then return end
	for _, part in v.parts do part.Parent = nil end
	if not plan or not v.root.Parent then return end
	local function show(key, name, frame, build)
		local part = v.parts[key]
		if not part then
			part = newPart(name, frame, Vector3.new(0.01, 0.01, 0.01), 1)
			v.parts[key] = part
			local ok, err = pcall(build, part)
			if not ok then warn("[AssetQualityValidation]", err) end
		end
		local folder = v.root:FindFirstChild("UGC_Validation")
		if not folder then
			folder = Instance.new("Folder")
			folder.Name, folder.Archivable, folder.Parent = "UGC_Validation", false, v.root
			v.folder = folder
		end
		part.Parent = folder
	end
	local entry = v.entries[plan.index]
	if entry then
		show(plan.index, plan.measure, CFrame.identity, function(part)
			local mesh = entry.instance3DMesh
			wireframe(part, { editableMesh = mesh, vertexIds = mesh:GetVertices() },
				entry.instanceVisualizationData, "incident", Vector3.one)
		end)
		return
	end
	local sets = v.measurements[plan.measure] or {}
	local function render(name, data, plan, related)
		local frame, scale = meshInfo(v.root, v.dynamic, name)
		local key = name .. "_" .. plan.suffix
		local ref = v.refs[name]
		local drawn = false
		local function draw(suffix, build)
			drawn = true
			show(suffix, suffix, frame, build)
		end
		local function points(part, set, color, radius)
			for _, p in set.values do point(part, p, color, radius, if v.shapes then scale else Vector3.one) end
		end
		if plan.kind == "landmarks" then
			for _, colored in { true, false } do
				if plan.index and colored ~= plan.failure then continue end
				draw(key .. (if colored then "_Colored" else "_Gray"), function(part)
					for label, set in data do
						if type(set) == "table" and set.type == "points" and set.values then
							points(part, set, landmarks[label] or bad, if colored then 0.02 else 0.012)
						end
					end
				end)
			end
		elseif plan.kind == "generic" then
			local n, markers, volumes = 0, {}, {}
			for _, set in data do
				if type(set) ~= "table" then continue end
				if set.type == "vertices" and ref and ref.editableMesh then
					draw(name .. "_Vertices", function(part) wireframe(part, ref, set.indices or {}, "vertices", scale) end)
				end
				if not set.values then continue end
				local color = palette[n % #palette + 1]
				if set.type == "points" then
					n += 1
					table.insert(markers, { set, color })
				elseif not related and v.shapes and (set.type == "boxes" or set.type == "spheres" or set.type == "ellipsoids") then
					n += 1
					table.insert(volumes, { set, color })
				end
			end
			if #markers > 0 then
				draw(name, function(part)
					for _, pair in markers do points(part, pair[1], pair[2], 0.02) end
				end)
			end
			if #volumes > 0 then
				draw(name .. "_ShapeVolumes_" .. plan.measure, function(part)
					for _, pair in volumes do shapes(part, pair[1], pair[2], scale) end
				end)
			end
		else
			local indices, markers = {}, {}
			for _, set in data do
				if type(set) ~= "table" then continue end
				if set.type == plan.kind and set.indices then
					for _, i in set.indices do table.insert(indices, i) end
				elseif plan.suffix == "DegenTriangles" and set.type == "points" and set.values and #set.values > 0 then
					table.insert(markers, set)
				end
			end
			local wireframeNeeded = ref and ref.editableMesh and (#indices > 0 or plan.suffix == "CageRelevancy")
			if wireframeNeeded or #markers > 0 then
				draw(key, function(part)
					if wireframeNeeded then wireframe(part, ref, indices, plan.kind, scale) end
					for _, set in markers do points(part, set, bad, 0.012) end
				end)
			end
		end
		return drawn
	end
	local function showMesh(name, data)
		local drawn = render(name, data, plan)
		for _, other in plan.related or {} do
			local set = v.measurements[other.measure][name]
			if set and render(name, set, other, true) then drawn = true end
		end
		return drawn
	end
	if plan.mesh and sets[plan.mesh] and showMesh(plan.mesh, sets[plan.mesh]) then return end
	if not next(sets) and plan.kind ~= "generic" then
		for name in v.refs do showMesh(name, {}) end
	else
		for name, data in sets do showMesh(name, data) end
	end
end
