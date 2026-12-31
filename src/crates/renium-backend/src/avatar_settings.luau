--!optimize 2
local function bindAvatarSettings(serve, reply, record, event, H)
	-- The shell owns the form. Keep a live binding to the active Edit VM's rule instances
	-- only while the dock is visible. Changes made through Undo and Redo use the same path.
	local avatarConnections, avatarFields = {}, {}
	local editUnsaved, writeOverrides, renamed, placeRules, publishAsync
	local function avatarSnapshot()
		local settings = game:GetService("AvatarSettings")
		local ok, schema = pcall(function() return settings.RulesSchemaVersion end)
		local lcc = game:GetEngineFeature("EnableAvatarSettingsLCC")
		local disabled = game:GetEngineFeature("AvatarSettingsConsistentGameplayKillSwitch")
		local state = {
			disableConsistent = disabled,
			removeLegacy = not disabled and game:GetFastFlag("AvatarSettingsRemoveLegacyCollisionMode"),
			useCollider = not disabled and game:GetFastFlag("AvatarSettingsConsistentGameplayUseCollider"),
			shortCollider = game:GetFastFlag("ColliderHeight"),
			hitbox = game:GetEngineFeature("AvatarSettingsHitbox"),
			onDeath = game:GetEngineFeature("AvatarSettingsBodyPartsCollidableOnDeath"),
			crouch = lcc and game:GetEngineFeature("AvatarSettingsCrouchSprintStrafe"),
			reach = lcc and game:GetEngineFeature("AvatarSettingsReachHold"),
			turn = lcc and game:GetEngineFeature("AvatarSettingsTurning"),
			gameId = game.GameId,
			loaded = settings.Loaded or (editUnsaved and game.GameId == 0),
			editUnsaved = editUnsaved,
			placeRules = placeRules,
			renamed = renamed,
			cycle = game:GetFastFlag("AvatarSettingsPreviewStandardWalkAnimation"),
			removal = game:GetFastFlag("AvatarSettingsPreviewRemovalHighlight") and game:GetEngineFeature("AvatarSettingsPreviewLayeredClothingRemovalRule"),
			motion = game:GetEngineFeature("AvatarSettingsHighFidelityMotion"),
			motionR6 = game:GetEngineFeature("AvatarSettingsHighFidelityMotionR6"),
			layering = game:GetEngineFeature("AvatarSettingsClothingEditorLayering"),
			overrides = writeOverrides and ok and (schema >= 3 or
				(game.GameId == 0 and game:GetEngineFeature("AvatarSettingsOverridesSchemaWithoutUniverse"))),
		}
		for key, field in avatarFields do
			local value = field[1][field[2]]
			local kind = typeof(value)
			if kind == "EnumItem" then value = value.Name
			elseif kind == "Vector3" then value = { value.X, value.Y, value.Z }
			elseif kind == "NumberRange" then value = { value.Min, value.Max }
			end
			state[key] = value
		end
		return { AvatarSettings = state }
	end

	local preview
	local originals = {}
	local function avatarModel(spec)
		local players = game:GetService("Players")
		local description = players:GetHumanoidDescriptionFromOutfitIdAsync(spec.outfitId)
		for _, accessory in spec.accessories do
			accessory.AccessoryType = Enum.AccessoryType[accessory.AccessoryType]
		end
		if spec.keepDefaultAccessories then
			for _, accessory in description:GetAccessories(true) do
				local kind = accessory.AccessoryType.Name
				if kind == "Hair" or kind == "Eyebrow" or kind == "Eyelash" then
					table.insert(spec.accessories, accessory)
				end
			end
		end
		if spec.shirtId then description.Shirt = spec.shirtId end
		if spec.pantsId then description.Pants = spec.pantsId end
		description:SetAccessories(spec.accessories, true)
		for key, value in spec.scaleData or {} do description[key] = value end
		local model = players:CreateHumanoidModelFromDescriptionAsync(description, Enum.HumanoidRigType[spec.defaultHumanoidRigType])
		model.Name = spec.name
		return model
	end

	local function bodyBounds(humanoid)
		if humanoid.RigType == Enum.HumanoidRigType.R6 then return humanoid.Parent:GetBoundingBox() end
		return humanoid:ComputeR15BodyBoundingBox()
	end

	-- The Edit VM owns these objects. The shell selects the effect, its page,
	-- the animation sequence and the timing of each crossfade.
	local selection
	local selectionChanged, animationStep
	local tracks, boxes, highlights = {}, {}, {}
	local avatarMarker = "RBX_AvatarPreviewer_TestingAvatar_AvatarSettings"
	local animateMarker = "RBX_AvatarPreviewer_TestingAnimateScript_AvatarSettings"
	local backup = "RBX_AvatarPreview_TestingBackup_AvatarSettings"
	local wasEnabled = "RBX_AvatarPreview_WasEnabled_AvatarSettings"
	local function restore(parent, name, marker)
		for _, child in parent:GetChildren() do
			if child:GetAttribute(marker) then
				child:Destroy()
			elseif child.Name == name .. "_Backup_AvatarSettings" and child:GetAttribute(backup) then
				child.Name = name
				child:SetAttribute(backup, nil)
				if child:IsA("LocalScript") and child:GetAttribute(wasEnabled) ~= nil then
					child.Enabled = child:GetAttribute(wasEnabled)
					child:SetAttribute(wasEnabled, nil)
				end
			end
		end
	end
	local function resetTest()
		local starter = game:GetService("StarterPlayer")
		restore(starter, "StarterCharacter", avatarMarker)
		local scripts = starter:FindFirstChildWhichIsA("StarterCharacterScripts")
		if scripts then restore(scripts, "Animate", animateMarker) end
		return starter
	end
	local function selectedAvatar()
		local m = selection.ActiveInstance
		if preview and m and m.Parent == preview and m:IsA("Model") and m:FindFirstChild("Humanoid") and m.Humanoid:IsA("Humanoid") then
			return m
		end
	end
	local function showCollision(model, visible)
		local function show(part, hit)
			part.Transparency = if visible then 0.5 else 1
			part.Color = if not visible then Color3.fromRGB(163,162,165) elseif hit then Color3.fromRGB(0,176,80) else Color3.fromRGB(0,139,219)
		end
		for _, name in { "CollisionPart", "CollisionHead", "CollisionTorso", "CollisionLeftLeg", "CollisionRightLeg", "CollisionLeftArm", "CollisionRightArm" } do
			local part = model:FindFirstChild(name, true)
			if part and part:IsA("BasePart") then show(part, false) end
		end
		if game:GetEngineFeature("AvatarSettingsHitbox") then
			for _, part in model:GetChildren() do
				if part.Name == "HitboxPart" and part:IsA("BasePart") and part:GetAttribute("RBXAvatarRulesHitbox") == true then
					return show(part, true)
				end
			end
		end
	end
	local function prepareTest(model, rules)
		local starter = resetTest()
		local original = starter:FindFirstChild("StarterCharacter")
		if original then
			original.Name = "StarterCharacter_Backup_AvatarSettings"
			original:SetAttribute(backup, true)
		end
		local testing = model:Clone()
		testing.Name = "StarterCharacter"
		testing:SetAttribute(avatarMarker, true)
		testing.Parent = starter
		local scripts = starter:FindFirstChildWhichIsA("StarterCharacterScripts")
		local source = testing:FindFirstChild("Animate")
		if scripts and source then
			local prior = scripts:FindFirstChild("Animate")
			if prior and prior:IsA("LocalScript") then
				prior.Name = "Animate_Backup_AvatarSettings"
				prior:SetAttribute(backup, true)
				prior:SetAttribute(wasEnabled, prior.Enabled)
				prior.Enabled = false
			end
			local animate = source:Clone()
			animate:SetAttribute(animateMarker, true)
			animate.Parent = scripts
			source:Destroy()
		end
		testing.Humanoid:ApplyAvatarRules(rules)
		showCollision(testing, false)
	end

	local function clearEffects()
		if animationStep then animationStep:Disconnect() animationStep = nil end
		for animator, track in tracks do
			track:Stop(0)
			track:Destroy()
			if animator.Parent then
				animator:StepAnimations(0)
				for _, joint in animator.Parent.Parent:GetDescendants() do
					if joint:IsA("Motor6D") then joint.Transform = CFrame.new() end
				end
			end
		end
		table.clear(tracks)
		for _, part in boxes do part:Destroy() end
		for _, mark in highlights do mark:Destroy() end
		table.clear(boxes)
		highlights = {}
	end
	local function animateModels(id, fade)
		if id == 0 then return end
		local clip = Instance.new("Animation")
		clip.AnimationId = "rbxassetid://" .. id
		for model in originals do
			local animator = model.Humanoid:FindFirstChildOfClass("Animator")
			if animator then
				local track = animator:LoadAnimation(clip)
				track:Play(fade)
				local old = tracks[animator]
				tracks[animator] = track
				if old then
					old:Stop(fade)
					task.delay(fade, function() old:Destroy() end)
				end
			end
		end
		clip:Destroy()
		if not animationStep and next(tracks) then
			animationStep = game:GetService("RunService").Heartbeat:Connect(function(dt)
				for animator in tracks do
					if animator:IsDescendantOf(workspace) then animator:StepAnimations(dt) end
				end
			end)
		end
	end
	local function applyEffects(e, rules)
		clearEffects()
		local active = highlights
		local limit = e.highlight and rules:FindFirstChildWhichIsA(e.highlight)
		for model in originals do
			local humanoid = model.Humanoid
			showCollision(model, e.movement)
			if e.bounds then
				local cf, size = bodyBounds(humanoid)
				if humanoid.RigType == Enum.HumanoidRigType.R6 then
					cf, size = model:GetPivot() - Vector3.new(0,2,0), Vector3.new(4,5,1)
				end
				local box = Instance.new("Part")
				box.Name = model.Name .. "BoundingBoxPart"
				box:AddTag("AvatarPreviewBoundingBox")
				box.Color = Color3.fromRGB(0,139,219)
				box.Material = Enum.Material.SmoothPlastic
				box.Transparency = 0.7
				box.CFrame = cf
				box.Size = size * (Vector3.one + Vector3.new(table.unpack(e.bounds)) * 0.02)
				local joint = Instance.new("RigidConstraint", box)
				joint.Attachment0 = Instance.new("Attachment", box)
				joint.Attachment0.Position = cf:PointToObjectSpace(model.PrimaryPart.Position)
				joint.Attachment1 = model.PrimaryPart:FindFirstChild("Attachment") or Instance.new("Attachment", model.PrimaryPart)
				box.Parent = preview
				table.insert(boxes, box)
			end
			for _, item in model:GetChildren() do
				if limit and item:IsA("Accessory") and item:FindFirstChild("Handle") then
					local layered = item.Handle:FindFirstChildWhichIsA("WrapLayer") ~= nil
					if layered == (e.highlight == "AvatarClothingRules") then
						local ok, removed = pcall(function()
							if layered then return limit:WillLimitLayeredAccessoryAsync(humanoid, item) end
							return limit:willRemoveAccessory(humanoid, item)
						end)
						if active ~= highlights then return end
						if ok and removed and item.Parent == model then
							local mark = Instance.new("Highlight")
							mark.Name = "AccessoryHighlight"
							mark.FillColor = Color3.fromRGB(255,0,0)
							mark.OutlineColor = Color3.new(1,1,1)
							mark.FillTransparency, mark.OutlineTransparency = 0.5, 0.5
							mark.Adornee = item.Handle
							mark:AddTag("AvatarPreviewRemovalHighlight")
							mark.Parent = item.Handle
							table.insert(highlights, mark)
						end
					end
				end
			end
		end
		animateModels(e.animation, 0)
	end


	local function closeAvatarPreview()
		if preview then
			clearEffects()
			if selectionChanged then selectionChanged:Disconnect() selectionChanged = nil end
			table.clear(originals)
			preview:Destroy()
			preview = nil
		end
	end

	local function measure(model)
		local cf, size = bodyBounds(model.Humanoid)
		local offset = cf.Position - model:GetPivot().Position
		return { size.X, size.Y, size.Z, offset.X, offset.Y, offset.Z }
	end

	local function avatarBounds(model, rules, refresh)
		local humanoid = model:FindFirstChildWhichIsA("Humanoid")
		local floor
		if refresh then
			local cf, size = bodyBounds(humanoid)
			floor = cf.Y - size.Y / 2
			humanoid:ApplyDescriptionResetAsync(originals[model]:Clone())
		else
			originals[model] = humanoid:GetAppliedDescription()
		end
		humanoid:ApplyAvatarRules(rules)
		if not refresh then return measure(model) end
		local cf, size = bodyBounds(humanoid)
		model:PivotTo(model:GetPivot() + Vector3.yAxis * (floor - cf.Y + size.Y / 2))
	end

	local function animationId(id, clip)
		local asset = game:GetService("InsertService"):LoadAsset(id)
		local anim = clip and asset:FindFirstChild(clip, true)
		if not anim or not anim:IsA("Animation") then anim = asset:FindFirstChildWhichIsA("Animation", true) end
		local value = anim and tonumber(string.match(anim.AnimationId, "%d+"))
		asset:Destroy()
		return value
	end

	local clips = { RunAnimation=true, WalkAnimation=true, FallAnimation=true, JumpAnimation=true,
		IdleAnimation=true, SwimAnimation=true, ClimbAnimation=true, MoodAnimation=true }
	local function lookupAsset(a)
		local marketplace = game:GetService("MarketplaceService")
		local ok, product = pcall(marketplace.GetProductInfoAsync, marketplace, a.lookup)
		if ok then
			local kind = Enum.AssetType:FromValue(product.AssetTypeId).Name
			if a.animation and clips[kind] then
				return { kind = "Animation", id = animationId(a.lookup, a.clip) }
			end
			return { kind = kind, id = a.lookup }
		elseif a.head then
			local bundle = game:GetService("AssetService"):GetBundleDetailsAsync(a.lookup)
			if bundle.BundleType ~= "DynamicHead" then return false end
			for _, item in bundle.Items do
				if item.Type ~= "UserOutfit" then continue end
				local desc = game:GetService("Players"):GetHumanoidDescriptionFromOutfitIdAsync(item.Id)
				local parts = {}
				if desc.MoodAnimation > 0 then parts.Mood = animationId(desc.MoodAnimation) end
				for _, accessory in desc:GetAccessories(true) do
					local kind = accessory.AccessoryType.Name
					if kind == "Eyebrow" or kind == "Eyelash" then parts[kind] = accessory.AssetId end
				end
				return { kind = "DynamicHead", id = desc.Head, parts = parts }
			end
		end
		return false
	end

	serve("avatarSettings", function(request, a)
		local settings = game:GetService("AvatarSettings")
		if a.resetTest then
			resetTest()
			return reply(request, { AvatarSettings = {} })
		elseif a.test and preview then
			local model = selectedAvatar()
			if model then
				local ok, err = pcall(prepareTest, model, settings:FindFirstChildWhichIsA("AvatarRules"))
				if not ok then resetTest() error(err) end
			end
			return reply(request, { AvatarSettings = { testReady = model ~= nil } })
		elseif a.select and preview then
			selection:Set({ preview })
			return reply(request, { AvatarSettings = {} })
		elseif a.effects or a.cycleId then
			if preview then
				if a.effects then applyEffects(a.effects, settings:FindFirstChildWhichIsA("AvatarRules"))
				else animateModels(a.cycleId, a.fade) end
			end
			return reply(request, { AvatarSettings = { animating = next(tracks) ~= nil } })
		elseif a.lookup then
			local ok, result = pcall(lookupAsset, a)
			return reply(request, { AvatarSettings = { asset = ok and result or false } })
		elseif a.preview ~= nil then
			closeAvatarPreview()
			if not a.preview then return reply(request, { AvatarSettings = { preview = false } }) end
			local folder = Instance.new("Folder")
			folder.Name = "AvatarPreview"
			folder.Archivable = false
			folder:AddTag("AvatarSettingsPreviewFolder")
			preview = folder
			for _, spec in a.preview do
				local ok, model = pcall(avatarModel, spec)
				if not ok then
					if preview == folder then closeAvatarPreview() end
					error(model)
				end
				if preview ~= folder then
					model:Destroy()
					return reply(request, { AvatarSettings = { preview = false } })
				end
				model.Parent = folder
			end
			-- Humanoid:ApplyAvatarRules resolves the service through its DataModel.
			folder.Parent = workspace.CurrentCamera
			selection = game:GetService("Selection")
			selectionChanged = selection.SelectionChanged:Connect(function()
				event(H:JSONEncode({ AvatarSettings = { selected = selectedAvatar() ~= nil } }))
			end)
		end
		if (a.preview or a.refresh or a.reset) and preview then
			clearEffects()
			local folder = preview
			local bounds = {}
			local rules = settings:FindFirstChildWhichIsA("AvatarRules")
			local clone = not a.reset and game:GetFastFlag("AvatarSettingsPreviewRemovalHighlight") and game:GetEngineFeature("AvatarSettingsPreviewLayeredClothingRemovalRule")
			if clone then
				rules = rules:Clone()
				local clothing = rules:FindFirstChildWhichIsA("AvatarClothingRules")
				local accessory = rules:FindFirstChildWhichIsA("AvatarAccessoryRules")
				if clothing and clothing.ClothingMode == Enum.AvatarSettingsClothingMode.CustomLimit then
					clothing.ClothingMode = Enum.AvatarSettingsClothingMode.PlayerChoice
				end
				if accessory and accessory.LimitMethod == Enum.AvatarSettingsAccessoryLimitMethod.Remove then
					accessory.AccessoryMode = Enum.AvatarSettingsAccessoryMode.PlayerChoice
				end
			end
			local ok, err = pcall(function()
				for i, model in folder:GetChildren() do
					if not model:IsA("Model") then continue end
					bounds[i] = if a.reset then measure(model) else avatarBounds(model, rules, a.refresh)
					if preview ~= folder then return end
				end
			end)
			if clone then rules:Destroy() end
			if preview ~= folder then return reply(request, { AvatarSettings = { preview = false } }) end
			if not ok then closeAvatarPreview() error(err) end
			return reply(request, { AvatarSettings = if a.refresh then { preview = true } else { bounds = bounds } })
		elseif a.placement and preview then
			local camera = workspace.CurrentCamera.CFrame
			local right = camera.XVector
			local frame = CFrame.fromMatrix(camera.Position, -right, Vector3.yAxis)
			local size = Vector3.new(table.unpack(a.placement.size))
			local floor = workspace:Raycast(camera.Position, -Vector3.yAxis * size.Y / 2)
			if floor and floor.Distance < size.Y / 2 then
				local lift = size.Y / 2 - floor.Distance + a.placement.padding
				frame += Vector3.yAxis * (if floor.Normal.Y >= 0 then lift else -lift)
			end
			local delta = camera.LookVector * a.placement.distance
			local hit = workspace:Blockcast(frame, size, delta)
			local target = camera.Position + delta
			if hit then
				local origin = Vector3.new(camera.X, hit.Position.Y + size.Y / 2, camera.Z)
				target = origin + frame.LookVector * (hit.Position - origin):Dot(frame.LookVector)
			end
			for i, model in preview:GetChildren() do
				model:PivotTo(CFrame.new(target) * frame.Rotation * CFrame.new(table.unpack(a.placement.offsets[i])))
			end
			return reply(request, { AvatarSettings = { preview = true } })
		elseif a.watch ~= nil then
			closeAvatarPreview()
			for _, c in avatarConnections do c:Disconnect() end
			table.clear(avatarConnections)
			table.clear(avatarFields)
			if not a.watch then return reply(request, { AvatarSettings = {} }) end
			if editUnsaved == nil then
				game:DefineFastFlag("AvatarSettingsRemoveLegacyCollisionMode", false)
				game:DefineFastFlag("AvatarSettingsConsistentGameplayUseCollider", false)
				game:DefineFastFlag("ColliderHeight", false)
				game:DefineFastFlag("AvatarSettingsPreviewStandardWalkAnimation", false)
				game:DefineFastFlag("AvatarSettingsPreviewRemovalHighlight", false)
				game:DefineFastFlag("AvatarSettingsEditUnsavedPlace", false)
				editUnsaved = game:GetFastFlag("AvatarSettingsEditUnsavedPlace")
				game:DefineFastFlag("AvatarSettingsWriteOverrides", false)
				writeOverrides = game:GetFastFlag("AvatarSettingsWriteOverrides") and game:GetEngineFeature("AvatarSettingsApiCleanup")
				renamed = game:GetEngineFeature("AvatarSettingsClothingOverrideRenames")
				placeRules = game:GetEngineFeature("AvatarSettingsPlaceAvatarRules")
				game:DefineFastFlag("AvatarSettingsGatePublishOnResult", false)
				publishAsync = game:GetFastFlag("AvatarSettingsGatePublishOnResult") and game:GetEngineFeature("AvatarSettingsPublishAsync")
			end
			local pending = false
			local function changed()
				if pending then return end
				pending = true
				task.defer(function()
					pending = false
					if #avatarConnections > 0 then event(H:JSONEncode(avatarSnapshot())) end
				end)
			end
			local function watch(signal)
				table.insert(avatarConnections, signal:Connect(changed))
			end
			watch(game:GetPropertyChangedSignal("GameId"))
			watch(settings:GetPropertyChangedSignal("Loaded"))
			if settings.Loaded or (editUnsaved and game.GameId == 0) then
				local function rule(parent, class)
					local obj = parent:FindFirstChildWhichIsA(class)
					if not obj then
						obj = Instance.new(class)
						if class == "AvatarRules" then obj.Name = "DefaultAvatarRules" end
						obj.Parent = parent
					end
					return obj
				end
				local root = rule(settings, "AvatarRules")
				for class, names in a.watch do
					local obj = if class == "AvatarRules" then root else rule(root, class)
					watch(obj.Changed)
					for _, name in names do
						if pcall(function() return obj[name] end) then
							avatarFields[class .. "." .. name] = { obj, name }
						end
					end
				end
			end
		elseif a.edits then
			return record(request, "AvatarSettings", function()
				for key, value in a.edits do
					local field = assert(avatarFields[key], key)
					local obj, name = field[1], field[2]
					local old = obj[name]
					if typeof(old) == "EnumItem" then value = old.EnumType[value]
					elseif typeof(old) == "Vector3" then value = Vector3.new(table.unpack(value))
					elseif typeof(old) == "NumberRange" then value = NumberRange.new(table.unpack(value))
					end
					obj[name] = value
				end
				return avatarSnapshot()
			end)
		elseif a.placeClasses then
			assert(placeRules and a.gameId == game.GameId and game.GameId ~= 0 and settings.Loaded)
			local starter = game:GetService("StarterPlayer")
			local storage = game:GetService("ReplicatedStorage")
			local existing = starter.PlaceAvatarRules
			local named = storage:FindFirstChild("PlaceAvatarRules")
			if (existing or named) and not a.replace then
				return reply(request, { AvatarSettings = { placeResult = "ExistingTree" } })
			end
			return record(request, "AvatarSettings Create Place Settings", function()
				local root = Instance.new("AvatarRules")
				root.Name = "PlaceAvatarRules"
				for _, class in a.placeClasses do
					local copy = Instance.new(class)
					for _, field in avatarFields do
						local obj, name = field[1], field[2]
						if obj.ClassName == class then copy[name] = obj[name] end
					end
					copy.Parent = root
				end
				local removed = {}
				local function remove(obj)
					table.insert(removed, obj:GetFullName())
					obj:Destroy()
				end
				if existing then remove(existing) end
				if named and named ~= existing then remove(named) end
				root.Parent = storage
				starter.PlaceAvatarRules = root
				return { AvatarSettings = { placeResult = "Created", removed = table.concat(removed, ", ") } }
			end)
		elseif a.discard then
			settings:Discard()
		elseif a.publish then
			assert(a.publish == game.GameId and game.GameId ~= 0 and settings.Loaded)
			if publishAsync then settings:PublishAsync() else settings:Publish() end
		end
		reply(request, avatarSnapshot())
	end)
end
