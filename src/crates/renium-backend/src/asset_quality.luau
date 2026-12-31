-- AssetQualityValidation/Bin/Asset. Keep selections and engine objects in the editing VM.
local function flag(name)
	pcall(game.DefineFastFlag, game, name, false)
	return select(2, pcall(game.GetFastFlag, game, name)) == true
end
local function selection()
	local items = game:GetService("Selection"):Get()
	local selected, roots = {}, {}
	for _, item in items do selected[item] = true end
	for _, item in items do
		local parent = item.Parent
		while parent and not selected[parent] do parent = parent.Parent end
		if not parent then table.insert(roots, item) end
	end
	return roots
end

local function categoryKey(item, layered)
	local kind = item.ClassName
	if kind == "Accessory" then
		kind = if layered then "Accessory_Layered" else "Accessory_Rigid"
	end
	return "AssetQualityValidation_LastCategory_" .. kind
end

local bundles
local function categories(item)
	local choices = {}
	if item.ClassName == "Model" then
		if not bundles then
			local domain = game:GetService("ContentProvider").BaseUrl:match("://[^.]+%.([^/]+)")
			local ok, metadata = pcall(get, "https://itemconfiguration." .. domain .. "/v1/bundles/metadata")
			if not ok or type(metadata) ~= "table" or type(metadata.allowedBundleTypeSettings) ~= "table" then return choices end
			bundles = metadata.allowedBundleTypeSettings
		end
		for _, name in { "Body", "DynamicHead" } do
			if bundles[name] then
				local allowed = {}
				for kind in bundles[name].allowedAssetTypeSettings or {} do table.insert(allowed, kind) end
				table.insert(choices, { id = "bundle:" .. name, text = name, allowed = allowed })
			end
		end
	elseif item.ClassName == "Accessory" then
		for _, kind in Enum.AssetType:GetEnumItems() do
			table.insert(choices, { id = kind.Value, text = kind.Name })
		end
	end
	return choices
end

-- SplitHumanoidRigDescriptionForUpload.fixUploadInstance. Resolve joints before
-- stripping constraints. Every instance touched here belongs to the clone.
local function splitRig(copy, parts)
	local rig = copy:FindFirstChildWhichIsA("HumanoidRigDescription")
	if not rig then return end
	for _, name in parts do
		local part = copy:FindFirstChild(name)
		if not part then continue end
		local target = part:FindFirstChildWhichIsA("HumanoidRigDescription") or Instance.new("HumanoidRigDescription")
		target.Parent = part
		if name == "LowerTorso" then target.OriginOffset = rig.OriginOffset end
		for _, label in target:GetContainedJointLabels(name) do
			local joint = rig:GetJoint(label)
			if not joint then continue end
			if joint:IsA("AnimationConstraint") then
				local a, b = joint.Attachment0, joint.Attachment1
				if a and a:IsDescendantOf(part) then joint = a
				elseif b and b:IsDescendantOf(part) then joint = b
				else continue end
			end
			target:SetJoint(label, joint)
			target:SetTposeAdjustment(label, rig:GetTposeAdjustment(label))
			target:SetJointSize(label, rig:GetJointSize(label))
			target:SetJointRangeMin(label, rig:GetJointRangeMin(label))
			target:SetJointRangeMax(label, rig:GetJointRangeMax(label))
		end
	end
	for _, digits in rig:GetChildren() do
		if digits:IsA("DigitsRigDescription") then
			local hand = copy:FindFirstChild(digits.Side.Name .. "Hand")
			if hand then digits:Clone().Parent = hand end
		end
	end
end

local function prepareClone(item, plan)
	local copy = item:Clone()
	local descendants = copy:GetDescendants()
	table.insert(descendants, copy)
	local split = game:GetEngineFeature("EngineSplitHumanoidRigDescriptionInUpload")
	if split and plan then splitRig(copy, plan.rig) end
	for _, child in descendants do
		if child.Parent and (child:IsA("Motor6D") or child.Name == "OriginalSize" or child.Name == "OriginalPosition"
			or (child:IsA("Weld") and child.Name == "AccessoryWeld")
			or (split and (child:IsA("Constraint") or child:IsA("NoCollisionConstraint")))) then
			child:Destroy()
			continue
		end
		if child:IsA("BasePart") then child.Velocity, child.RotVelocity = Vector3.zero, Vector3.zero end
		local accessory = child.Parent and child.Parent:IsA("Accessory")
		if child:IsA("MeshPart") and not accessory and child.TextureID == "" and not child:FindFirstChildWhichIsA("SurfaceAppearance") then
			Instance.new("SurfaceAppearance").Parent = child
		end
		if accessory and child.Name == "Handle" and (child:IsA("MeshPart") or child:IsA("Part")) then
			for name in child:GetAttributes() do child:SetAttribute(name, nil) end
		end
	end
	return copy
end

local function validationInputs(item, category, plan)
	local copy = prepareClone(item, plan)
	local models, ids = {}, {}
	if plan then
		for _, group in plan.groups do
			local model = Instance.new("Model")
			local root = model
			if group.folders then
				root = Instance.new("Folder")
				root.Name, root.Parent = "R15ArtistIntent", model
			end
			for _, name in group.parts do
				local part = copy:FindFirstChild(name)
				if part then part.Parent = root end
			end
			if #root:GetChildren() == 0 then model:Destroy() continue end
			if group.folders then
				local fixed = root:Clone()
				fixed.Name, fixed.Parent = "R15Fixed", model
				local r6 = Instance.new("Folder")
				r6.Name, r6.Parent = "R6", model
			end
			table.insert(models, model)
			table.insert(ids, Enum.AssetType[group.kind].Value)
		end
		if #models > 0 then
			copy:Destroy()
			return models, ids
		end
		warn("[AssetQualityValidation] Failed to split bundle type", category:sub(8), "for", item.Name, "- falling back to Model type")
	end
	local model = Instance.new("Model")
	model.Name, copy.Parent = item.Name, model
	return { model }, { if type(category) == "number" and category > 0 then category else 10 }
end

local function validate(item, category, plan)
	local quality = game:GetService("AssetQualityService")
	local bundle = category == "bundle:Body" or category == "bundle:DynamicHead"
	if game:GetEngineFeature("EngineUGCValidationConsumerEntrypoint") then
		local bundleId = if category == "bundle:Body" then Enum.BundleType.BodyParts.Value
			elseif category == "bundle:DynamicHead" then Enum.BundleType.DynamicHead.Value else 0
		return quality:ValidateForUploadAsync({ item }, if bundle then {} else { category }, bundleId, "AssetQualityValidation")
	end
	local options = {}
	if category == "bundle:Body" then
		options.ConsumerName = "Internal"
		options.ValidateSingleAssetsInBundle = "true"
		options.IntendedBundleTypeId = "1"
		options.FullBundleData = '{"HumanoidScaleValues": {"height": 1},"BodyColors": {"head": "#FF0000"}}'
	end
	pcall(game.DefineFastString, game, "AssetQualityValidationMode", "shadow")
	local models, ids = validationInputs(item, category, plan)
	local ok, response = pcall(quality.FetchAssetQualityValidationEntriesFromModelsAsync, quality,
		models, ids, {
			mode = game:GetFastString("AssetQualityValidationMode"),
			postQualitySteps = { "validation" }, options = options,
		})
	for _, model in models do model:Destroy() end
	if not ok then error(response) end
	return response
end

function handlers._assetQuality(a, result)
	if a.overlay ~= nil then
		showOverlay(a.overlay)
		return result({})
	end
	resetVisuals()
	if a.reset then return result({}) end
	local run = generation
	if not flag("EnableAssetQualityValidation") or not game:GetEngineFeature("EngineAssetQualityValidationV2") then
		return result({ disabled = true })
	end
	local roots = selection()
	local item = roots[1]
	local remember = flag("AQVRememberCategory")
	local followup = flag("AQVFollowup")
	local layered = item and item:IsA("Accessory") and (followup or remember) and item:FindFirstChildWhichIsA("WrapLayer", true) ~= nil
	if not a.category then
		pcall(game.DefineFastInt, game, "AssetQualityValidationTimeoutSeconds", 60)
		return result({
			count = #roots, name = item and item.Name, class = item and item.ClassName, layered = layered,
			followup = followup, legend = flag("AQVLegend"), remember = remember,
			timeout = game:GetFastInt("AssetQualityValidationTimeoutSeconds"),
			choices = if #roots == 1 then categories(item) else {},
			previous = if remember and item then plugin:GetSetting(categoryKey(item, layered)) else nil,
		})
	end
	if #roots ~= 1 or item.Name ~= a.name or item.ClassName ~= a.class then
		return result({ error = "[AssetQualityValidation] selection changed since the dialog opened; reopen UGC Validation and resubmit" })
	end
	local expected = if type(a.category) == "string" or a.category == Enum.AssetType.DynamicHead.Value then "Model" else "Accessory"
	if not item:IsA(expected) then
		return result({ error = ('Incorrect instance type: expected %s for "%s" but got %s.'):format(expected, item.Name, item.ClassName) })
	end
	if remember and a.picked then plugin:SetSetting(categoryKey(item, layered), a.category) end
	local response = validate(item, a.category, a.plan)
	if run ~= generation then
		if not flag("AQVIgnoreLateResults") then resetVisuals() end
		return result({})
	end
	if response.error then return result({ error = tostring(response.error) }) end
	local entries, meshes = {}, {}
	local v = {
		root = item, dynamic = a.category == "bundle:DynamicHead" or a.category == Enum.AssetType.DynamicHead.Value,
		shapes = game:GetEngineFeature("EngineAssetQualityVisualizationShapes"),
		entries = {}, parts = {}, measurements = {}, refs = {},
	}
	for _, job in response.jobResults or { response } do
		for measure, data in job.measurements or {} do
			if type(data) ~= "table" then continue end
			local sets = v.measurements[measure] or {}
			for name, set in data do
				if type(set) == "table" then sets[name] = set end
			end
			v.measurements[measure] = sets
		end
		for name, ref in job.referenceMeshes or {} do v.refs[name] = ref end
		for _, asset in job.assetResults or {} do
			for _, entry in asset.entries or {} do
				if entry.stateName then
					table.insert(entries, { group = entry.stateName, text = entry.message or "", failure = entry.severity == "failure" })
					if entry.stateName == "Measure_Cage_Distance_Head" and entry.instanceVisualizationType == "Vertex"
						and entry.instance3DMesh and entry.instanceVisualizationData and #entry.instanceVisualizationData > 0 then
						v.entries[#entries] = entry
					end
				end
			end
		end
	end
	for measure, sets in v.measurements do
		local names = {}
		for name in sets do table.insert(names, name) end
		if #names > 0 then table.insert(meshes, { measure, names }) end
	end
	visuals = v
	result({ entries = entries, meshes = meshes })
end
