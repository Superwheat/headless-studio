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
				local ok, result = pcall(make, a)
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

	local function unique(parent, name)
		local candidate, i = name, 1
		while parent:FindFirstChild(candidate) do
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
		local id = assert(started.jobId or started.primitiveGenerationId, "No generation jobId")
		for _ = 1, 180 do
			task.wait(2)
			local data = H:JSONDecode(request(url .. "/" .. H:UrlEncode(id)))
			local state = string.lower(data.status or "")
			if state == "completed" or state == "succeeded" then return data.result, id end
			if state == "failed" or state == "terminated" or state == "cancelled" or state == "canceled" then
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
		return buffer.tostring(encoding:Base64Decode(buffer.fromstring(image.data)))
	end

	local function imageAsset(image)
		if not image then return end
		local user = game:GetService("StudioService"):GetUserId()
		local asset = game:GetService("PublishService"):CreateAssetOrAssetVersionAndPollAssetWithTelemetryAsyncWithAddParamErrorJson(imageBytes(image), {
			AssetType = "Image", AssetName = "Generation reference", Description = "Reference image for generation",
			CreatorId = user, CreatorType = Enum.AssetCreatorType.User, ContentType = "", Token = "",
			AdditionalParameters = { PublishAsPackage = false },
		})
		return assert(asset.AssetId, "Unable to upload the reference image")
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

	generation("generate_mesh", function(a)
		local prompt = if a.hintImage then nil else text(a.textPrompt, "textPrompt")
		assert(not (a.hintImage and a.textPrompt and a.textPrompt:find("%S")), "Supply either textPrompt or hintImage")
		local size = a.size
		if size then
			for _, key in {"x", "y", "z"} do
				assert(type(size) == "table" and type(size[key]) == "number" and size[key] > 0, "Invalid size." .. key)
			end
		end
		local parts = schema(a, prompt)
		local _, id = cube("model-generations", {
			textPrompt = prompt, imageAssetId = imageAsset(a.hintImage), suggestedSize = size,
			predefinedSchema = if parts then nil else "Body1", schemaDefinition = parts,
			maxTriangleCount = a.maxTriangles or 10000, shouldGenerateTexture = true,
		})
		local model, asset = loadAsset(id)
		model.Name = unique(workspace, if prompt then prompt:gsub("[%.%c]", " ") else "GeneratedMesh")
		if size then
			local ratio = Vector3.new(size.x, size.y, size.z) / model:GetExtentsSize()
			model:ScaleTo(model:GetScale() * math.min(ratio.X, ratio.Y, ratio.Z))
		end
		tag(model, id, "GenerateMesh")
		model.Parent = workspace
		return { instance_path = model:GetFullName(), assetId = asset, generationId = id }
	end)

	local function material(action, body)
		local url = "https://apis.roblox.com/material-generation/v2/"
		local started = post(url .. action .. "-material-async", body)
		local id = assert(started.operationId, "No material operationId")
		local query = if action == "generate" then "get-generated-material" else "get-uploaded-material"
		for _ = 1, 120 do
			task.wait(2)
			local data = post(url .. query, { operationId = id })
			if data.status == "Complete" then return id, data.materials end
			assert(data.status ~= "Failed", "Material " .. action .. " failed")
		end
		error("Material " .. action .. " timed out", 0)
	end

	generation("generate_material", function(a)
		local prompt = text(a.materialDescription, "materialDescription")
		local name = text(a.materialId, "materialId")
		local base = assert(Enum.Material:FromName(a.baseMaterial), "Invalid baseMaterial")
		local pattern = assert(Enum.MaterialPattern:FromName(a.materialPattern), "Invalid materialPattern")
		assert(not table.find({"Air", "Water", "Glass", "Neon", "ForceField"}, base.Name), "Unsupported baseMaterial")
		local id = material("generate", { textPrompt = prompt, samples = 4 })
		local _, variants = material("upload", { operationId = id, sampleIds = {0} })
		local maps = assert(variants[1], "Studio returned no material")
		local variant = Instance.new("MaterialVariant")
		for _, map in {"Color", "Normal", "Metalness", "Roughness"} do
			local url = maps[map:lower() .. "MapUrl"]
			if url then variant[map .. "Map"] = url end
		end
		local materials = game:GetService("MaterialService")
		local folder = materials:FindFirstChild("AssistantMaterials") or Instance.new("Folder")
		folder.Name = "AssistantMaterials"
		folder.Parent = materials
		variant.Name = unique(folder, name)
		variant.BaseMaterial = base
		variant.MaterialPattern = pattern
		variant.Parent = folder
		return { BaseMaterial = base.Name, Name = variant.Name, instance_path = variant:GetFullName() }
	end)
end
