local function publishImage(bytes, name)
	local asset = game:GetService("PublishService"):CreateAssetOrAssetVersionAndPollAssetWithTelemetryAsyncWithAddParamErrorJson(bytes, {
		AssetType = "Image", AssetName = name, Description = name,
		CreatorId = game:GetService("StudioService"):GetUserId(), CreatorType = Enum.AssetCreatorType.User,
		ContentType = "", Token = "", AdditionalParameters = { PublishAsPackage = false },
	})
	return assert(asset.AssetId, "Unable to upload the image")
end

-- One job table per Edit DataModel. Only the result (paths, numbers or an
-- error) survives the generating coroutine, never the source image or model.
do
	local jobs, finished = {}, {}
	local function generation(name, make)
		studioTools[name] = function(a)
			assert(game:GetService("RunService"):IsEdit(), "Generation needs Edit mode")
			if not a.async then return make(a) end
			local id = H:GenerateGUID(false)
			local job = { jobId = id, status = "Running" }
			jobs[id] = job
			if api then
				-- Keep Edit stepping while the caller works on something else.
				local function step()
					if job.status == "Running" then
						api.step(2000)
						task.delay(1, step)
					end
				end
				step()
			end
			task.defer(function()
				local ok, result = pcall(make, a, job)
				job.status = if ok then "Completed" else "Failed"
				job.jobResult = if ok then result else { error = tostring(result) }
				table.insert(finished, id)
				if #finished > 32 then jobs[table.remove(finished, 1)] = nil end
			end)
			return job
		end
	end

	function studioTools.wait_job_finished(a)
		local job = assert(jobs[a.jobId], "Unknown generation jobId in this place")
		local deadline = os.clock() + (a.timeout or 45)
		while job.status == "Running" and os.clock() < deadline do
			task.wait(math.min(0.1, deadline - os.clock()))
		end
		return job
	end

	local function text(value, key)
		assert(type(value) == "string" and value:find("%S"), key .. " is required")
		return value
	end

	local function unique(parent, name, recursive)
		local candidate, i = name, 1
		while parent:FindFirstChild(candidate, recursive == true) do
			i += 1
			candidate = name .. i
		end
		return candidate
	end

	local function request(url, body, mime, retry)
		local waiting = coroutine.running()
		H:RequestInternal({
			Url = url, Method = if body then "POST" else "GET",
			Headers = if body then { ["Content-Type"] = mime or "application/json" } else nil,
			Body = body,
		}):Start(function(_, response) task.defer(waiting, response) end)
		local response = coroutine.yield()
		local status = response and response.StatusCode or 0
		if status < 200 or status >= 300 then
			-- Never repeat a generation or an upload. Only retry reads.
			if (not body or url:find("/get%-")) and (status == 0 or status >= 500) and (retry or 0) < 3 then
				task.wait(2)
				return request(url, body, mime, (retry or 0) + 1)
			end
			local ok, data = pcall(H.JSONDecode, H, response and response.Body)
			local detail = ok and type(data) == "table" and (data.message or data.errorMessage
				or data.errors and data.errors[1] and data.errors[1].message)
			error("Roblox generation HTTP " .. status .. (if detail then ": " .. detail else ""), 0)
		end
		return response.Body
	end

	local function post(url, body)
		local data = H:JSONDecode(request(url, H:JSONEncode(body)))
		if data.error then error(data.error.message or data.error.errorCode or "Generation failed", 0) end
		return data
	end

	local function cube(path, body, mime)
		local url = "https://apis.roblox.com/cube-generation-gateway/api/v1/" .. path
		local started = if mime then H:JSONDecode(request(url, body, mime)) else post(url, body)
		body = nil -- Release the multipart image before polling.
		local id = assert(started.jobId or started.primitiveGenerationId, "No generation jobId")
		for _ = 1, if path == "generate-scene" then 360 else 180 do
			task.wait(2)
			local data = H:JSONDecode(request(url .. "/" .. H:UrlEncode(id)))
			local state = string.lower(data.status or "")
			if state == "completed" or state == "succeeded" or state == "success" then return data.result, id end
			if state == "error" or state == "failed" or state == "terminated" or state == "cancelled" or state == "canceled" then
				error(data.errorMessage or path .. " " .. state, 0)
			end
		end
		error(path .. " timed out", 0)
	end

	local function schema(a, prompt)
		if a.segmentation == "none" then return end
		local parts = a.partNames
		if parts then
			parts = if parts:match("^%s*%[") then H:JSONDecode(parts) else parts:split(",")
			assert(#parts >= 1 and #parts <= 8, "Supply one to eight partNames")
			for i, part in parts do parts[i] = text(part, "partNames"):match("^%s*(.-)%s*$") end
			return parts
		end
		assert(a.segmentation ~= "explicit", "Explicit segmentation requires partNames")
		if prompt then
			local result = cube("segmentation-suggestions", { textPrompt = prompt })
			if result.segmentation ~= "none" and result.parts and #result.parts > 0 then return result.parts end
		end
	end

	local function imageBytes(image)
		local encoding = game:GetService("EncodingService")
		local decoded = encoding:Base64Decode(buffer.fromstring(image.data))
		image.data = nil
		return buffer.tostring(decoded)
	end

	local function imageAsset(image)
		if not image then return end
		return publishImage(imageBytes(image), "Generation reference")
	end

	local function loadAsset(id)
		local upload = cube("asset-upload", { generationId = id, universeId = if game.GameId > 0 then game.GameId else nil })
		local items = game:GetObjectsAsync("rbxassetid://" .. string.format("%.0f", upload.assetId))
		assert(#items > 0, "Generated asset has no objects")
		local model = items[1]
		if #items > 1 or not model:IsA("Model") then
			model = Instance.new("Model")
			for _, child in items do child.Parent = model end
		end
		local world = model:FindFirstChild("world")
		if world and world:IsA("Model") then
			for _, child in world:GetChildren() do child.Parent = model end
			world:Destroy()
		end
		return model, upload.assetId
	end

	local function tag(x, id, kind)
		x:SetAttribute("RBX_AI_GENERATED", true)
		x:SetAttribute("RBX_AI_GENERATION_ID", id)
		x:SetAttribute("RBX_AI_GENERATION_TYPE", kind)
		x:AddTag("RBXAIGeneratedAsset")
		x:AddTag("AssistantAIGeneratedAsset")
	end

	local function generatedModel(options)
		local _, id = cube("model-generations", options)
		local model, asset = loadAsset(id)
		return model, asset, id
	end

	local function dimensions(v, name)
		if v then
			for _, key in {"x", "y", "z"} do
				assert(type(v) == "table" and type(v[key]) == "number" and (name == "boundingBoxPosition" or v[key] > 0),
					"Invalid " .. name .. "." .. key)
			end
		end
		return v
	end

	generation("generate_scene", function(a)
		local size = dimensions(a.boundingBoxSize, "boundingBoxSize")
		local origin = dimensions(a.boundingBoxPosition, "boundingBoxPosition")
		local prompts = if a.textPrompt and a.textPrompt:find("%S") then {a.textPrompt} else nil
		local images = a.images or {}
		assert(prompts or #images > 0, "Supply textPrompt or images")
		for i, image in images do images[i] = imageAsset(image) end
		local result, id = cube("generate-scene", {
			textPrompts = prompts, imageAssetIds = if #images > 0 then images else nil,
			sceneSize = size, originWorldCoordinate = origin, useMeshGen = a.useMeshGen ~= false,
		})
		local url = result and result.scriptUrl
		assert(url and url:match("^https://"), "No generated scene script returned")
		local source = request(url)
		local layout = Instance.new("Script")
		layout.Name, layout.Disabled = unique(workspace, "GeneratedLayout"), true
		tag(layout, id, "Scene")
		layout.Parent = workspace
		-- A generated layout often exceeds the Source property assignment limit.
		game:GetService("ScriptEditorService"):UpdateSourceAsync(layout, function() return source end)
		-- Use Studio's external MCP execution context for the generated code.
		local bridge = plugin:GetPluginComponent("AssistantBridge")
		local token = bridge:BindCodeAsync(source, true)
		bridge:RunCodeAsync(token, nil)
		return { instance_path = layout:GetFullName(), generationId = id }
	end)

	generation("generate_mesh", function(a)
		local prompt = if a.hintImage then nil else text(a.textPrompt, "textPrompt")
		assert(not (a.hintImage and a.textPrompt and a.textPrompt:find("%S")), "Supply either textPrompt or hintImage")
		local size = dimensions(a.size, "size")
		local parts = schema(a, prompt)
		local model, asset, id = generatedModel({
			textPrompt = prompt, imageAssetId = imageAsset(a.hintImage), suggestedSize = size,
			predefinedSchema = if parts then nil else "Body1", schemaDefinition = parts,
			maxTriangleCount = a.maxTriangles or 10000, shouldGenerateTexture = true,
		})
		model.Name = unique(workspace, if prompt then prompt:gsub("[%.%c]", " ") else "GeneratedMesh")
		if size then
			local ratio = Vector3.new(size.x, size.y, size.z) / model:GetExtentsSize()
			model:ScaleTo(model:GetScale() * math.min(ratio.X, ratio.Y, ratio.Z))
		end
		tag(model, id, "GenerateMesh")
		model.Parent = workspace
		return { instance_path = model:GetFullName(), assetId = asset, generationId = id }
	end)

	local function primitiveForm(a)
		local prompt = text(a.prompt, "prompt")
		local parts = schema(a, prompt)
		local boundary = H:GenerateGUID(false)
		local fields = {}
		local function field(name, value, headers)
			table.insert(fields, "--" .. boundary .. '\r\nContent-Disposition: form-data; name="' .. name .. '"'
				.. (headers or "") .. "\r\n\r\n" .. value .. "\r\n")
		end
		field("TextPrompt", prompt)
		local image = a.attachedImageUri
		if image then
			local ext = if image.mimeType == "image/png" then "png" else "jpg"
			field("Image", imageBytes(image), '; filename="image.' .. ext .. '"\r\nContent-Type: ' .. image.mimeType)
		end
		for _, part in parts or {} do field("schemaDefinition", part) end
		table.insert(fields, "--" .. boundary .. "--\r\n")
		return table.concat(fields), "multipart/form-data; boundary=" .. boundary
	end

	-- The generator and its dependencies are code supplied by Roblox. Only the
	-- sandboxed ProceduralModel runs them. Read literal defaults, never evaluate them.
	local function literal(value)
		if value == "true" or value == "false" then return value == "true" end
		local scalar = tonumber(value) or value:match('^"([^"]*)"$')
		if scalar then return scalar end
		local fn, args = value:match("^([%w%.]+)%((.*)%)$")
		local new = ({["Color3.fromRGB"] = Color3.fromRGB, ["Color3.new"] = Color3.new,
			["Vector3.new"] = Vector3.new, ["CFrame.new"] = CFrame.new})[fn]
		if not new then return end
		local numbers = args:split(",")
		for i, n in numbers do
			if not tonumber(n) then return end
			numbers[i] = tonumber(n)
		end
		return new(table.unpack(numbers))
	end

	local function generator(proc, result)
		local cap = Enum.SecurityCapability
		local module = Instance.new("ModuleScript")
		module.Name = "ProceduralGeneration"
		module.Capabilities = SecurityCapabilities.new(cap.Basic, cap.CreateInstances, cap.CSG, cap.Logging,
			cap.Material, cap.RunClientScript, cap.RunServerScript, cap.UI)
		module.Sandboxed = true
		local deps = Instance.new("Folder", module)
		deps.Name = "Dependencies"
		local imports = ""
		for _, dep in result.dependencies do
			local child = Instance.new("ModuleScript", deps)
			child.Name = dep.moduleName
			child.Source = imports .. request(dep.scriptUrl)
			imports ..= "local " .. dep.variableName .. " = require(script.Parent." .. dep.moduleName .. ")\n"
		end
		local source = request(result.script)
		local root, name = source:match('local%s+([%w_]+)%s*=%s*GP%.model%(%s*"([^"]+)"%s*,%s*nil%s*%)')
		assert(root, "Missing root of generated model")
		local size = {X = proc.Size.X, Y = proc.Size.Y, Z = proc.Size.Z}
		local axes = {smartwidth = "X", smartheight = "Y", smartdepth = "Z"}
		source = source:gsub("SO%.getAttribute(%b())", function(call)
			local key, value = call:match('^%([^,]+,%s*"([^"]+)"%s*,%s*(.-)%s*%)$')
			if not key then return end
			local axis = axes[key:lower()]
			if axis then
				size[axis] = tonumber(value) or size[axis]
				return "parameters.Size." .. axis
			end
			local default = literal(value)
			if default == nil then return end
			proc:SetAttribute(key, default)
			return string.format("parameters.Attributes[%q]", key)
		end)
		proc.Size = Vector3.new(size.X, size.Y, size.Z)
		proc.Name = unique(workspace, name)
		module.Source = imports:gsub("script%.Parent", "script.Dependencies")
			.. "return {OnGenerate = function(parameters, targetContainer)\n"
			.. source:gsub("%s*return%s+[%w_]+%s*$", "")
			.. "\n" .. root .. ".WorldPivot = CFrame.identity\n" .. root .. ":PivotTo(CFrame.new(0, -parameters.Size.Y/2, 0))\n"
			.. root .. ".Parent = targetContainer\nend}"
		module.Parent = proc
		proc.Generator = module
	end

	generation("generate_procedural_model", function(a)
		local result, id = cube("primitive-generations", primitiveForm(a))
		local proc = Instance.new("ProceduralModel")
		generator(proc, result)
		tag(proc, id, "GenerateProceduralModel")
		proc.Parent = workspace
		local deadline = os.clock() + 60
		repeat
			task.wait()
			local folder = proc:FindFirstChildOfClass("GeneratedFolder")
			if folder and folder:FindFirstChildWhichIsA("BasePart", true) then
				return { instance_path = proc:GetFullName(), resultName = proc.Name, generationId = id }
			end
		until proc.GenerationError ~= "" or os.clock() >= deadline or not proc.Parent
		local why = proc.GenerationError
		proc:Destroy()
		error(if why == "" then "Procedural model did not generate" else why, 0)
	end)

	-- GenerationService takes 23 rows of 12 numbers for each 30 Hz sample.
	-- The transform rows start with a position and an xyzw quaternion.
	local function transform(cf)
		local axis, angle = cf:ToAxisAngle()
		local q = axis * math.sin(angle / 2)
		return {cf.X, cf.Y, cf.Z, q.X, q.Y, q.Z, math.cos(angle / 2), 0, 0, 0, 0, 0}
	end

	local function sampleR6(rig, clip, id)
		local root = rig.HumanoidRootPart
		root.Anchored = true
		root.CFrame = CFrame.new(0, 5, 0)
		rig.Archivable = false
		rig.Parent = workspace
		local animator = rig.Humanoid:FindFirstChildOfClass("Animator") or Instance.new("Animator", rig.Humanoid)
		local animation = Instance.new("Animation", rig)
		animation.AnimationId = "rbxassetid://" .. id
		local track = animator:LoadAnimation(animation)
		track.Looped = false
		track:Play(0, 1, 0)
		local untilTime = os.clock() + 10
		while track.Length == 0 and os.clock() < untilTime do task.wait() end
		local length = track.Length
		assert(length > 0 and length <= 10, "The input R6 animation must be up to 10 seconds long")
		local n = math.max(2, math.round(length * 30) + 1)
		local frames = table.create(n)
		local endPoint = CFrame.new(0, -1, 0)
		local limbs = {rig["Left Arm"], rig["Right Arm"], rig["Left Leg"], rig["Right Leg"]}
		local options = { retargetingEnabledOverride = false, automaticScalingEnabledOverride = false }
		for i = 0, n - 1 do
			local t = i * length / (n - 1)
			track.TimePosition = if clip.Loop then t % length else t
			animator:StepAnimationsInternal(0, options)
			local rows = table.create(23)
			rows[1] = {i, t, 1, 0, if clip.Loop then 1 else 0, 1, length, 30, 1, n, length, tonumber(id)}
			rows[2] = transform(root.CFrame)
			rows[7] = transform(rig.Torso.CFrame)
			for j, part in limbs do
				rows[2 + j] = transform(part.CFrame * endPoint)
				rows[7 + j] = transform(part.CFrame)
			end
			for j = 12, 23 do rows[j] = table.create(12, 0) end
			frames[i + 1] = rows
		end
		return frames
	end

	local function r6Animation(input)
		local id = input:match("^%d+$") or input:match("^rbxassetid://(%d+)$")
		assert(id, "inputAssetId must be an R6 animation asset id")
		local clip = game:GetService("AnimationClipProvider"):GetAnimationClipAsync("rbxassetid://" .. id)
		assert(clip:FindFirstChild("Torso", true) or clip:FindFirstChild("Left Arm", true)
			or clip:FindFirstChild("Right Arm", true), "inputAssetId must be an R6 animation")
		local rig = game:GetService("Players"):CreateHumanoidModelFromDescriptionAsync(
			Instance.new("HumanoidDescription"), Enum.HumanoidRigType.R6)
		local ok, frames = pcall(sampleR6, rig, clip, id)
		rig:Destroy()
		if not ok then error(frames, 0) end
		return frames
	end

	local function importAnimation(path)
		local session = game:GetService("AssetImportService"):StartSessionWithPathAsync(path)
		local clips = session:GetKeyframeSequences()
		session:Destroy()
		local clip = assert(clips[1], "The generated file contained no animation")
		for _, take in clips do
			if take.Name == "Main" then clip = take break end
			if take.Name:match("_Main$") then clip = take end
		end
		for _, frame in clip:GetKeyframes() do
			if not frame:FindFirstChild("HumanoidRootPart") then
				local root = Instance.new("Pose")
				root.Name = "HumanoidRootPart"
				root.Weight = 0
				for _, pose in frame:GetChildren() do
					if pose:IsA("Pose") or pose:IsA("NumberPose") then pose.Parent = root end
				end
				root.Parent = frame
			end
		end
		local ok, objects = pcall(game.GetObjects, game, "rbxasset://models/AnimationGen/MannequinRigData.rbxm")
		if ok and not clip:FindFirstChildOfClass("AnimationRigData") then
			for _, object in objects do
				local data = if object:IsA("AnimationRigData") then object else object:FindFirstChildWhichIsA("AnimationRigData", true)
				if data then data.Parent = clip break end
			end
		end
		return clip
	end

	local function publishAnimation(clip, result)
		local options = { Name = clip.Name }
		if game.CreatorType == Enum.CreatorType.Group then
			options.CreatorId, options.CreatorType = game.CreatorId, Enum.AssetCreatorType.Group
		end
		local assets = game:GetService("AssetService")
		local ok, status, value = pcall(assets.CreateAssetAsync, assets, clip, Enum.AssetType.Animation, options)
		if ok and status == Enum.CreateAssetResult.Success then
			result.publishedAssetId = value
		else
			result.publishError = tostring(if ok then value else status)
		end
		return result
	end

	generation("generate_animation_from_video", function(a)
		local path = a.video_path
		local service = game:GetService("AnimationFromVideoCreatorService")
		local fbx = service:FullProcess(path, function() return true end)
		local clip = importAnimation(if type(fbx) == "string" and fbx ~= "" then fbx else path .. ".fbx")
		local storage = game:GetService("ServerStorage")
		local folder = storage:FindFirstChild("AnimationSaves") or Instance.new("Folder", storage)
		folder.Name = "AnimationSaves"
		local stem = path:match("([^/\\]+)%.[^%.]+$") or "Video"
		clip.Name = unique(folder, "VideoAnimation_" .. stem:gsub("%.", "_"))
		clip.Parent = folder
		local result = publishAnimation(clip, { status = "Animation generated from video successfully",
			clipPath = clip:GetFullName(), duration = clip.Length })
		if result.publishedAssetId then result.publishedAssetId = string.format("rbxassetid://%.0f", result.publishedAssetId) end
		return result
	end)

	generation("generate_animation", function(a)
		local rig = a.instance_path and resolve(a.instance_path)
		if rig then
			local humanoid = rig:FindFirstChildOfClass("Humanoid")
			assert(rig:IsA("Model") and ((humanoid and humanoid.RigType == Enum.HumanoidRigType.R15)
				or rig:FindFirstChildOfClass("AnimationController")), "instance_path must be an R15 rig Model")
		end
		local input = {}
		if a.inputAssetId or a.generationMode == "upscale" then
			assert(a.generationMode ~= "new" and not a.textPrompt, "Supply either textPrompt or inputAssetId")
			input.Animation = r6Animation(text(a.inputAssetId, "inputAssetId"))
		else
			input.Prompt = text(a.textPrompt, "textPrompt")
		end
		local id = H:GenerateGUID(false)
		local service = game:GetService("GenerationService")
		local path = service:GenerateAnimationAsync(input, {
			NumFrames = a.duration and math.floor(a.duration * 30),
		})
		local clip = importAnimation(path)
		local storage = game:GetService("ServerStorage")
		local folder = storage:FindFirstChild("RBX_ASSISTANT_ANIMGEN") or Instance.new("Model", storage)
		folder.Name = "RBX_ASSISTANT_ANIMGEN"
		clip.Name = "AssistantAnimation_" .. id:sub(1, 8)
		tag(clip, id, "GenerateAnimation")
		clip.Parent = folder
		local result = { clipPath = clip:GetFullName(), generationName = clip.Name, duration = clip.Length,
			generationId = id, fbxFilePath = path }
		if rig and rig:IsDescendantOf(game) then
			local saved = rig:FindFirstChild("AnimSaves") or Instance.new("ObjectValue", rig)
			saved.Name = "AnimSaves"
			if saved:IsA("ObjectValue") then
				if not saved.Value then
					local saves = storage:FindFirstChild("RBX_ANIMSAVES") or Instance.new("Model", storage)
					saves.Name = "RBX_ANIMSAVES"
					local link = Instance.new("ObjectValue", saves)
					link.Name, link.Value, saved.Value = rig.Name, rig, link
				end
				saved = saved.Value
			end
			clip:Clone().Parent = saved
			result.rigPath = rig:GetFullName()
		end
		return publishAnimation(clip, result)
	end)

	local function textureState(part)
		local surface = part:FindFirstChildOfClass("SurfaceAppearance")
		if surface then
			return {part.MeshContent, part.TextureContent, surface, surface.ColorMapContent,
				surface.NormalMapContent, surface.MetalnessMapContent, surface.RoughnessMapContent}
		end
		return {part.MeshContent, part.TextureContent}
	end

	local function modelCreator()
		if game.CreatorType == Enum.CreatorType.Group and game.CreatorId > 0 then
			return game.CreatorId, Enum.AssetCreatorType.Group
		end
		return game:GetService("StudioService"):GetUserId(), Enum.AssetCreatorType.User
	end

	local function uploadModel(data, name)
		local id, creator = modelCreator()
		local asset = game:GetService("PublishService"):CreateAssetOrAssetVersionAndPollAssetWithTelemetryAsyncWithAddParam(data, {
			AssetType = "Model", AssetName = name, Description = name, AssetId = 0,
			CreatorId = id, CreatorType = creator,
			ContentType = "model/x-rbxm", Token = "", AdditionalParameters = { PublishAsPackage = false },
		})
		return assert(asset.AssetId, "Unable to upload the source model")
	end

	-- Upload only mesh geometry. Scripts, attachments and gameplay data stay in
	-- the place. Number the parts since names need not be unique in a model.
	local function meshSource(target, parts)
		local model = Instance.new("Model")
		local frame = if target:IsA("MeshPart") then target.CFrame else target:GetPivot()
		local originals = table.create(#parts)
		for i, part in parts do
			originals[i] = textureState(part)
			local copy = Instance.fromExisting(part)
			copy.Name = "G3D" .. i .. "_mesh"
			copy.Archivable = true
			copy.CFrame = frame:ToObjectSpace(part.CFrame)
			for key in copy:GetAttributes() do copy:SetAttribute(key, nil) end
			for _, name in copy:GetTags() do copy:RemoveTag(name) end
			copy.Parent = model
		end
		-- The permission check yields. Check the exact meshes we will upload.
		checkMeshExport(model:GetChildren())
		local data = game:GetService("StudioAssetService"):SerializeInstances({model})
		model:Destroy()
		return uploadModel(data, "Source mesh"), originals
	end

	local function texturedModel(source, prompt, a)
		local body = {
			assetId = source, imageAssetId = imageAsset(a.hintImage), textPrompt = prompt,
			model = if a.model == "Fast" then "rbx-texture-1" else "rbx-texture-2", keepExistingUv = a.keepExistingUv,
		}
		-- Quality needs a view of the source. Ask Roblox to choose the camera
		-- and refer to that preview by index, without downloading the image.
		if body.model == "rbx-texture-2" then
			local result, preview = cube("texture-previews", {
				assetId = body.assetId, imageAssetId = body.imageAssetId, textPrompt = prompt,
				n = 1, partialResults = true, previewResolution = 512,
			})
			local view = result[1] or result
			local image = assert(view.images and view.images[1], "No texture preview returned")
			body.texturePreviewId, body.imageIndex, body.imageAssetId = preview, image.index, nil
		end
		local _, id = cube("texture-generations", body)
		local result, asset = loadAsset(id)
		return result, asset, id
	end

	local function selected(path)
		if path then return resolve(path) end
		local selection = game:GetService("Selection"):Get()
		assert(#selection == 1, "Select one object or provide instance_path")
		return selection[1]
	end

	local function meshParts(target)
		local parts = {}
		if target:IsA("MeshPart") then
			parts[1] = target
		elseif target:IsA("Model") and target ~= workspace then
			for _, p in target:GetDescendants() do
				if p:IsA("MeshPart") then table.insert(parts, p) end
			end
		end
		assert(#parts > 0, "A MeshPart or a Model containing MeshParts is required")
		return parts
	end

	generation("segment_mesh", function(a)
		local names = a.parts
		assert(names and #names >= 2 and #names <= 5, "Supply two to five part names")
		for _, name in names do text(name, "A part name") end
		local target = selected(a.instance_path)
		local parts = meshParts(target)
		assert(#parts == 1, "Segmentation needs exactly one MeshPart")
		local mesh = parts[1]
		local source = meshSource(mesh, parts)
		local _, id = cube("segment-mesh", {assetId = source, parts = names, rotateMesh = true})
		local model, asset = loadAsset(id)
		assert(target:IsDescendantOf(game) and (target == mesh or mesh:IsDescendantOf(target)), "Source mesh removed")
		local size = model:GetExtentsSize()
		model:PivotTo(mesh.CFrame * CFrame.new((mesh.Size.X + size.X) / 2 + 2, 0, 0))
		model.Name = unique(target.Parent, target.Name .. " (Segmented)")
		tag(model, id, "SegmentMesh")
		model.Parent = target.Parent
		return {instance_path = model:GetFullName(), assetId = asset, generationId = id}
	end)

	generation("generate_texture", function(a)
		local target = selected(a.instance_path)
		local parts = meshParts(target)
		local prompt = if a.hintImage then a.textPrompt or "" else text(a.textPrompt, "textPrompt")
		local source, originals = meshSource(target, parts)
		local result, asset, id = texturedModel(source, prompt, a)
		local byIndex = {}
		for _, part in result:GetDescendants() do
			if not part:IsA("MeshPart") then continue end
			local number = part.Name:match("^G3D(%d+)_") or part.Parent.Name:match("^G3D(%d+)_")
			local index = if #parts == 1 then 1 else tonumber(number)
			assert(index and parts[index] and not byIndex[index], "Could not match textured meshes to their sources")
			byIndex[index] = part
		end
		for i, part in parts do
			assert(byIndex[i], "Missing texture for " .. part.Name)
			assert(target:IsDescendantOf(game) and (part == target or part:IsDescendantOf(target)), "Texture source removed")
			local current, before = textureState(part), originals[i]
			assert(#current == #before, "Texture source changed")
			for j, value in current do assert(value == before[j], "Texture source changed") end
		end
		for i, part in parts do applyMesh(part, byIndex[i]) end
		result:Destroy()
		tag(target, id, "TextureGen")
		return { instance_path = target:GetFullName(), assetId = asset, generationId = id }
	end)

	local prefixes = {Body = "RBX_BODY_", Layered = "RBX_LC_", EyeLayered = "RBX_EYE_LC_", Rigid = "RBX_RIGID_"}
	local function unlabel(name)
		for _, prefix in prefixes do
			if name:sub(1, #prefix) == prefix then return name:sub(#prefix + 1) end
		end
		return name
	end

	local function classify(source, model, labels)
		local names = {}
		-- UniqueIds belong to the originals. Match each archivable child with
		-- its clone before moving labeled groups to the top level.
		local function index(parent, copy, path)
			local children, i = copy:GetChildren(), 0
			for _, child in parent:GetChildren() do
				if not child.Archivable then continue end
				i += 1
				local target = children[i]
				local name = path .. child.Name
				if child:IsA("BasePart") or (child:IsA("Model") and child:FindFirstChildWhichIsA("BasePart", true)) then
					names[name] = names[name] or {}
					names[name][child] = target
				end
				index(child, target, name .. ".")
			end
		end
		index(source, model, "")
		local chosen = {}
		local root = source:GetFullName() .. "."
		for _, row in labels do
			local path = text(row.path, "classification path")
			if path:sub(1, #root) == root then path = path:sub(#root + 1) end
			local found
			for original, copy in names[path] or {} do
				if not row.uniqueId or row.uniqueId == tostring(original.UniqueId) then
					assert(not found, "Ambiguous path, supply uniqueId from inspect_instance: " .. path)
					found = copy
				end
			end
			assert(found, "No matching Model or BasePart under the input at " .. path)
			for other in chosen do
				assert(other ~= found and not other:IsDescendantOf(found) and not found:IsDescendantOf(other),
					"Overlapping classifications at " .. path)
			end
			chosen[found] = assert(prefixes[row.classification], "Unknown avatar classification")
		end
		for item in chosen do item.Parent = model end
		for _, item in model:GetChildren() do
			if item:IsA("Model") and item:FindFirstChildOfClass("Humanoid") then continue end
			local prefix = chosen[item] or prefixes.Body
			if item:IsA("BasePart") or item:IsA("Model") then item.Name = prefix .. unlabel(item.Name) end
			for _, part in item:GetDescendants() do
				if part:IsA("BasePart") then part.Name = prefix .. unlabel(part.Name) end
			end
		end
	end

	local function setupProgress(running)
		return function(p)
			if running and p.completionEnd then
				local fraction = p.completionStart + (p.completionEnd - p.completionStart) * p.progressPercentage
				running.progress = math.max(running.progress or 0, fraction)
			end
		end
	end

	local function setupModel(source, a, running)
		local model = assert(source:Clone(), "The source Model is not Archivable")
		if a.classifications then classify(source, model, a.classifications) end
		for _, item in model:GetDescendants() do
			if item:IsA("LuaSourceContainer") then item:Destroy() end
		end
		assert(model:FindFirstChildWhichIsA("BasePart", true), "The source Model contains no parts")
		model:PivotTo(model:GetPivot() - model:GetBoundingBox().Position)
		checkMeshExport(model:GetDescendants())
		local service = game:GetService("StudioAssetService")
		local data = service:SerializeInstances({model})
		model:Destroy()
		local options = {
			SetupType = a.setup_type or "Platform", AlignFrontAngle = a.align_front_angle == true,
			R15Plus = a.r15_plus == true and not a.non_humanoid_rigging,
			NonHumanoidRigging = a.non_humanoid_rigging == true,
			DecalToDynamicHead = a.decal_to_dynamic_head == true,
			EnableAdditionalHeadProcessing = a.enable_additional_head_processing ~= false,
		}
		if options.SetupType == "Development" then
			options.DecimationOptions = if a.reduce_triangles then "EverythingEnabled" else "Unspecified"
		end
		local ok, limit = pcall(game.GetFastInt, game, "AssistantAvatarAutoSetupMaxSerializedModelToSendBytes")
		if math.ceil(#data / 3) * 4 <= (if ok then limit else 25000000) then
			local id, creator = modelCreator()
			local encoded = game:GetService("EncodingService"):Base64Encode(buffer.fromstring(data))
			return service:AutoSetupSerializedAvatarAsync(buffer.tostring(encoded), {CreatorId=id, CreatorType=creator},
				{AssetDataHash=""}, setupProgress(running), function() end, options)
		end
		local asset = uploadModel(data, "Auto-setup character model")
		return service:AutoSetupAvatarAsync(string.format("rbxassetid://%.0f", asset), setupProgress(running), function() end, options)
	end

	local function describeRig(avatar)
		if avatar:FindFirstChildOfClass("HumanoidRigDescription") then return end
		-- Studio drops an empty description when the rig enters Workspace.
		local desc = Instance.new("HumanoidRigDescription")
		for _, joint in avatar:GetDescendants() do
			if joint:IsA("AnimationConstraint") or joint:IsA("Motor6D") then
				local label = Enum.RigLabel:FromName(joint.Name)
				if label then desc:SetJoint(label, joint) end
			end
		end
		desc.Parent = avatar
	end

	local function animateRig(avatar)
		local rig = game:GetService("Players"):CreateHumanoidModelFromDescriptionAsync(
			Instance.new("HumanoidDescription"), Enum.HumanoidRigType.R15, Enum.AssetTypeVerification.ClientOnly)
		local animate = rig:FindFirstChild("Animate")
		if animate then
			animate.Name, animate.Parent = "AnimateScript", avatar
		end
		rig:Destroy()
	end

	generation("auto_setup_avatar", function(a, running)
		local source = selected(a.instance_path)
		assert(source:IsA("Model") and source:IsDescendantOf(workspace), "Select a Model under Workspace")
		local avatar = setupModel(source, a, running)
		if not a.non_humanoid_rigging and avatar:FindFirstChildOfClass("Humanoid") then
			if a.r15_plus then describeRig(avatar) end
			animateRig(avatar)
		end
		assert(source:IsDescendantOf(workspace), "Avatar source removed")
		for _, item in avatar:GetDescendants() do
			local name = unlabel(item.Name)
			if name ~= item.Name then item.Name = name end
		end
		avatar.Name = unique(workspace, source.Name .. "_autosetup")
		local at, original = source:GetBoundingBox()
		local center, size = avatar:GetBoundingBox()
		local foot = center * CFrame.new(0, -size.Y / 2, 0)
		if avatar.PrimaryPart then
			avatar.PrimaryPart.PivotOffset = avatar.PrimaryPart.CFrame:ToObjectSpace(foot)
		else
			avatar.WorldPivot = foot
		end
		local beside = at * CFrame.new((original.X + size.X) / 2 + 2, -original.Y / 2, 0)
		avatar:PivotTo(CFrame.new(beside.Position))
		avatar.Parent = workspace
		if running then running.progress = 1 end
		return {instance_path = avatar:GetFullName(), avatarName = avatar.Name}
	end)

	-- With Prompt-to-Avatar off, the preview method only supports the three
	-- in-game photo fields. Studio's Avatar Setup also rigs a single mesh.
	local function rigMesh(a, image, running)
		local prompt, preview = a.textPrompt
		if not image then
			local outfit = if a.pipelineName == "modesty" then "wearing plain fitted base layers" else "fully clothed"
			prompt = "A humanoid character, " .. outfit .. ". " .. a.textPrompt
				.. ". Full body facing forward, standing upright in an A-pose with arms away from the torso,"
				.. " separate hands and feet, no props, no base, one person alone."
		elseif a.pipelineName == "modesty" or (prompt and prompt:find("%S")) then
			-- Mesh generation copies the picture as-is. Apply changes in Studio's image preview.
			if a.pipelineName == "modesty" then
				prompt = (prompt or "") .. "\nKeep only the character's face and body shape. Replace every garment with a plain,"
					.. " opaque short-sleeved unitard ending above the knees. No hat, shoes, straps, pockets or accessories."
			end
			prompt ..= " One humanoid, full body facing forward, upright in an A-pose with arms away from the torso,"
				.. " separate hands and feet, no props, no base."
			local ok, model = pcall(game.GetFastString, game, "AssistantMeshGenImageGenModelOverride")
			local result = cube("image-generations", {
				textPrompt = prompt, model = if ok then model else "gemini",
				imageAssetIds = { image }, removeBackground = true,
			})
			preview = assert(result.image and result.image.presignedUrl, "No avatar preview returned")
			image = nil
		end
		local source, asset, id = generatedModel({
			textPrompt = prompt, imageAssetId = image, imageS3Url = preview, predefinedSchema = "Body1",
			maxTriangleCount = 10000, shouldGenerateTexture = true, suggestedSize = {x = 4, y = 5.5, z = 2},
		})
		local mesh = assert(source:FindFirstChildWhichIsA("MeshPart", true), "No body mesh returned")
		local uri = string.format("rbxassetid://%.0f", asset)
		local avatar = game:GetService("StudioAssetService"):AutoSetupAvatarAsync(uri, setupProgress(running), function() end, {
			SetupType = if a.pipelineName == "platform" then "Platform" else "Development",
			AlignFrontAngle = true, R15Plus = a.r15Plus == true, EnableAdditionalHeadProcessing = a.dynamicHead ~= false,
		})
		-- Setup splits the geometry but leaves the original UVs on each limb.
		for _, part in avatar:GetChildren() do
			if part:IsA("MeshPart") and part.TextureID == "" and not part:FindFirstChildOfClass("SurfaceAppearance") then
				part.TextureID = mesh.TextureID
			end
		end
		local face = avatar:FindFirstChildWhichIsA("FaceControls", true)
		if face and a.dynamicHead == false then face:Destroy() end
		source:Destroy()
		return avatar, id, true
	end

	local function makeAvatar(a, running)
		local prompt = if a.attachedImageUri then a.textPrompt or "" else text(a.textPrompt, "textPrompt")
		prompt ..= string.format(" [PipelineName:%s] [dynamic_head:%s] [r15_plus:%s]",
			a.pipelineName or "npc", tostring(a.dynamicHead ~= false), tostring(a.r15Plus == true))
		local image = imageAsset(a.attachedImageUri)
		if image then prompt ..= string.format(" [UserReferenceImage:rbxassetid://%.0f]", image) end
		local service = game:GetService("AvatarCreationService")
		local job
		local ok, id = pcall(service.GenerateAvatar2DPreviewAsync, service, { TextPrompt = prompt })
		if ok then
			ok, id = pcall(service.GenerateAvatarAsync, service, { PreviewId = id }, function(progress)
				if running and progress.Progress then running.progress = math.max(running.progress or 0, progress.Progress) end
				if not job and type(progress.JobId) == "string" and progress.JobId ~= "" then job = progress.JobId end
			end)
		end
		if not ok then
			-- Studio classifies these errors as retryable. Quota, input and
			-- moderation failures have their own codes and must reach the caller.
			if id == "STAGE_FAILED" or id == "INTERNAL_ERROR"
				or tostring(id):find("Incorrect number of arguments, expected 3", 1, true) then
				return rigMesh(a, image, running)
			end
			error(id, 0)
		end
		local avatar
		if job and game:GetEngineFeature("StudioAssetUploadAndInsertEnabled") then
			avatar = game:GetService("StudioAssetService"):UploadAndInsertAssetForJobAsync(job)
		else
			local description = service:LoadGeneratedAvatarAsync(id)
			avatar = game:GetService("Players"):CreateHumanoidModelFromDescriptionAsync(description, Enum.HumanoidRigType.R15)
			for _, part in avatar:GetDescendants() do
				if part:IsA("BasePart") then part.Locked = false end
			end
		end
		return avatar, id
	end

	generation("generate_avatar", function(a, running)
		local avatar, id, autoSetup = makeAvatar(a, running)
		avatar.PrimaryPart = avatar.PrimaryPart or assert(avatar:FindFirstChild("HumanoidRootPart"), "Missing HumanoidRootPart")
		avatar.Name = unique(workspace, if a.avatarName and a.avatarName:find("%S") then a.avatarName else "GeneratedAvatar")
		if a.r15Plus then describeRig(avatar) end
		tag(avatar, id, "GenerateAvatar")
		local pivot, size = avatar:GetBoundingBox()
		avatar:PivotTo(CFrame.new(0, size.Y / 2, 0) * pivot:ToObjectSpace(avatar:GetPivot()))
		avatar.Parent = workspace
		if running then running.progress = 1 end
		return { instance_path = avatar:GetFullName(), avatarName = avatar.Name, generationId = id, autoSetup = autoSetup }
	end)

	-- MaterialGenerationService can stop polling before Roblox finishes a job.
	-- Texture a square mapped to the entire UV range so its maps are usable on
	-- a MaterialVariant. Reuse just the uploaded tile's ID in this place.
	local tileSource
	local function materialTile()
		if tileSource then return tileSource end
		local assets = game:GetService("AssetService")
		local mesh = assets:CreateEditableMesh()
		local vertices, uvs = {}, {}
		for i, uv in {Vector2.zero, Vector2.xAxis, Vector2.one, Vector2.yAxis} do
			vertices[i] = mesh:AddVertex(Vector3.new(uv.X * 8, (1 - uv.Y) * 8, 0))
			uvs[i] = mesh:AddUV(uv)
		end
		for i = 2, 3 do
			local face = mesh:AddTriangle(vertices[1], vertices[i + 1], vertices[i])
			mesh:SetFaceUVs(face, {uvs[1], uvs[i + 1], uvs[i]})
		end
		local status, id = assets:CreateAssetAsync(mesh, Enum.AssetType.Mesh, { Name = "Material tile" })
		mesh:Destroy()
		assert(status == Enum.CreateAssetResult.Success, tostring(id))
		local part = assets:CreateMeshPartAsync(Content.fromUri(string.format("rbxassetid://%.0f", id)))
		tileSource = meshSource(part, {part})
		part:Destroy()
		return tileSource
	end

	local function material(prompt)
		local service = game:GetService("MaterialGenerationService")
		local ok, generated = pcall(service.GenerateMaterialVariantsAsync, service, prompt, 4)
		if not ok then
			if not tostring(generated):find("Job polling limit reached", 1, true) then error(generated, 0) end
			local tile = "A seamless, tileable square of " .. prompt .. ". Fill the entire surface, without borders or shadows."
			local result, _, id = texturedModel(materialTile(), tile, { keepExistingUv = true })
			local surface = result:FindFirstChildWhichIsA("SurfaceAppearance", true)
			assert(surface and surface.ColorMap ~= "", "No material texture returned")
			local maps = { colorMapUrl = surface.ColorMap, normalMapUrl = surface.NormalMap,
				metalnessMapUrl = surface.MetalnessMap, roughnessMapUrl = surface.RoughnessMap }
			result:Destroy()
			return {maps}, id
		end
		local samples = {}
		for i in generated.materialVariants do table.insert(samples, i - 1) end
		assert(#samples > 0, "Studio returned no material samples")
		local url = "https://apis.roblox.com/material-generation/v2/"
		local started = post(url .. "upload-material-async", { operationId = generated.generationId, sampleIds = samples })
		local id = assert(started.operationId, "No material operationId")
		for _ = 1, 120 do
			task.wait(2)
			local data = post(url .. "get-uploaded-material", { operationId = id })
			if data.status == "Complete" then return data.materials end
			assert(data.status ~= "Failed", "Material upload failed")
		end
		error("Material upload timed out", 0)
	end

	generation("generate_material", function(a)
		local prompt = text(a.materialDescription, "materialDescription")
		local name = text(a.materialId, "materialId")
		local base = assert(Enum.Material:FromName(a.baseMaterial), "Invalid baseMaterial")
		local pattern = assert(Enum.MaterialPattern:FromName(a.materialPattern), "Invalid materialPattern")
		assert(not table.find({"Air", "Water", "Glass", "Neon", "ForceField"}, base.Name), "Unsupported baseMaterial")
		local variants, textureId = material(prompt)
		assert(variants and variants[1], "Studio returned no material")
		local materials = game:GetService("MaterialService")
		local folder = materials:FindFirstChild("AssistantMaterials") or Instance.new("Folder")
		folder.Name = "AssistantMaterials"
		folder.Parent = materials
		local first, assets = nil, {}
		for _, maps in variants do
			local variant = Instance.new("MaterialVariant")
			for _, map in {"Color", "Normal", "Metalness", "Roughness"} do
				local url = maps[map:lower() .. "MapUrl"]
				if url then variant[map .. "Map"] = url end
			end
			variant.Name = unique(materials, name, true)
			variant.BaseMaterial = base
			variant.MaterialPattern = pattern
			variant.Parent = folder
			table.insert(assets, variant.ColorMap)
			first = first or variant
		end
		return { BaseMaterial = base.Name, Name = first.Name, instance_path = first:GetFullName(),
			AssetIds = assets, textureGenerationId = textureId }
	end)
end
