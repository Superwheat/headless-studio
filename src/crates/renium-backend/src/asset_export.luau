-- AssetExportController operates in the editing DataModel and signals asynchronously.
local function registerAssetExport(serve, send, event, H)
	local known, enabled = pcall(game.GetFastFlag, game, "DevAssetExport")
	event(H:JSONEncode({ DevAssetExport = known and enabled }))
	local animationModel, animationClip
	pcall(function()
		pcall(game.DefineFastFlag, game, "AnimationExportSupport", false)
		if not game:GetFastFlag("AnimationExportSupport") then return end
		pcall(game.DefineFastFlag, game, "AnimationExportUI", false)
		local show = game:GetFastFlag("AnimationExportUI")
		plugin:GetPluginComponent("AssetExportController").OnAnimationExportRequested:Connect(function(model, clip)
			if show then animationModel, animationClip = model, clip end
			event(H:JSONEncode({ AnimationExportRequested = show }))
		end)
	end)
	local permissionsPage = "https://create.roblox.com/docs/en-us/art/modeling/gltf-export#permissions"
	if pcall(game.DefineFastString, game, "PermissionsPage", permissionsPage) then
		permissionsPage = game:GetFastString("PermissionsPage")
	end
	local active
	local function cleanup()
		local job = active
		active = nil
		for _, signal in job.signals do signal:Disconnect() end
		for _, instance in job.temporary do instance:Destroy() end
		return job
	end
	local function finish(data)
		local job = cleanup()
		send(job.request, '"AssetResult"', false, H:JSONEncode(data))
	end

	local function folder(job, name, parent)
		local f = Instance.new("Folder")
		table.insert(job.temporary, f)
		f.Name, f.Parent = name, parent
		return f
	end

	-- AssetExport/Src/Util/createAttachments and createCages. Track only instances
	-- created for this invocation, even if a place contains identically named folders.
	local function includeGeometry(job, a)
		local roots = if a.selection then game:GetService("Selection"):Get() else {workspace}
		local seen, count = {}, 0
		if a.attachments then
			for _, root in roots do
				local folders = {}
				for _, item in root:GetDescendants() do
					local part = item.Parent
					if not (item:IsA("Attachment") and part:IsA("BasePart") and part.Parent) then continue end
					local name = item.Name:gsub("Attachment", "") .. "_Att"
					if seen[name] then continue end
					seen[name] = true
					if not folders[part] then
						local parent = if part.Parent:IsDescendantOf(root) then part.Parent else root
						folders[part] = folder(job, part.Name .. "_attachments", parent)
						folders[part]:SetAttribute("AttachmentFolder", true)
					end
					local ball = Instance.new("Part")
					ball.Name, ball.Size, ball.Shape = name, Vector3.new(0.1, 0.1, 0.1), Enum.PartType.Ball
					ball.CanCollide, ball.Anchored = false, true
					ball.Color = Color3.fromRGB(count % 256, math.floor(count / 256) % 256, math.floor(count / 65536) % 256)
					ball.CFrame, ball.Parent = item.WorldCFrame, folders[part]
					count += 1
				end
			end
		end
		if not a.cages then return end
		local insert = game:GetService("InsertService")
		local scale = game:DefineFastFlag("StudioExportScaleCages", false)
		local partial = game:DefineFastFlag("ExportPartialCages", false)
		for _, root in (if a.selection then roots else workspace:GetChildren()) do
			local meshes = {}
			for _, item in root:GetDescendants() do
				local part = item.Parent
				if not part:IsA("MeshPart") then continue end
				if item:IsA("WrapLayer") and item.ReferenceMeshId ~= "" then
					meshes[part.Name .. "_InnerCage"] = {part, item.ReferenceMeshId, item.ReferenceOrigin}
				end
				if (item:IsA("WrapLayer") or item:IsA("WrapTarget")) and item.CageMeshId ~= "" then
					meshes[part.Name .. "_OuterCage"] = {part, item.CageMeshId, item.CageOrigin}
				end
			end
			if not next(meshes) then continue end
			local cages = folder(job, "CagesForExport", root)
			for name, data in meshes do
				local part, id, origin = table.unpack(data)
				local ok, cage = pcall(insert.CreateMeshPartAsync, insert, id, Enum.CollisionFidelity.Default, Enum.RenderFidelity.Precise)
				if job ~= active then
					if ok then cage:Destroy() end
					return
				end
				if not ok then
					if not partial then error(cage) end
					warn("Failed to create cage for " .. name)
					continue
				end
				local factor = if scale then part.Size / part.MeshSize else Vector3.one
				cage.Name, cage.Parent = name, cages
				cage.CFrame = part.CFrame * CFrame.new(origin.Position * factor) * origin.Rotation
				cage.Size = cage.MeshSize * factor
			end
		end
	end

	serve("assetExport", function(request, a)
		local controller = plugin:GetPluginComponent("AssetExportController")
		if a.op == "cancel" then
			animationModel, animationClip = nil, nil
			if active then finish({ closed = true }) end
			controller:CancelExportInstigatedAsync()
			return send(request, '"AssetResult"', false, "{}")
		end
		if a.op == "select" then
			local classes = { Decal = {"Texture"}, MeshPart = {"MeshId","TextureID"},
				SurfaceAppearance = {"ColorMap","MetalnessMap","NormalMap","RoughnessMap"}, FileMesh = {"MeshId","TextureId"} }
			local selection = {}
			for _, item in workspace:GetDescendants() do
				for class, keys in classes do
					if not item:IsA(class) then continue end
					for _, key in keys do
						if tonumber(item[key]:match("%d+")) == a.id then
							table.insert(selection, item)
							break
						end
					end
				end
			end
			game:GetService("Selection"):Set(selection)
			-- selectAssetsWithId uses the part (or the immediate parent part),
			-- including its unrotated size. The shell's camera frames this box.
			local camera = workspace.CurrentCamera
			local low, high
			for _, item in selection do
				local part = if item:IsA("BasePart") then item else item.Parent
				if not part or not part:IsA("BasePart") then continue end
				local center, half = part.Position, part.Size / 2
				low = if low then low:Min(center - half) else center - half
				high = if high then high:Max(center + half) else center + half
			end
			if camera and low and (high - low).Magnitude >= 1e-5 then
				local center, size = (low + high) / 2, high - low
				camera.CameraType, camera.Focus = Enum.CameraType.Fixed, CFrame.new(center)
				local bounds = { {camera.Focus:GetComponents()}, {size.X, size.Y, size.Z} }
				return send(request, '"AssetResult"', false, H:JSONEncode({ bounds = bounds }))
			end
			return send(request, '"AssetResult"', false, "{}")
		end
		if active then finish({ closed = true }) end
		local job = { request = request, signals = {}, temporary = {} }
		active = job
		local function listen(signal, fn)
			table.insert(job.signals, signal:Connect(function(value)
				if active ~= job then return end
				local ok, err = pcall(fn, value)
				if not ok and active == job then finish({ error = tostring(err) }) end
			end))
		end
		local ok, err = pcall(function()
			local asyncObj = game:GetEngineFeature("AsyncObjExportEF")
			local progress = game:GetEngineFeature("GltfExportProgressEF")
			if a.op == "open" then
				if not asyncObj and a.format == "Obj" then
					-- setupAssetsDm only binds these actions with AsyncObjExportEF.
					-- The blocking place exporter has to run outside the editing VM.
					if not a.selection then return finish({ exportPlace = true }) end
					plugin:GetPluginComponent("Actions"):ActivateAsync({
						DataModel = "Standalone", PluginType = "Unknown", Category = "Actions",
						PluginId = "Export", ItemId = "ExportSelection",
					})
					if active == job then finish({ closed = true }) end
				else
					finish({ asyncObj = asyncObj, progress = progress, permissionsPage = permissionsPage,
						baseUrl = game:GetService("ContentProvider").BaseUrl,
						attachments = game:DefineFastFlag("CreateAttachmentsOnAssetDm3", false) })
				end
			elseif a.op == "permissions" then
				listen(controller.OnPermissionCheckFailed, function() finish({ closed = true }) end)
				listen(controller.OnPermissionCheckComplete, function()
					local data = controller:GetPermissionFailuresAsync()
					if active ~= job then return end
					local failures = {}
					for id, issue in data do
						table.insert(failures, { assetId = tonumber(id), assetType = issue.assetType, count = issue.count })
					end
					finish({ failures = failures })
				end)
				controller:StartPermissionCheckAsync(a.selection)
			elseif a.op == "pick" then
				listen(controller.OnExportFileNameInputted, function(path) finish({ path = path }) end)
				listen(controller.OnFileSelectCanceled, function()
					animationModel, animationClip = nil, nil
					finish({ closed = true })
				end)
				if asyncObj then controller:SelectExportFileNameAsync(a.format)
				else controller:DEPRECATED_SelectExportFileNameAsync() end
			elseif a.op == "export" then
				includeGeometry(job, a)
				if active ~= job then return end
				listen(controller.OnExportCompleteSuccess, function() finish({ success = true }) end)
				listen(controller.OnExportErrored, function() finish({ success = false }) end)
				if progress then
					listen(controller.OnExportProgress, function(value)
						event(H:JSONEncode({ ExportProgress = value }))
					end)
				end
				if a.animation then
					local model, clip = animationModel, animationClip
					animationModel, animationClip = nil, nil
					if not model or not clip then return finish({ closed = true }) end
					controller:ExportModelWithAnimationAsync(model, clip, a.settings, a.path)
				elseif asyncObj then controller:StartExportAsync(a.selection, a.format, a.settings, a.path)
				else controller:DEPRECATED_StartExportAsync(a.selection, a.settings, a.path) end
			end
		end)
		if not ok and active == job then
			cleanup()
			error(err)
		end
	end)
end
