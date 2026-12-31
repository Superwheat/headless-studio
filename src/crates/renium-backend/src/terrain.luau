--!optimize 2
-- Edit VM service bindings for the native Terrain Editor.
local function installTerrain(api, serve, reply, record, H, colorMapPixels)
	local regionVisual, terrainClipboard, slotChanged
	local terrainImages = {}
	pcall(game.DefineFastFlag, game, "TerrainPaletteViewSort", false)
	pcall(game.DefineFastFlag, game, "TerrainPaletteRemoveWaterMaterial", false)
	pcall(game.DefineFastFlag, game, "TerrainPaletteSolidMaterialSlot1", false)
	pcall(game.DefineFastFlag, game, "TerrainPaletteUseMaterialFrameworkPreview", false)
	pcall(game.DefineFastInt, game, "TerrainEditorMaxImportVolumeMegaVoxels", 256)
	local pickerName = "RBX_MATERIAL_PICKER_SETTINGS"

	local function recentSlots(config, picked)
		if not config or not config:IsA("Configuration") then return {} end
		local ok, list = pcall(H.JSONDecode, H, config:GetAttribute("RecentlyUsedTerrainSlots") or "[]")
		local recent, seen = {}, {}
		if ok and type(list) == "table" then
			for _, i in list do
				if type(i) == "number" and i%1 == 0 and i >= 0 and i < 64 and i ~= picked and not seen[i] then
					table.insert(recent, i)
					seen[i] = true
				end
			end
		end
		if picked then table.insert(recent, picked) end
		return recent
	end

	local function cellBox(bounds)
		return Region3int16.new(Vector3int16.new(unpack(bounds[1])), Vector3int16.new(unpack(bounds[2])))
	end

	local function regionFrame(selection)
		return CFrame.new(unpack(selection.position)) * CFrame.Angles(unpack(selection.rotation))
	end

	local active
	local function publish(op, fraction)
		if fraction and fraction ~= op.fraction then
			local elapsed = os.clock() - op.started
			op.remaining = if fraction > 0 then elapsed / fraction - elapsed else nil
			op.fraction = fraction
		end
		local state = if op then H:JSONEncode({id=op.id, name=op.name, fraction=op.fraction,
			paused=op.paused, description=op.description, remaining=op.remaining}) else "null"
		api.event(H:JSONEncode({Terrain=state}))
	end

	local function checkpoint(op, fraction)
		publish(op, fraction)
		repeat task.wait() until not op.paused or op.cancelled
		return not op.cancelled
	end

	local function operation(request, name, label, apply)
		local op = {id=request, name=name, fraction=0, paused=false, started=os.clock()}
		record(request, label, function()
			active = op
			publish(op)
			apply(op)
			return if op.cancelled then {Terrain="null"} else "TerrainChanged"
		end, nil, function() return op.cancelled end)
		if op.connection then op.connection:Disconnect() end
		if active == op then
			active = nil
			publish(nil)
		end
	end

	local function observe(op, signal)
		op.connection = signal:Connect(function(fraction, description)
			if active ~= op then return end
			op.description = description
			publish(op, fraction)
		end)
	end

	local function control(a)
		if not active or active.id ~= a.id or active.cancelled then return end
		active.cancelled = a.action == "Cancel"
		active.paused = a.action == "Pause"
		if active.name == "Import" then
			local importer = game:GetService("HeightmapImporterService")
			if active.cancelled then importer:CancelImportHeightmap()
			else importer:SetImportHeightmapPaused(active.paused) end
		elseif active.name == "SmoothVoxels" and active.cancelled then
			game:GetService("SmoothVoxelsUpgraderService"):Cancel()
		end
		if active then publish(active) end
	end

	pcall(game.DefineFastFlag, game, "SmoothVoxels_Tooling", false)
	local function upgradeUrl(terrain)
		local ok, enabled = pcall(game.GetFastFlag, game, "SmoothVoxels_Tooling")
		if terrain and ok and enabled and terrain:CanSmoothVoxelsBeUpgraded() then
			return game:GetFastString("SmoothVoxels_LearnMoreUrl")
		end
		return ""
	end

	local function invalidSlots(terrain)
		local slots = {}
		for i=2,63 do
			if terrain:IsMaterialSlotInvalid(i) then slots[i] = true end
		end
		return slots
	end

	local function fillRegion(terrain, selection, source, target, op, total)
		local transform, size = regionFrame(selection), Vector3.new(unpack(selection.size))
		for i, sub in selection.regions do
			if type(source) == "number" then
				if source == -1 then
					local box = cellBox(sub)
					for slot in invalidSlots(terrain) do
						terrain:ReplaceMaterialInTransformSubregionSlot(transform, size, slot, target, box)
					end
				elseif target then
					terrain:ReplaceMaterialInTransformSubregionSlot(transform, size, source, target, cellBox(sub))
				else
					terrain:SetMaterialInTransformSubregionSlot(transform, size, source, cellBox(sub))
				end
			elseif target then
				terrain:ReplaceMaterialInTransformSubregion(transform, size, source, target, cellBox(sub))
			else
				terrain:SetMaterialInTransformSubregion(transform, size, source, cellBox(sub))
			end
			-- FillOperation reports the next one-based index. Move counts both regions.
			if i < #selection.regions and not checkpoint(op, (i + 1) / (total or #selection.regions)) then return end
		end
	end

	-- A drag is a single history item even though the document changes on
	-- every sample. Cancel the recording if any intermediate edit fails.
	local history = game:GetService("ChangeHistoryService")
	local stroke, previewRegion, sculptStart, held, holding, cached, buffers
	local function finish(commit)
		previewRegion, sculptStart, buffers = nil, nil, nil
		if cached then workspace:ClearCachedTerrain(cached.id) end
		cached = nil
		if holding then holding:Disconnect() end
		held, holding = nil, nil
		if stroke then
			history:FinishRecording(stroke, if commit then Enum.FinishRecordingOperation.Commit else Enum.FinishRecordingOperation.Cancel)
			stroke = nil
		end
	end

	local function gesture(request, label, apply)
		if not game:GetService("RunService"):IsEdit() then return record(request, label, apply) end
		stroke = stroke or history:TryBeginRecording(label)
		held = nil
		local ok, err = pcall(apply)
		if not ok then
			finish(false)
			error(err)
		end
		reply(request, {Terrain="null"})
	end

	-- getMaterialSlotAtPosition samples the hit and six points behind the surface.
	local channels = {"SolidMaterialIndex", "SolidOccupancy", "LiquidOccupancy"}
	local function pickedSlot(terrain, hit)
		if hit.Material == Enum.Material.Water then return 1 end
		local function cell(p)
			return Vector3.new(math.floor(p.X / 4), math.floor(p.Y / 4), math.floor(p.Z / 4))
		end
		local first = cell(hit.Position)
		local cells, lo, hi = {first}, first, first
		local inward = hit.Normal.Magnitude > 0 and -hit.Normal.Unit
		if inward then
			for i=1,6 do
				local c = cell(hit.Position + inward * i)
				table.insert(cells, c)
				lo, hi = lo:Min(c), hi:Max(c)
			end
		end
		local region = Region3.new(lo * 4, (hi + Vector3.one) * 4)
		local data = terrain:ReadVoxelChannels(region, 4, channels)
		for _, c in cells do
			local v = c - lo + Vector3.one
			if data.SolidOccupancy[v.X][v.Y][v.Z] > 0 then
				return data.SolidMaterialIndex[v.X][v.Y][v.Z]
			end
		end
		local v = first - lo + Vector3.one
		if data.LiquidOccupancy[v.X][v.Y][v.Z] > 0 then return 1 end
		return if inward then nil else 0
	end

	local function voxels(a)
		local terrain = workspace.Terrain
		local source, target = Enum.Material[a.source], Enum.Material[a.target]
		local invalid = if a.tool == "Paint" and a.from == -1 then invalidSlots(terrain) else nil
		for _, box in a.boxes do
			local lo = Vector3.new(unpack(box[1]))
			local region = Region3.new(lo, Vector3.new(unpack(box[2])))
			if not a.channels and a.tool == "Paint" and a.cube and a.replace then
				terrain:ReplaceMaterial(region, 4, source, target)
				continue
			end
			local data = a.channels and terrain:ReadVoxelChannels(region, 4, channels)
			if data then data.Size = nil end
			if a.tool == "Draw" and not a.grow then
				local materials, occupancies, liquid, air, water
				if data then
					materials, occupancies, liquid, air = data.SolidMaterialIndex, data.SolidOccupancy, data.LiquidOccupancy, 0
				else
					materials, occupancies = terrain:ReadVoxels(region, 4)
					air, water = Enum.Material.Air, Enum.Material.Water
				end
				for _, minimum in {1, 1/256} do
					api.voxelBrush(a, box[3], materials, occupancies, liquid or materials, minimum, air, water)
					if data then
						terrain:WriteVoxelChannels(region, 4, data)
					else
						terrain:WriteVoxels(region, 4, materials, occupancies)
					end
				end
				continue
			end
			local center = lo + Vector3.one * 2 - Vector3.new(unpack(box[3]))
			local offset = if sculptStart then sculptStart - center else Vector3.zero
			if data then
				if a.usedSlots then table.clear(a.usedSlots) else a.usedSlots = {} end
				if a.smooth or a.tool == "Paint" then
					local smoothMaterials, smoothOccupancies
					if a.smooth then
						smoothMaterials, smoothOccupancies = terrain:SmoothRegionMaterialSlots(region, 4, a.strength)
					end
					api.voxelBrush(a, box[3], data.SolidMaterialIndex, data.SolidOccupancy, data.LiquidOccupancy, invalid,
						smoothMaterials, smoothOccupancies)
				else
					if not buffers or buffers.size ~= region.Size then
						buffers = {size=region.Size, {}, {}, {}, {}}
					end
					local x, y, z = api.voxelBrush(a, box[3], buffers[1], buffers[2], buffers[3], buffers[4], a.from or 0, data, 0, 1, box[4], offset.X, offset.Y, offset.Z)
					if x then sculptStart = center + Vector3.new(x, y, z) end
				end
				for i in a.usedSlots do assert(terrain:GetMaterialSlot(i), "Invalid terrain material slot index: " .. i) end
				terrain:WriteVoxelChannels(region, 4, data)
				continue
			end
			local materials, occupancies = terrain:ReadVoxels(region,4)
			local outMaterials, outOccupancies = materials, occupancies
			if a.smooth then
				outMaterials, outOccupancies = terrain:SmoothRegion(region,4,a.strength)
			elseif a.tool == "Draw" or a.tool == "Flatten" then
				outMaterials, outOccupancies = terrain:ReadVoxels(region,4)
			end
			local x, y, z = api.voxelBrush(a, box[3], materials, occupancies, outMaterials, outOccupancies,
				source, target, Enum.Material.Air, Enum.Material.Water, box[4], offset.X, offset.Y, offset.Z)
			if x then sculptStart = center + Vector3.new(x, y, z) end
			if a.tool == "Paint" and (source == Enum.Material.Water or target == Enum.Material.Water) then
				terrain:FillRegion(region, 4, Enum.Material.Air)
			end
			terrain:WriteVoxels(region,4,outMaterials,outOccupancies)
		end
	end

	-- Gizmos/Box and useLines. Keep the adornments and copied region through a drag.
	local boxMode, duplicateRegion
	local boxes, wires = {}, {}
	local function transformSource(terrain, a)
		if a.mode == "Paste" then return terrainClipboard end
		if a.mode == "Duplicate" and duplicateRegion then return duplicateRegion end
		return terrain:CopyRegion(cellBox(a.selection.bounds))
	end

	local function drawRegion(terrain, a)
		local kind = a.box or a.shape
		if regionVisual and boxMode ~= kind then
			regionVisual:Destroy()
			regionVisual, duplicateRegion, boxMode = nil, nil, nil
			table.clear(boxes)
			table.clear(wires)
		end
		if not kind then return end
		if a.shape then
			if not regionVisual then
				boxMode = kind
				regionVisual = Instance.new("Folder")
				regionVisual.Name = "BrushVisual"
				for i, name in {"OnTop", "Outline", "Central"} do
					local obj = Instance.new(if i == 3 then "SphereHandleAdornment" else kind)
					obj.Name, obj.Adornee, obj.AlwaysOnTop = name, terrain, i ~= 2
					if i ~= 2 then obj.ZIndex = if i == 3 then 1 else 0 end
					obj.Color, obj.Parent = BrickColor.White(), regionVisual
					boxes[i] = obj
				end
				regionVisual.Parent = game:GetService("CoreGui")
			end
			local center, frame = boxes[3], CFrame.new(unpack(a.position))
			center.CFrame, center.Transparency, center.Radius = frame, a.centerTransparency, a.centerRadius
			frame *= CFrame.Angles(a.angle, 0, 0)
			local size = a.size and Vector3.new(unpack(a.size))
			for i = 1, 2 do
				local obj = boxes[i]
				obj.CFrame, obj.Transparency = frame, a.transparency
				if a.radius then obj.Radius = a.radius end
				if a.height then obj.Height = a.height end
				if size then obj.Size = size end
			end
			return
		end
		local frame, size = regionFrame(a), Vector3.new(unpack(a.size))
		local color = if a.box == "Region" or a.box == "Select" then Color3.new(1,1,1) else Color3.new(0,0,1)
		local core = game:GetService("CoreGui")
		local points
		if a.box == "Select" then
			points = terrain:GetTerrainWireframe(frame, size)
		elseif not regionVisual and (a.box == "Duplicate" or a.box == "Paste") then
			if a.box == "Duplicate" then duplicateRegion = terrain:CopyRegion(cellBox(a.bounds)) end
			local source = duplicateRegion or terrainClipboard
			source.Parent = core
			points = source:GetRegionWireframe()
			source.Parent = nil
		end
		if not regionVisual then
			boxMode = a.box
			regionVisual = Instance.new("Folder")
			regionVisual.Name = "RegionVisual"
			for _, top in {true,false} do
				for i=1,13 do
					local box = Instance.new("BoxHandleAdornment")
					box.AlwaysOnTop, box.Adornee, box.Color3, box.ZIndex = top, terrain, color, 0
					if top or i == 1 then box.Transparency = a.transparency end
					box.Parent = regionVisual
					table.insert(boxes, box)
				end
				if points then
					local wire = Instance.new("WireframeHandleAdornment")
					wire.AlwaysOnTop, wire.Adornee, wire.Color3, wire.ZIndex = top, terrain, color, 0
					wire.Transparency = a.transparency * 0.8
					wire.Parent = regionVisual
					table.insert(wires, wire)
				end
			end
		end
		for _,wire in wires do
			wire.CFrame = frame
			wire.Scale = if a.sourceSize then size / Vector3.new(unpack(a.sourceSize)) else Vector3.one
			if points then
				wire:clear()
				wire:addLines(points)
			end
		end
		local index = 0
		local function segment(offset, dimensions)
			index += 1
			local cf = frame * CFrame.new(size * offset * 0.5)
			boxes[index].CFrame, boxes[index].Size = cf, dimensions
			boxes[index+13].CFrame, boxes[index+13].Size = cf, dimensions
		end
		segment(Vector3.zero, size)
		local width = 0.1
		for i=-1,1,2 do
			for j=-1,1,2 do
				segment(Vector3.new(0,i,j), Vector3.new(size.X + width,width,width))
				segment(Vector3.new(i,0,j), Vector3.new(width,size.Y + width,width))
				segment(Vector3.new(i,j,0), Vector3.new(width,width,size.Z + width))
			end
		end
		regionVisual.Parent = core
	end

	-- Gizmos/Grid reuses two layers of perpendicular chords as the brush moves.
	local grid, gridActive
	local lines = {}
	local function gridStyle(active)
		if grid and active ~= gridActive then
			gridActive = active
			local alpha = if active then 0.8 else 0.3
			for i = 1, 40, 2 do
				lines[i].Transparency, lines[i+1].Transparency = alpha, 0.5 + 0.5 * alpha
			end
		end
	end

	local function drawGrid(terrain, g)
		if not g then
			if grid then
				grid:Destroy()
				grid, gridActive = nil, nil
				table.clear(lines)
			end
			return
		end
		local at = Vector3.new(unpack(g.position))
		local center, frame
		if g.rotation then
			frame = CFrame.Angles(unpack(g.rotation))
			if g.center then center = frame + Vector3.new(unpack(g.center)) end
			frame += at
		else
			local n = Vector3.new(unpack(g.normal)).Unit
			center, frame = CFrame.lookAt(Vector3.zero, n), CFrame.lookAt(at, at + n)
		end
		local offset = if center then center:PointToObjectSpace(at) else frame.UpVector
		local width = g.width or math.sqrt((workspace.CurrentCamera.CFrame.Position - at).Magnitude) / 20
		local function chord(i, axis)
			local t = ((i - (axis / g.spacing % 1) - 1.5) / 9) % 1
			return (t - 0.5) * 9 * g.spacing, g.spacing * 9 * math.sin(math.acos(t * 1.99 - 0.995))
		end
		if not grid then
			grid = Instance.new("Folder")
			grid.Name = "Grid"
			for i = 1, 40 do
				local line = Instance.new("BoxHandleAdornment")
				line.Archivable, line.Adornee, line.Color = false, terrain, BrickColor.White()
				line.AlwaysOnTop, line.ZIndex = i % 2 == 0, -(i % 2)
				line.Parent, lines[i] = grid, line
			end
			grid.Parent = game:GetService("CoreGui")
		end
		gridStyle(g.active)
		local function pair(i, transform, size)
			local base, top = lines[i], lines[i + 1]
			base.CFrame, top.CFrame = transform, transform
			base.Size, top.Size = size, size
		end
		for i = 1, 10 do
			local y, lengthX = chord(i, offset.Y)
			local x, lengthY = chord(i, offset.X)
			pair(i*4-3, frame * CFrame.new(0,y,0), Vector3.new(lengthX,width,width))
			pair(i*4-1, frame * CFrame.new(x,0,0), Vector3.new(width,lengthY,width))
		end
	end

	local ball
	-- MaterialPreview CubeCornerOn. Use the viewport renderer for normal maps,
	-- roughness and material variants. Nothing enters Workspace or the undo log.
	-- With a `side` it is MaterialPreview's ball, that large and filling the picture.
	local function snapshot(screen, slot, framework)
		screen.Name, screen.Archivable = "TerrainSlotPreview", false
		screen.ScreenInsets = Enum.ScreenInsets.None
		local view = Instance.new("ViewportFrame", screen)
		view.AnchorPoint, view.Position = Vector2.one, UDim2.fromOffset(1, 1)
		view.Size, view.BackgroundTransparency = UDim2.fromOffset(slot.side or 128, slot.side or 128), 1
		local cube
		if slot.side then
			ball = ball or game:GetService("InsertService"):LoadLocalAsset("rbxasset://models/MaterialManager/smooth_material_model.rbxm")
			cube = ball:FindFirstChildWhichIsA("MeshPart", true):Clone()
			cube.Parent = view
		else
			cube = Instance.new("Part", view)
		end
		cube.Anchored, cube.CanCollide, cube.CanQuery, cube.CanTouch = true, false, false, false
		if slot.side then
			cube.CFrame = CFrame.Angles(0, math.pi / 4, 0) * CFrame.Angles(math.pi / 4, 0, 0)
		else
			cube.TopSurface, cube.BottomSurface = Enum.SurfaceType.Smooth, Enum.SurfaceType.Smooth
			cube.Size = Vector3.one * 3.535534
			cube.CFrame = CFrame.Angles(-0.6154797, math.pi / 4, 0)
		end
		local base = slot.material
		if slot.side then
			cube.Material, cube.MaterialVariant = Enum.Material[base], slot.variant
			if slot.color then cube.Color = Color3.fromHex(slot.color) end
		elseif base == "Air" then
			cube.Material, cube.Color, cube.Transparency = Enum.Material.Glass, Color3.new(1, 1, 1), 0.5
		elseif base == "Water" then
			cube.Material, cube.Color = Enum.Material.Glacier, Color3.fromRGB(33, 84, 185)
		else
			cube.Material = Enum.Material[base]
			cube.MaterialVariant, cube.Color = slot.variant, Color3.fromHex(slot.color)
		end
		if slot.variant == "" and (base == "CorrodedMetal" or base == "DiamondPlate" or base == "Foil" or base == "Metal") then
			local sky = Instance.new("Sky", view)
			for face, id in {Bk=16358461871, Dn=16358249286, Ft=16358251874, Lf=16358461871, Rt=16358369477, Up=16358379810} do
				sky["Skybox" .. face] = "rbxassetid://" .. id
			end
		end
		local camera = Instance.new("Camera", view)
		local distance = (if framework then cube.Size.Magnitude else 6.3) * 1.9238044 * 0.8
		camera.FieldOfView, camera.CFrame = 40, CFrame.lookAt(Vector3.new(0, 0, -distance), Vector3.zero)
		view.CurrentCamera = camera
		if slot.side then
			-- MaterialHeader's drag turns the camera about the ball.
			local turned = CFrame.Angles(0, math.pi / 4 - slot.angle[2], 0) * CFrame.Angles(slot.angle[1] - 0.6154797, 0, 0)
			camera.CFrame = turned * CFrame.new(0, 0, cube.Size.X * 0.505 / math.sin(math.rad(20)))
			view.Ambient, view.LightColor, view.LightDirection = Color3.fromRGB(120,120,135), Color3.fromRGB(316,316,331), Vector3.new(-10,-10,5)
		elseif framework then
			view.Ambient, view.LightColor, view.LightDirection = Color3.fromRGB(190,190,190), Color3.new(1,1,1), Vector3.new(-1,-1,0.6)
		else
			view.Ambient, view.LightColor, view.LightDirection = Color3.fromRGB(120,120,135), Color3.fromRGB(316,316,331), Vector3.new(10,-10,10)
		end
		screen.Parent = game:GetService("CoreGui")
		-- Unlike a live MaterialPreview, a captured tile won't update as textures arrive.
		game:GetService("ContentProvider"):PreloadAsync({view})
		game:GetService("RunService").PreRender:Wait()
		return view:CaptureSnapshotAsync()
	end

	local function previewPixels(id)
		local image = game:GetService("AssetService"):CreateEditableImageAsync(Content.fromUri(id))
		local size = image.Size
		local ok, pixels = pcall(image.ReadPixelsBuffer, image, Vector2.zero, size)
		image:Destroy()
		if ok then return buffer.tostring(pixels), {size.X, size.Y} end
	end

	local drawing = {}
	function api.materialBall(request, a)
		local uri = `material-ball:{a.side}:{a.material}:{a.variant}`
		drawing[uri] = request
		local screen, last
		local function draw(first)
			local before = screen
			screen = Instance.new("ScreenGui")
			local ok, id = pcall(snapshot, screen, a)
			if before then before:Destroy() end
			local loaded, pixels, size = pcall(previewPixels, if ok then id else "")
			if not (loaded and pixels) then pixels, size = first and "" or last, {0, 0} end
			if pixels == last then return end
			last = pixels
			local icon = H:JSONEncode({ActionIcon={uri=uri, size=size}})
			if first then api.send(request, icon, false, pixels) else api.event(icon, 0, pixels) end
		end
		draw(true)
		-- The engine loads a texture only once it is on view, then its finer levels.
		for _, wait in {0.25, 1, 3} do
			api.hold(wait * 1000 + 500)
			task.wait(wait)
			if drawing[uri] ~= request then break end
			draw()
		end
		screen:Destroy()
	end

	serve("terrain", function(request, a)
		local terrain = workspace.Terrain
		if a.op == "control" then
			control(a)
			reply(request, {Terrain="null"})
		elseif a.op == "upgrade" and upgradeUrl(terrain) ~= "" then
			operation(request, "SmoothVoxels", "Upgrade Smooth Voxels", function(op)
				local service = game:GetService("SmoothVoxelsUpgraderService")
				observe(op, service.Status)
				service:Start()
				while op.fraction < 1 and not op.cancelled do task.wait() end
			end)
		elseif a.op == "palette" then
			if a.gate then
				pcall(game.DefineFastFlag, game, "EnableTerrainPalette5", false)
				local ok, enabled = pcall(game.GetFastFlag, game, "EnableTerrainPalette5")
				reply(request, { Terrain = H:JSONEncode(terrain ~= nil and ok and enabled and terrain.ExpandedTerrainResolved) })
				return
			end
			local slots, variants = {}, {}
			local removeWater = game:GetFastFlag("TerrainPaletteRemoveWaterMaterial") and terrain.SmoothVoxelsUpgraded
			local solidOne = removeWater and game:GetFastFlag("TerrainPaletteSolidMaterialSlot1")
			local names = terrain:FindFirstChild("MaterialNames")
			if names and not names:IsA("Configuration") then names = nil end
			for index=0,63 do
				local material, variant, color = terrain:GetMaterialSlot(index)
				if material then
					local label = names and names:GetAttribute(tostring(index))
					table.insert(slots, {index=index, name=if type(label) == "string" and label ~= "" then label else material.Name,
						material=material.Name, variant=variant or "", color=color:ToHex()})
				end
			end
			for _, v in game:GetService("MaterialService"):GetDescendants() do
				if v:IsA("MaterialVariant") then table.insert(variants, {v.BaseMaterial.Name, v.Name}) end
			end
			local sort = game:GetFastFlag("TerrainPaletteViewSort")
			local config = sort and game:GetService("ServerStorage"):FindFirstChild(pickerName)
			local recent = recentSlots(config)
			local framework = game:GetFastFlag("TerrainPaletteUseMaterialFrameworkPreview")
			reply(request, { Terrain = H:JSONEncode({slots, variants, sort, recent, game.PlaceId, removeWater, solidOne, framework}) })
		elseif a.op == "slotBricks" then
			local colors = {}
			for i, id in a.ids do
				local brick = BrickColor.new(id)
				colors[i] = {tonumber(brick.Color:ToHex(), 16), brick.Name}
			end
			local name = BrickColor.new(Color3.fromHex(a.color)).Name
			reply(request, {Terrain=H:JSONEncode({name, colors})})
		elseif a.op == "slotPreview" then
			local screen = Instance.new("ScreenGui")
			local ok, id = pcall(snapshot, screen, a.slot, a.framework)
			screen:Destroy()
			if ok and id and id ~= "" then
				local loaded, pixels, size = pcall(previewPixels, id)
				if loaded and pixels then
					return api.send(request, H:JSONEncode({ActionIcon={uri="terrain-slot", size=size}}), false, pixels)
				end
			end
			local loaded, tile = pcall(function()
				if a.slot.variant ~= "" then
					return colorMapPixels(game:GetService("MaterialService"):GetMaterialVariant(Enum.Material[a.slot.material], a.slot.variant))
				end
			end)
			reply(request, {Terrain=if loaded and tile then H:JSONEncode(tile) else "null"})
		elseif a.op == "recent" then
			local storage = game:GetService("ServerStorage")
			local config = storage:FindFirstChild(pickerName)
			if config and not config:IsA("Configuration") then return reply(request, {Terrain="true"}) end
			if not config then
				config = Instance.new("Configuration")
				config.Name, config.Parent = pickerName, storage
			end
			config:SetAttribute("RecentlyUsedTerrainSlots", H:JSONEncode(recentSlots(config, a.slot)))
			reply(request, {Terrain="true"})
		elseif a.op == "slot" then
			local function apply()
				local slot = a.slot
				if a.delete then
					terrain:ResetMaterialSlot(slot.index)
				else
					terrain:SetMaterialSlot(slot.index, Enum.Material[slot.material], slot.variant, Color3.fromHex(slot.color))
				end
				if a.rename then
					local names = terrain:FindFirstChild("MaterialNames")
					if not names or not names:IsA("Configuration") then
						names = Instance.new("Configuration")
						names.Name, names.Parent = "MaterialNames", terrain
					end
					names:SetAttribute(tostring(slot.index), slot.name)
				end
				return "TerrainChanged"
			end
			if a.preview then
				apply()
				slotChanged = true
				reply(request, {Terrain="null"})
			else
				record(request, a.label, apply)
			end
		elseif a.op == "commitSlot" then
			if slotChanged and game:GetService("RunService"):IsEdit() then history:SetWaypoint("TerrainPaletteSlotChanged") end
			reply(request, "TerrainChanged", slotChanged)
			slotChanged = nil
		elseif a.op == "info" then
			local bounds = terrain.MaxExtents
			local lo, hi = bounds.Min, bounds.Max
			reply(request, { Terrain = H:JSONEncode({ terrain:CountCells(), {lo.X, lo.Y, lo.Z}, {hi.X, hi.Y, hi.Z},
				upgradeUrl(terrain), game:GetFastInt("SmoothTerrainMaxCppRegion"), game:GetFastInt("TerrainEditorMaxImportVolumeMegaVoxels") }) })
		elseif a.op == "pickMaterial" then
			local params = RaycastParams.new()
			params.BruteForceAllSlow = true
			local hit = workspace:Raycast(Vector3.new(unpack(a.origin)), Vector3.new(unpack(a.direction)), params)
			local result
			if hit then
				result = {material=hit.Material.Name}
				if a.channels and hit.Instance == terrain then result.slot = pickedSlot(terrain, hit) end
			end
			reply(request, {Terrain=if result then H:JSONEncode(result) else "null"})
		elseif a.op == "brushHit" then
			local params = RaycastParams.new()
			params.IgnoreWater = a.ignoreWater
			if a.ignoreParts then
				params.IncludeInstances = {terrain, workspace:FindFirstChild("Baseplate")}
			elseif a.cache then
				params.ExcludeInstances = {terrain}
			end
			local hits = {}
			local origin, at = Vector3.new(unpack(a.origin)), Vector3.new(unpack(a.at))
			-- useRaycast's held Draw: terrain cached at mouse-down around the last brush position is
			-- cached again once the brush is 0.9 radius away, so a stroke does not climb its own edits.
			cached = cached or a.cache and {id = workspace:CacheCurrentTerrain("", at, a.cache), point = at}
			for i, direction in a.directions do
				direction = Vector3.new(unpack(direction))
				local hit = workspace:Raycast(origin, direction, params)
				if a.cache then
					local center = if a.ignoreParts and hit then hit.Position elseif a.snap then Vector3.new(math.round(at.X / 4), math.round(at.Y / 4), math.round(at.Z / 4)) * 4 else at
					if (center - cached.point).Magnitude > a.cache * 0.9 then
						cached.id, cached.point = workspace:CacheCurrentTerrain(cached.id, center, a.cache), center
					end
					local copy = workspace:RaycastCachedTerrain(cached.id, origin, direction, true)
					if a.ignoreParts or copy and (not hit or copy.Distance < hit.Distance) then hit = copy end
				end
				if hit then
					local p = hit.Position
					at = p
					hits[i] = {p.X, p.Y, p.Z}
				else
					hits[i] = false
				end
			end
			reply(request, { Terrain = H:JSONEncode(hits) })
		elseif a.op == "endStroke" then
			gridStyle(false)
			local edited = stroke ~= nil
			finish(true)
			reply(request, if edited then "TerrainChanged" else {Terrain="null"}, edited)
		elseif a.op == "voxels" then
			gesture(request, a.tool, function()
				voxels(a)
				return "TerrainChanged"
			end)
			if stroke and a.budget then
				a.boxes, a.fresh = {a.boxes[#a.boxes]}, os.clock()
				held = a
				holding = holding or game:GetService("RunService").Heartbeat:Connect(function()
					if not held then return end
					local t = held.fresh or os.clock()
					local ok, err = pcall(function()
						repeat
							if not held.fresh then voxels(held) end
							held.fresh = nil
						until os.clock() - t >= held.budget
					end)
					if not ok then
						finish(false)
						warn(err)
					end
				end)
			end
		elseif a.op == "draw" then
			local material = Enum.Material[a.material]
			gesture(request, "Draw", function()
				for _, xyz in a.points do
					local p = Vector3.new(unpack(xyz))
					-- DrawOperation tests each cylinder's voxel-aligned X span.
					local ball = a.shape == "Sphere" or (a.shape == "Cylinder"
						and math.ceil((p.X + a.radius) / 4) - math.floor((p.X - a.radius) / 4) <= 2)
					if a.slot and ball then
						terrain:FillBallSlot(p, a.radius, a.slot)
					elseif a.slot and a.shape == "Cube" then
						terrain:FillBlockSlot(CFrame.new(p), Vector3.new(a.radius*2,a.height,a.radius*2), a.slot)
					elseif a.slot then
						terrain:FillCylinderSlot(CFrame.new(p), a.height, a.radius, a.slot)
					elseif ball then
						terrain:FillBall(p, a.radius, material)
					elseif a.shape == "Cube" then
						terrain:FillBlock(CFrame.new(p), Vector3.new(a.radius*2,a.height,a.radius*2), material)
					else
						terrain:FillCylinder(CFrame.new(p), a.height, a.radius, material)
					end
				end
				return "TerrainChanged"
			end)
		elseif a.op == "raycast" then
			local points = {}
			for i, ray in a.rays do
				local hit = workspace:Raycast(Vector3.new(unpack(ray[1])), Vector3.new(unpack(ray[2])))
				if not hit then return reply(request, { Terrain = "null" }) end
				local p = hit.Position
				points[i] = {p.X, p.Y, p.Z}
			end
			reply(request, { Terrain = H:JSONEncode(points) })
		elseif a.op == "region" then
			drawGrid(terrain, a.grid)
			drawRegion(terrain, a)
			reply(request, { Terrain = "null" })
		elseif a.op == "generate" then
			a.seed = tostring(a.seed)
			-- GenerateOperation enumerates the keyed settings, not the checkbox list.
			local selected = {Mountains = false, Hills = false, Plains = false}
			for _, name in a.biomes do selected[name] = true end
			table.clear(a.biomes)
			for name, on in selected do
				if on then table.insert(a.biomes, name) end
			end
			if selected.Lavascape then a.rotation = {CFrame.Angles(0.7, 0.7, 0):GetComponents()} end
			local min, max = a.bounds[1], a.bounds[2]
			local width = math.floor(65536 / (max[2]-min[2]))
			math.randomseed(6180339)
			local randoms = table.create(999)
			for i=1,999 do randoms[i] = math.random() end
			operation(request, "Generate", "GenerateAction", function(op)
				terrain.LastUsedModificationMethod = Enum.TerrainAcquisitionMethod.Generate
				local slices = {}
				for x=min[1], max[1]-1 do
					for z=min[3], max[3]-1, width do
						local n = math.min(width, max[3]-z)
						local region = Region3.new(Vector3.new(x,min[2],z)*4, Vector3.new(x+1,max[2],z+n)*4)
						if not slices[n] then
							local mats, occ = {}, {}
							for y=1,max[2]-min[2] do
								mats[y], occ[y] = table.create(n, Enum.Material.Air), table.create(n, 0)
							end
							slices[n] = {{mats}, {occ}}
						end
						local slice = slices[n]
						api.terrainGenerate(a, slice[1], slice[2], math.noise, Enum.Material, randoms, {x,min[2],z})
						terrain:WriteVoxels(region,4,slice[1],slice[2])
					end
					if x+1 < max[1] and not checkpoint(op, (x+1-min[1]) / (max[1]-min[1])) then return end
				end
			end)
		elseif a.op == "image" then
			if a.clear then
				terrainImages[a.map] = nil
				return reply(request, { Terrain = "null" })
			end
			local service = game:GetService("HeightmapImporterService")
			local studio = game:GetService("StudioService")
			local opened, file = pcall(studio.PromptImportFile, studio, {"png", "jpg", "jpeg"})
			if not opened then return reply(request, {Terrain=H:JSONEncode({error=tostring(file)})}) end
			if not file then return reply(request, { Terrain = "null" }) end
			local id = file:GetTemporaryId()
			local valid, err, width, height
			if a.map == "Heightmap" then
				valid, err, width, height = service:IsValidHeightmap(id)
			else
				valid, err, width, height = service:IsValidColormap(id)
			end
			local result
			terrainImages[a.map] = if valid then file else nil
			if valid then
				local ok, preview, discarded = pcall(service.GetHeightmapPreviewAsync, service, id)
				result = {name=file.Name, width=width, height=height, discarded=ok and discarded == true}
				if not ok then result.preview_error = tostring(preview) end
				-- Temporary preview ids can be displayed by Studio but are not
				-- always readable by AssetService. Retain the local File as the source,
				-- also for a colour map, whose preview is grey.
				local loaded, tile
				if a.map == "Heightmap" then
					loaded, tile = pcall(colorMapPixels, {ColorMap=if ok then preview else id})
				end
				if not loaded then
					loaded, tile = pcall(function() return api.terrainImage(file:GetBinaryContents()) end)
				end
				if loaded then result.preview = tile end
			else
				result = {error=err}
			end
			reply(request, { Terrain = H:JSONEncode(result) })
		elseif a.op == "import" then
			local service = game:GetService("HeightmapImporterService")
			local region = Region3.new(Vector3.new(unpack(a.min)), Vector3.new(unpack(a.max)))
			local height = terrainImages.Heightmap:GetTemporaryId()
			local color = if a.color then terrainImages.Colormap:GetTemporaryId() else ""
			operation(request, "Import", "ImportAction", function(op)
				observe(op, service.ProgressUpdate)
				if a.slot then
					service:ImportHeightmapWithMaterialSlotsAsync(region, height, color, a.slot)
				else
					service:ImportHeightmap(region, height, color, Enum.Material[a.material])
				end
			end)
		elseif a.op == "selection" then
			if a.action ~= "Delete" then
				terrainClipboard = terrain:CopyRegion(cellBox(a.selection.bounds))
			end
			if a.action == "Copy" then return reply(request, { Terrain = "null" }) end
			operation(request, a.action, "FillAction", function(op)
				fillRegion(terrain, a.selection, a.from or Enum.Material.Air, nil, op)
			end)
		elseif a.op == "liveTransform" then
			gesture(request, "TransformAction", function()
				local dest = a.destination
				local box = cellBox(dest.bounds)
				local frame, size = regionFrame(dest), Vector3.new(unpack(dest.size))
				if previewRegion then
					terrain:PasteRegion(previewRegion.backup, previewRegion.min, true)
				else
					previewRegion = {source=transformSource(terrain, a)}
				end
				previewRegion.backup, previewRegion.min = terrain:CopyRegion(box), box.Min
				local copy = previewRegion.source:Clone()
				if a.merge then terrain:SetMaterialInTransform(frame, size, Enum.Material.Air) end
				if a.mode == "Move" then
					terrain:SetMaterialInTransform(regionFrame(a.selection), Vector3.new(unpack(a.selection.size)), Enum.Material.Air)
				end
				if not a.simple then copy:ApplyTransform(frame.Rotation, size) end
				terrain:PasteRegion(copy, box.Min, false)
			end)
		elseif a.op == "transform" then
			local dest = a.destination
			local origin = cellBox(dest.bounds).Min
			local source = transformSource(terrain, a)
			operation(request, a.mode, "TransformAction", function(op)
				-- RegionTransform.simpleMove pastes the clone directly, even for Move.
				if a.simple then
					terrain:PasteRegion(source:Clone(), origin, a.merge)
					return
				end
				local cleared = if a.mode == "Move" then #a.selection.regions else 0
				local total = cleared + #dest.regions
				if cleared > 0 then
					fillRegion(terrain, a.selection, Enum.Material.Air, nil, op, total)
					if op.cancelled then return end
				end
				local frame, size = regionFrame(dest), Vector3.new(unpack(dest.size))
				for i, sub in dest.regions do
					local box = cellBox(sub)
					if a.merge then terrain:SetMaterialInTransformSubregion(frame, size, Enum.Material.Air, box) end
					terrain:PasteRegion(source:ApplyTransformSubregion(frame.Rotation, size, box), origin + box.Min, false)
					if i < #dest.regions and not checkpoint(op, (cleared + i + 1) / total) then return end
				end
			end)
		elseif a.op == "fill" then
			operation(request, a.name, "FillAction", function(op)
				fillRegion(terrain, a.selection, a.from or Enum.Material[a.source], a.to or (a.target and Enum.Material[a.target]), op)
			end)
		elseif a.op == "clear" then
			record(request, "Cleared Terrain", function()
				terrain:Clear()
				return "TerrainChanged"
			end)
		else
			error("Unknown Terrain operation")
		end
	end)
end
