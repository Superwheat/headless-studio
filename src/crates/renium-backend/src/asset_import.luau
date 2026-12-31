--!optimize 2
local function registerAssetImporter(serve, reply, record, send, Studio, H, idOf, get, handlers, event, api)
	-- AssetImportSession and its detached import tree belong to the editing VM.
	-- Only the final insertion touches the document and its change history.
	-- `view` expresses the triangles in that camera's space instead of world space.
	local function meshBytes(model, view)
		local parts = model:GetDescendants()
		table.insert(parts, model)
		local camera = Instance.new("Camera")
		local chunks = { string.pack("<f", camera.FieldOfView) }
		camera:Destroy()
		for _, part in parts do
			if not part:IsA("MeshPart") then continue end
			local mesh = game:GetService("AssetService"):CreateEditableMeshAsync(part.MeshContent)
			local positions = {}
			local scale = part.Size / part.MeshSize
			local cf = if view then view:ToObjectSpace(part.CFrame) else part.CFrame
			for _, v in mesh:GetVertices() do
				positions[v] = cf * (mesh:GetPosition(v) * scale)
			end
			local faces = mesh:GetFaces()
			local buf = buffer.create(#faces * 40)
			local color = part.Color
			local offset = 0
			for _, face in faces do
				for _, v in mesh:GetFaceVertices(face) do
					local p = positions[v]
					buffer.writef32(buf, offset, p.X)
					buffer.writef32(buf, offset + 4, p.Y)
					buffer.writef32(buf, offset + 8, p.Z)
					offset += 12
				end
				buffer.writeu8(buf, offset, color.B * 255)
				buffer.writeu8(buf, offset + 1, color.G * 255)
				buffer.writeu8(buf, offset + 2, color.R * 255)
				offset += 4
			end
			mesh:Destroy()
			table.insert(chunks, buffer.tostring(buf))
		end
		return table.concat(chunks)
	end

	local rayDistance = game:DefineFastInt("AssetImportInsertRayMaxDistance", 128)
	-- getWorkspaceInsertPosition. Without a hit Studio leaves out where the camera stands.
	local function insertPosition()
		local camera = workspace.CurrentCamera.CFrame
		local direction = camera.LookVector * rayDistance
		local hit = workspace:Raycast(camera.Position, direction)
		return if hit then hit.Position else camera.Position + direction
	end

	-- PreviewContainer: what stands around the model in the place, the model and its rig, each in a
	-- ViewportFrame under one camera. They stay in CoreGui while the window shows this node.
	local scene
	local function closeScene()
		-- A capture whose ViewportFrame goes away never answers, so preview() ends that one.
		if scene and not scene.busy then scene.screen:Destroy() end
		scene = nil
	end
	local function layer(s, model, opacity)
		local view = Instance.new("ViewportFrame", s.screen)
		view.AnchorPoint, view.Position, view.BackgroundTransparency = Vector2.one, UDim2.fromOffset(1, 1), 1
		view.CurrentCamera = s.camera
		view.Ambient, view.LightColor = Color3.fromRGB(170, 185, 200), Color3.fromRGB(242, 236, 227)
		view.LightDirection = Vector3.new(0.5, -1, 0.1)
		model.Parent = view
		table.insert(s.layers, { view, opacity })
	end
	-- loadAnimation, stepped once for each picture.
	local function animate(s, model, clip)
		local owner = model:FindFirstChildWhichIsA("Humanoid", true) or model:FindFirstChildWhichIsA("AnimationController", true)
			or Instance.new("AnimationController", model)
		s.animator = owner:FindFirstChildWhichIsA("Animator", true) or Instance.new("Animator", owner)
		local animation = Instance.new("Animation", owner)
		animation.AnimationId = game:GetService("KeyframeSequenceProvider"):RegisterKeyframeSequence(clip)
		local track = s.animator:LoadAnimation(animation)
		track.Looped = true
		track:Play()
	end
	local function openScene(entry, a, key)
		closeScene()
		local node, root = entry.nodes[a.index], entry.root
		local shown, clip = node:GetPreview(), nil
		if shown and shown:IsA("KeyframeSequence") then clip, shown = shown, nil end
		shown = (shown or root:GetPreview()):Clone()
		for _, child in shown:GetDescendants() do
			if child:IsA("KeyframeSequence") then child:Destroy() end
		end
		local s = { key = key, layers = {}, screen = Instance.new("ScreenGui"), camera = Instance.new("Camera"), born = os.clock() }
		s.screen.Name, s.screen.Archivable, s.screen.ScreenInsets = "ImportPreview", false, Enum.ScreenInsets.None
		s.screen.SafeAreaCompatibility = Enum.SafeAreaCompatibility.None
		s.camera.Parent = s.screen
		local model = Instance.new("Model")
		shown.Parent = model
		local offset, size = -model:GetBoundingBox().Position, model:GetExtentsSize()
		if size.Magnitude < 1 then -- No extent is told as less than 0.05 studs.
			local big = model:Clone()
			big:ScaleTo(100)
			size = big:GetExtentsSize() / 100
			big:Destroy()
		end
		if a.context then
			local around = Instance.new("WorldModel")
			local at = if root.InsertWithScenePosition then model.WorldPivot.Position else insertPosition()
			for _, part in workspace:GetPartBoundsInRadius(at, math.max(math.max(size.X, size.Y, size.Z) * 3, 100)) do
				local copy = part:Clone()
				if not copy then continue end
				for _, child in copy:GetChildren() do
					if child:IsA("BasePart") or child:IsA("JointInstance") then child:Destroy() end
				end
				copy.Parent = around
			end
			layer(s, around, 0.3)
			local placed = model:Clone()
			placed.Parent = around
			if not root.InsertWithScenePosition then
				placed:MoveTo(at)
				-- In the place MoveTo goes on top of what is in the way, in a WorldModel it does not.
				for _ = 1, 20 do
					local box, extent = placed:GetBoundingBox()
					local top = -math.huge
					for _, part in workspace:GetPartBoundsInBox(box, extent * 0.99) do
						top = math.max(top, part.Position.Y + part.ExtentsSize.Y / 2)
					end
					if top == -math.huge then break end
					placed:TranslateBy(Vector3.yAxis * (top - box.Y + extent.Y / 2))
				end
			end
			local center = placed:GetBoundingBox().Position
			placed:Destroy()
			around:TranslateBy(-center)
		end
		-- The camera cannot come close enough to a model of a few millimetres, nor see all of a mountain.
		s.scale = if a.context or size.Magnitude == 0 or size.Magnitude > 1 and size.Magnitude < 2000 then 1 else 10 / size.Magnitude
		s.extent = math.max(size.Magnitude * s.scale, 0.01)
		local function place(item)
			item:TranslateBy(offset)
			item.WorldPivot = CFrame.identity
			if s.scale ~= 1 then item:ScaleTo(s.scale) end
			local world = Instance.new("WorldModel")
			item.Parent = world
			return world
		end
		layer(s, place(model), 1)
		if a.rig or node:IsA("JointImportData") then
			local rig = Instance.new("Model")
			entry.session:GetRigVisualization(node):Clone().Parent = rig
			layer(s, place(rig), 1)
		end
		s.screen.Parent = game:GetService("CoreGui")
		scene = s
		if clip then animate(s, shown, clip:Clone()) end
	end
	local function draw(s, a)
		local camera = CFrame.new(table.unpack(a.camera))
		s.camera.CFrame = camera.Rotation + camera.Position * s.extent
		for _, l in s.layers do l[1].Size = UDim2.fromOffset(a.size[1], a.size[2]) end
		if s.animator then
			local now = os.clock()
			s.animator:StepAnimations(now - (s.stepped or now))
			s.stepped = now
		end
		api.hold(500)
		if not s.loaded then
			s.loaded = true
			game:GetService("ContentProvider"):PreloadAsync({ s.screen })
		end
		game:GetService("RunService").PreRender:Wait()
		-- An animation goes on. A texture shows only once it was on view, so the first second is drawn again too.
		local out = { string.char(if s.animator or os.clock() - s.born < 1 then 1 else 0) }
		for _, l in s.layers do
			local image = game:GetService("AssetService"):CreateEditableImageAsync(Content.fromUri(l[1]:CaptureSnapshotAsync()))
			local size = image.Size
			table.insert(out, string.pack("<fII", l[2], size.X, size.Y))
			table.insert(out, buffer.tostring(image:ReadPixelsBuffer(Vector2.zero, size)))
			image:Destroy()
		end
		return table.concat(out)
	end
	local function preview(entry, a)
		local key = ("%s|%d|%s|%s"):format(a.path, a.index, tostring(a.context), tostring(a.rig))
		if not scene or scene.key ~= key then openScene(entry, a, key) end
		local s = scene
		s.busy = true
		local ok, out = pcall(draw, s, a)
		s.busy = false
		if scene ~= s then s.screen:Destroy() end
		return if ok then out else error(out)
	end

	local sessions, groups, notices = {}, nil, 0
	local function disconnect(entry)
		entry.progress:Disconnect()
		entry.connection:Disconnect()
		entry.connection = nil
	end
	local function cancel(path)
		local entry = sessions[path]
		if not entry then return end
		sessions[path] = nil
		closeScene()
		if entry.connection then
			disconnect(entry)
			send(entry.request, '"AssetResult"', false, "{}")
		end
		if entry.session then entry.session:Cancel() end
	end
	local dismissKey = "ReimportCallout_DontShowAgain"
	local function flag(name)
		local ok, value = pcall(game.GetFastFlag, game, name)
		return ok and value
	end
	-- Answers with what takes it away again.
	local function snackbar(path, message, kind)
		if not flag("StudioDialogManagerSnackbarQueue") then return function() end end
		notices += 1
		local dialogs = plugin:GetPluginComponent("DialogManager")
		local uri = { PluginId = "AssetImporter", Category = "Snackbar", ItemId = ("%s#%d"):format(path, notices) }
		-- A component has its methods only in a call, not as values.
		task.spawn(pcall, function() dialogs:ShowSnackbarAsync(uri, { Message = message, Type = kind }) end)
		return function() task.spawn(pcall, function() dialogs:HideSnackbarAsync(uri) end) end
	end
	pcall(game.DefineFastFlag, game, "ImporterPublishDraftAssetsOnInsert", false)
	for _, name in { "AmrImageVersioning", "AmrTextDocumentVersioning", "AssetImporterTextDocumentImport",
		"AssetImporterVersionedAnimationUx", "AssetImporterSaveAnimsToAnimSaves" } do
		pcall(game.DefineFastFlag, game, name, false)
	end
	local versions = {
		Mesh = game:GetEngineFeature("CinMeshVersioning"),
		Animation = game:GetEngineFeature("ImportAnimationVersions"),
		Image = flag("AmrImageVersioning") and flag("CinImageAssetVersioning"),
		TextDocument = flag("AmrTextDocumentVersioning") and flag("AssetImporterTextDocumentImport")
			and game:GetEngineFeature("AssetImportServicePickTextDocumentFileWithPrompt"),
	}
	if not api.test then
		local types = {}
		for kind, enabled in versions do
			if enabled then table.insert(types, kind) end
		end
		event(H:JSONEncode({ AssetVersionTypes = types }))
	end

	-- MeshPartContentPropertyItem (0x7bfa730): the part gets the size of its new mesh, and the
	-- pivot stays at the same spot of it.
	local function setMesh(part, new)
		local pivot, scale = part.PivotOffset, new.Size / part.Size
		local collision, fluid, render = part.CollisionFidelity, part.FluidFidelity, part.RenderFidelity
		part:ApplyMesh(new)
		part.CollisionFidelity, part.FluidFidelity, part.RenderFidelity = collision, fluid, render
		part.Size, part.PivotOffset = new.Size, pivot.Rotation + pivot.Position * scale
	end

	-- FileController.startVersionedAnimationImport and UpdateChecked. The
	-- session owns a single selected animation, even across a preset reset.
	local function selectAnimation(entry, selected)
		local root = entry.root
		local nodes = root:GetDescendants()
		if not selected then
			for _, node in nodes do
				if node:IsA("AnimationImportData") then selected = node break end
			end
		end
		assert(selected and selected:IsA("AnimationImportData"), "No animation in import tree")
		root.InsertInWorkspace, root.ShouldImport = false, false
		if not flag("AssetImporterVersionedAnimationUx") then root.AddModelToInventory = false end
		for _, node in nodes do node.ShouldImport = node == selected end
	end

	-- AssetInsertFramework.Utils.publishUploadResultsForInsert. Both imported
	-- and reimported models must pass the same publish and grant checks.
	function handlers._publishImport(upload)
		if (plugin:GetItem("GameId") or game.GameId) == 0 then return true end
		local ok, access = pcall(plugin.GetPluginComponent, plugin, "AssetAccessController")
		if not ok or not access then return true end
		local items = {}
		local function add(id, kind, creator, published)
			if type(id) == "number" then
				table.insert(items, { id, kind and kind.Name, creator, published })
			end
		end
		if game:GetEngineFeature("AimReportUploadedAssets") and upload.UploadedAssets then
			for _, asset in upload.UploadedAssets do
				add(asset.AssetId, asset.CreatorType, asset.CreatorId, asset.IsPublished)
			end
		else
			local seen = {}
			for key, id in upload.AssetIds or {} do
				if not seen[id] then
					seen[id] = true
					add(id, upload.AssetCreatorTypes and upload.AssetCreatorTypes[key],
						upload.AssetCreatorIds and upload.AssetCreatorIds[key],
						upload.AssetPublishedStates and upload.AssetPublishedStates[key])
				end
			end
		end
		if #items == 0 then return true end
		local hasLimit, cap = pcall(game.GetFastInt, game, "AssetAccessControllerGetAssetPublishStatesMaxIds")
		local ids, batches = api.importPlan(items, game.CreatorType.Name, game.CreatorId, if hasLimit then cap else 50)
		local failed = false
		for _, batch in batches do
			local success, failures = pcall(function() return access:PublishLatestDraftsAndWaitAsync(batch) end)
			if success and type(failures) == "table" then
				for _, id in failures do
					if type(id) == "number" then failed = true end
				end
			elseif tostring(failures):find("not available for this component", 1, true) then
				break
			else
				warn(`Could not publish draft assets, continuing without publishing them: {failures}`)
			end
		end
		if failed then
			warn("Some imported assets could not be published and will not be inserted")
			return false
		end
		local granted, failures = pcall(function() return access:ShareAccessToAssetsAsync(ids) end)
		if not granted or type(failures) ~= "table" then
			warn(`Failed to grant experience access to imported assets: {failures}`)
			return false
		end
		if next(failures) then
			warn("Some imported assets could not be granted to the experience and will not be inserted")
			return false
		end
		return true
	end
	-- UploadController.fireImportSuccessPluginEvent -> Reimport/Events._configureId.
	-- Both built-ins are stripped, so deliver the association directly.
	local associate = flag("EnableReimport")
		and select(2, pcall(game.DefineFastFlag, game, "ImporterSendReimportConfigOnUpload", false)) == true
		and select(2, pcall(game.DefineFastFlag, game, "ReimportSendReimportConfigOnUpload", false)) == true
	local function imported(model, root, config)
		if not associate or not config or root.MergeMeshes then return end
		local ok, err = pcall(handlers._saveReimport, model, config)
		if not ok then warn(err) end
	end
	local defaultKey = "AssetImporter_DefaultPreset"
	local maxPresets = game:DefineFastInt("AssetImportMaxPresetCount", 11)
	local maxName = game:DefineFastInt("AssetImportMaxPresetNameLength", 20)
	local function presetData(session, node)
		local data = session:CreatePresetFromData(node)
		data.Material = nil
		for _, fields in data do
			fields.ImportName, fields.ShouldImport = nil, nil
		end
		return data
	end
	-- saveImportedAnimations: the upload can outlive the session's keyframes.
	local function animations(session, name)
		if not flag("AssetImporterSaveAnimsToAnimSaves") then return end
		local ok, clips = pcall(function() return session:GetKeyframeSequences() end)
		if not ok or not clips or #clips == 0 then return end
		local prefix = name and name ~= "" and name .. "_"
		local copies = table.create(#clips)
		for i, clip in clips do
			local copy = clip:Clone()
			if prefix and copy.Name:sub(1, #prefix) == prefix then copy.Name = copy.Name:sub(#prefix + 1) end
			copies[i] = copy
		end
		return copies
	end

	local function saveAnimations(model, clips)
		if not clips or not model:IsA("Model") then return end
		local link = model:FindFirstChild("AnimSaves")
		if not link or not link:IsA("ObjectValue") then
			link = Instance.new("ObjectValue")
			link.Name = "AnimSaves"
			link.Parent = model
		end
		local folder = link.Value
		if not folder or not folder:IsA("ObjectValue") or folder.Value ~= model then
			local storage = game:GetService("ServerStorage")
			local root = storage:FindFirstChild("RBX_ANIMSAVES")
			if not root then
				root = Instance.new("Model")
				root.Name = "RBX_ANIMSAVES"
				root.Parent = storage
			end
			folder = Instance.new("ObjectValue")
			folder.Name = if model.Name == "" then "ImportedModel" else model.Name
			folder.Value = model
			folder.Parent = root
			link.Value = folder
		end
		for _, clip in clips do clip.Parent = folder end
	end

	serve("assetImport", function(request, a, raw)
		local service = game:GetService("AssetImportService")
		local function result(data)
			send(request, '"AssetResult"', false, H:JSONEncode(data))
		end
		if a.op == "reimport" then return handlers._reimport(request, a, result) end
		if a.op == "animation" then return handlers._animationImport(request, a, raw, result) end
		if a.op == "quality" then return handlers._assetQuality(a, result) end
		if a.op == "nestedPackage" then return handlers._nestedPackage(request, a, result) end
		if a.op == "notice" then
			snackbar(a.path, a.message, if a.success then nil else "Error")
			return result({})
		end
		local function presetList(data)
			local presets = service:GetAllPresets()
			local default = plugin:GetSetting(defaultKey)
			data.default = if presets[default] then default else ""
			data.limit, data.length = maxPresets, maxName
			data.presets = { "" }
			if presets["Last Imported"] then table.insert(data.presets, "Last Imported") end
			for name in presets do
				if name ~= "Last Imported" then table.insert(data.presets, name) end
			end
			result(data)
		end
		if a.op == "closePreview" then
			closeScene()
			return result({})
		end
		if a.op == "grant" then
			handlers._grantAsset(a.asset)
			return result({})
		end
		if a.op == "mesh" then
			local new = game:GetService("AssetService"):CreateMeshPartAsync(Content.fromUri(a.content))
			return record(request, "Set Mesh Data", function()
				for _, id in a.ids do setMesh(api.objs[id], new) end
			end)
		end
		if a.op == "dismissReimport" then
			plugin:SetSetting(dismissKey, true)
			return result({})
		end
		if a.op == "pick" then
			local paths
			if a.version then
				local kind = a.version.kind
				assert(versions[kind] and a.version.id > 0)
				a.version.ux = kind == "Animation" and flag("AssetImporterVersionedAnimationUx")
				if kind == "Image" then paths = { service:PickImageFileWithPrompt() }
				elseif kind == "TextDocument" then paths = { service:PickTextDocumentFileWithPromptAsync() }
				else paths = { service:PickMeshFileWithPrompt() } end
			else
				paths = if a.swap then { service:PickFileWithPromptAsync() } else service:PickMultipleFilesWithPrompt()
			end
			if not paths[1] or paths[1] == "" then return result({ paths = {} }) end
			if not groups then
				local ok, data = pcall(get, "https://apis.roblox.com/creator-home-api/v1/groups?surface=StudioAssetImporter")
				if ok and data.groups then
					groups = {}
					for _, group in data.groups do
						table.insert(groups, { id = tonumber(group.id), name = group.name })
					end
				end
			end
			return presetList({
				paths = paths, groups = groups, owner = game.CreatorId, version = a.version,
				dismissed = plugin:GetSetting(dismissKey) == true,
				text = flag("AssetImporterTextDocumentImport"),
				-- Src/Flags: these two modules define their flags; GetFastFlag fails until then.
				fold = select(2, pcall(game.DefineFastFlag, game, "RemoveCaseSensitiveFileExtensionCheck", false)) == true,
				clarity = select(2, pcall(game.DefineFastFlag, game, "ImportQueueUXClarity", false)) == true,
				animated = game:GetEngineFeature("AssetImportSupportAnimatedImages"),
				gif = game:GetEngineFeature("AssetImportServicePickAnimatedImageFileAllowGif"),
			})
		end
		if a.op == "cancel" then
			for _, path in a.paths do cancel(path) end
			return result({})
		end
		if a.op == "upload" then
			local params = a.params
			params.targetType = Enum.AssetType[params.targetType]
			params.creatorType = Enum.AssetCreatorType[params.creatorType]
			if params.creatorType == Enum.AssetCreatorType.User then
				params.creatorId = Studio:GetUserId()
			end
			local asset, err
			if a.version or game:GetEngineFeature("NewUploadApiParity") then
				asset, err = service:UploadVersionedAssetFromPathAsync(a.path, params, a.version or 0)
				asset = asset and asset.assetId
			else
				asset, err = service:UploadAssetFromPathAsync(a.path, params)
			end
			assert(asset, tostring(err))
			return result({ id = asset })
		end
		-- QuickImporter owns a private session, even for a path already in the queue.
		-- With `place` the file's mesh goes into the selected MeshParts, as SingleImportController's.
		local quick, hide, parts = a.op == "quick", nil, nil
		local function quickFailed(errors)
			hide()
			return result({ path = a.path, place = a.place, errors = errors or {
				[a.path] = H:JSONEncode({ httpResponse = {}, simpleErrorMessage = "Corrupted", operationId = -1 }),
			} })
		end
		local entry = sessions[a.path]
		if a.op == "find" then
			local model = entry and entry.model
			local camera = workspace.CurrentCamera
			if camera and model and model:IsA("Model") then
				camera:ZoomToExtents(model:GetPivot(), model:GetExtentsSize())
			end
			return result({})
		end
		if quick then
			if not a.path then return result({ file = service:PickMeshFileWithPrompt() }) end
			hide = snackbar(a.path, a.notice)
			local ok, session = pcall(service.StartSessionWithPathAsync, service, a.path)
			if not ok or not session then return quickFailed() end
			local root = session:GetImportTree()
			if not root then
				session:Cancel()
				return quickFailed()
			end
			root.AddModelToInventory = false
			for _, node in root:GetDescendants() do
				if node:IsA("AnimationImportData") then node.ShouldImport = false end
			end
			session.UploadSource = "QuickImport"
			if a.place ~= nil then
				parts = game:GetService("Selection"):Get()
				root.MergeMeshes, session.UploadSource = true, "Properties Import"
			end
			entry = { session = session, root = root }
		end
		if a.op == "preset" then
			if a.action == "Save" then
				local data = service:GetPreset(a.name) or {}
				for key, value in presetData(entry.session, entry.nodes[a.index]) do data[key] = value end
				service:SavePreset(a.name, data)
			elseif a.action == "Default" then
				plugin:SetSetting(defaultKey, if a.name == "" then "Studio Default" else a.name)
			elseif a.action == "Rename" and a.name ~= a.old then
				local data = service:GetPreset(a.old)
				service:SavePreset(a.name, data)
				service:RemovePreset(a.old)
				if plugin:GetSetting(defaultKey) == a.old then plugin:SetSetting(defaultKey, a.name) end
			elseif a.action == "Delete" then
				service:RemovePreset(a.old)
			end
			return presetList({ name = a.name })
		end
		if a.op == "start" then
			cancel(a.path)
			entry = { fields = a.fields }
			sessions[a.path] = entry
			local session = service:StartSessionWithPathAsync(a.path)
			if sessions[a.path] ~= entry then
				session:Cancel()
				return result({})
			end
			local mesh = a.version and a.version.kind == "Mesh"
			session.UploadSource = if mesh then "Properties Import" else "Universal Import"
			local root = session:GetImportTree()
			if not root then
				sessions[a.path] = nil
				session:Cancel()
				return result({ nodes = {} })
			end
			entry.session, entry.root, entry.version = session, root, a.version
			if a.preset ~= "" then session:ApplyPreset(service:GetPreset(a.preset)) end
			if mesh then
				root.InsertInWorkspace, root.VersionedAssetId = false, a.version.id
			else
				root.PreferredUploadId = a.creator
				if a.version then selectAnimation(entry) end
			end
		end
		local root = entry.root
		if a.op == "preview" then
			return send(request, '"AssetResult"', false, preview(entry, a))
		end
		closeScene()
		if quick or a.op == "commit" then
			local session = entry.session
			local version = entry.version
			if not quick and (not version or version.kind ~= "Mesh") then
				service:SavePreset("Last Imported", presetData(session, root))
			end
			if version and version.kind == "Animation" then
				local assigned = false
				root.InsertInWorkspace = false
				for _, node in root:GetDescendants() do
					if node:IsA("AnimationImportData") then
						local take = node.ShouldImport and not assigned
						node.VersionedAssetId = if take then version.id else 0
						node.ForceNewVersion = take
						assigned = assigned or take
					end
				end
				assert(assigned, "No animation selected")
			end
			local clips = if quick then nil else animations(session, a.name)
			entry.request = request
			entry.progress = session.UploadProgress:Connect(function(value)
				if entry.connection then event(H:JSONEncode({ ImportProgress = value }), request) end
			end)
			entry.connection = session.UploadComplete:Connect(function(upload)
				if not entry.connection then return end
				disconnect(entry)
				if hide then hide() end
				if not upload.Succeeded then
					if quick then return quickFailed(upload.ErrorMessages) end
					return result({ errors = upload.ErrorMessages })
				end
				local id = if version then version.id else upload.AssetIds and (upload.AssetIds[tostring(root.Id)] or upload.AssetIds["0"])
				local response = { id = id }
				if version or not root.InsertInWorkspace or not upload.Instance then
					return result(response)
				end
				if flag("ImporterPublishDraftAssetsOnInsert") then
					local ok, published = pcall(handlers._publishImport, upload)
					if not ok then return reply(request, { Fault = tostring(published) }) end
					if not published then return result(response) end
					if not quick and sessions[a.path] ~= entry then return result({}) end
				end
				local model = upload.Instance
				local insert = game:GetService("InsertService")
				if root.AddModelToInventory and root.ShouldImport then
					if not id then return reply(request, { Fault = "Missing uploaded asset ID" }) end
					model.SourceAssetId = id
					if root.ImportAsPackage then
						local ok, loaded = pcall(insert.LoadPackageAssetAsync, insert, "rbxassetid://" .. id)
						if not ok or not loaded or not loaded[1] then
							return reply(request, { Fault = "Error trying to insert asset from import" })
						end
						model = loaded[1]
						if not quick and sessions[a.path] ~= entry then model:Destroy() return result({}) end
					end
				end
				if parts then
					return record(request, "Updated meshpart assets", function()
						local new = if model:IsA("MeshPart") then model else model:FindFirstChildWhichIsA("MeshPart", true)
						-- updateInstances puts a copy with the old part's settings in its place. The part
						-- itself stays here, so that welds and scripts still find it.
						for _, part in parts do
							if not part:IsA("MeshPart") then continue end
							setMesh(part, new)
							part.TextureID = new.TextureID
							if a.place then part.CFrame = new.CFrame end
							for _, child in new:GetChildren() do child:Clone().Parent = part end
						end
						return { AssetImported = "{}" }
					end)
				end
				record(request, "Insert imported asset", function()
					insert:Insert(model)
					if not root.InsertWithScenePosition then
						local position = insertPosition()
						if model:IsA("Model") then model:MoveTo(position)
						elseif model:IsA("MeshPart") then model.Position = position end
					end
					saveAnimations(model, clips)
					imported(model, root, a.reimport)
					if quick then
						local camera = workspace.CurrentCamera
						if camera then
							if model:IsA("Model") then camera:ZoomToExtents(model:GetModelCFrame(), model:GetExtentsSize())
							else camera:ZoomToExtents(model.CFrame, model.Size) end
						end
					else
						entry.model = model
					end
					response.instance = idOf(model)
					return { AssetImported = H:JSONEncode(response) }
				end)
			end)
			local ok, err = pcall(session.Upload, session)
			if not ok and entry.connection then
				disconnect(entry)
				if quick then return quickFailed({ [a.path] = tostring(err) }) end
				error(err)
			end
			return
		end
		if a.op == "applyNode" then
			-- PresetController #10 preserves Material and ShouldImport, unlike a saved preset.
			local data = entry.nodes[a.index]:CreatePresetFromData()
			for _, fields in data do fields.ImportName = nil end
			entry.session:ApplyPreset(data)
		elseif a.op == "settings" then
			if a.preset then
				local preset = a.preset ~= "" and assert(service:GetPreset(a.preset), "Unknown import preset")
				local names = {}
				for _, node in entry.nodes do names[node] = node.ImportName end
				entry.session:Reset()
				for node, name in names do node.ImportName = name end
				if preset then entry.session:ApplyPreset(preset) end
				if entry.version and entry.version.kind == "Animation" then selectAnimation(entry) end
			end
			root.PreferredUploadId = a.creator
		elseif a.op == "edit" then
			local node = entry.nodes[a.index]
			if entry.version and entry.version.kind == "Animation" and a.field == "ShouldImport" then
				selectAnimation(entry, node)
			else
				local old, value = node[a.field], a.value
				if typeof(old) == "EnumItem" then value = old.EnumType[value]
				elseif a.pick then value = service:PickImageFileWithPrompt()
				elseif a.field == "AnimationIdForRestPose" then
					for _, clip in root:GetDescendants() do
						if clip:IsA("AnimationImportData") and clip.ImportName == value then value = clip.Id break end
					end
				end
				if value ~= nil and value ~= "" or a.field == "ExistingPackageId" then node[a.field] = value end
			end
		end
		local rows, avatar, custom = {}, entry.session:IsAvatar(), flag("CustomHumanoidEnabled")
		local emissive = game:GetEngineFeature("EnableEmissiveMask")
		local pbr = { NormalFilePath = true, MetalnessFilePath = true, RoughnessFilePath = true, EmissiveFilePath = true }
		entry.nodes = {}
		local function visit(node, depth)
			local fields, choices, statuses = {}, {}, {}
			for _, name in entry.fields[node.ClassName] or entry.fields.BaseImportData do
				local ok, v = pcall(function() return node[name] end)
				if not ok or pbr[name] and not node.IsPbr or name == "EmissiveFilePath" and not emissive then continue end
				if typeof(v) == "EnumItem" then
					fields[name] = v.Name
					choices[name] = {}
					local axis = if name == "WorldUp" then node.WorldForward elseif name == "WorldForward" then node.WorldUp else nil
					for _, item in v.EnumType:GetEnumItems() do
						-- DependencyHandler: up and forward never share an axis; R15 needs the joints of an avatar.
						if axis and item.Value % 3 == axis.Value % 3 then continue end
						if item.Name == "R15" and not avatar or item.Name == "CustomHumanoid" and not custom then continue end
						table.insert(choices[name], item.Name)
					end
				elseif name == "AnimationIdForRestPose" then
					choices[name] = {}
					for _, clip in root:GetDescendants() do
						if not clip:IsA("AnimationImportData") then continue end
						table.insert(choices[name], clip.ImportName)
						if clip.Id == v or not fields[name] then fields[name] = clip.ImportName end
					end
				else
					fields[name] = if typeof(v) == "Vector3" then string.format("%.2f, %.2f, %.2f", v.X, v.Y, v.Z) else v
				end
			end
			for _, s in node:GetStatuses() do
				table.insert(statuses, { level = s.Level, code = tostring(s.Type), context = s.Context })
			end
			table.insert(entry.nodes, node)
			table.insert(rows, { class = node.ClassName, name = node.ImportName, depth = depth,
				checked = node.ShouldImport, fields = fields, choices = choices, statuses = statuses })
			for _, child in node:GetChildren() do visit(child, depth + 1) end
		end
		visit(root, 0)
		local session, fields = entry.session, rows[1].fields
		fields.IsAvatar = avatar
		if not session:IsR15() then fields.RigScale = nil end
		if session:IsGltf() or not session:HasAnimation() then
			fields.RestPose, fields.AnimationIdForRestPose = nil, nil
		elseif not session:usesCustomRestPoseLua() then
			fields.AnimationIdForRestPose = nil
		end
		result({ nodes = rows })
	end)
	return meshBytes
end
