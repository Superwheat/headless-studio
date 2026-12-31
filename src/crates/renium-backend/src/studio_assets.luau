do
	local api = "https://apis.roblox.com/"
	local function http()
		return game:GetService("HttpRbxApiService")
	end
	local function get(path)
		return H:JSONDecode(http():GetAsyncFullUrl(api .. path))
	end
	local function id(n)
		return string.format("%.0f", tonumber(n))
	end

	local function inventory(scope, owner, query, kind, limit)
		local filter = scope .. "ids=" .. id(owner)
		if kind then filter = "assetTypes=" .. (if kind == "Package" then "Model" else kind) .. ";" .. filter end
		local data = get("creator-inventory-api/v1/-/creator-inventory-items:search?query=" .. H:UrlEncode(query)
			.. "&filter=" .. filter .. "&maxPageSize=" .. limit)
		return data.items or data.creatorInventoryItems or {}
	end

	local function store(a, limit)
		local category = ({Package = "Model", Mesh = "MeshPart", Image = "Decal"})[a.assetType] or a.assetType or "Model"
		local request = {
			searchCategoryType = category, searchView = "Full", sortCategory = "Relevance", sortDirection = "None",
			query = a.query or "", maxPageSize = limit, includeOnlyVerifiedCreators = a.verifiedCreatorsOnly,
			minPriceCents = a.minPriceCents or (if a.priceFilter == "paid" then 1 else nil),
			maxPriceCents = if a.priceFilter == "free" then 0 else a.maxPriceCents, facets = a.facets, tags = a.tags,
		}
		if category == "Audio" and (a.audioMinDuration or a.audioMaxDuration) then
			request.audioSearchFilters = {minDurationSeconds = a.audioMinDuration, maxDurationSeconds = a.audioMaxDuration}
		elseif a.assetType == "Package" then
			request.modelSearchFilters = {includedSubTypes = {"Package"}}
		end
		local data = H:JSONDecode(http():PostAsyncFullUrl(api .. "toolbox-service/v2/assets:search", H:JSONEncode(request)))
		return data.creatorStoreAssets or {}, data.queryFacets and data.queryFacets.availableFacets
	end

	local function group(a, user)
		if a.groupId then return assert(tonumber(a.groupId), "Expected a numeric groupId") end
		if a.groupName then
			for _, g in game:GetService("GroupService"):GetGroupsAsync(user) do
				if g.Name:lower() == a.groupName:lower() then return g.Id end
			end
			error("No such group for the signed-in user")
		end
		if game.CreatorType == Enum.CreatorType.Group then return game.CreatorId end
	end

	function studioTools.search_asset(a)
		local user = game:GetService("StudioService"):GetUserId()
		local scope, limit = a.scope or "auto", a.maxResults or 5
		local results, sources, skipped, seen = {}, {}, {}, {}
		local answer = {status = "success", query = a.query or "", scope = scope, results = results, searchSources = sources}
		local function search(source)
			local rows
			if source == "creator_store" then
				rows, answer.availableFacets = store(a, limit)
			else
				local owner = if source == "user" then user elseif source == "group" then group(a, user)
					elseif source == "universe" then game.GameId else nil
				assert(owner and owner > 0, "No " .. source .. " inventory for this place")
				rows = inventory(source, owner, answer.query, a.assetType, if a.assetType == "Package" then 50 else limit)
			end
			table.insert(sources, source)
			for _, row in rows do
				local item = row.assetItem or row
				local asset = item.asset
				if not asset then continue end
				local key = id(asset.assetId or asset.id)
				if seen[key] then continue end
				local kind = asset.assetType or asset.type
				if asset.assetTypeId then kind = Enum.AssetType:FromValue(tonumber(asset.assetTypeId)).Name end
				if item.isPackage or table.find(asset.assetSubTypes or asset.subTypes or {}, "Package") then kind = "Package" end
				if a.assetType == "Package" and kind ~= "Package" then continue end
				seen[key] = true
				local product = row.creatorStoreProduct
				local price = product and product.purchasePrice and product.purchasePrice.quantity
				local cents = if price then math.round(price.significand * 10 ^ ((price.exponent or 0) + 2)) else 0
				local creator = row.creator or asset.creator
				table.insert(results, {
					assetId = key, name = asset.displayName or asset.name, assetType = kind, source = source,
					creatorName = creator and creator.name, priceCents = cents, isFree = cents == 0,
					thumbnailUrl = "https://thumbnails.roblox.com/v1/assets?assetIds=" .. key .. "&size=150x150&format=Png",
					creatorStoreUrl = if product then "https://create.roblox.com/store/asset/" .. key else nil,
				})
				if #results >= limit then break end
			end
		end
		for _, source in (if scope == "auto" then a.includeSources or {"user", "group", "universe", "creator_store"} else {scope}) do
			if scope == "auto" and table.find(a.excludeSources or {}, source) then continue end
			local ok, err = pcall(search, source)
			if not ok then
				if scope ~= "auto" then error(err, 0) end
				skipped[source] = tostring(err)
			end
			if #results >= limit then break end
		end
		if next(skipped) then answer.skippedSources = skipped end
		answer.resultCount = #results
		return answer
	end

	local content = {Image = {"Decal", "ColorMap"}, Decal = {"Decal", "Texture"},
		Audio = {"Sound", "SoundId"}, Video = {"VideoFrame", "Video"}}
	local function load(kind, number, uri)
		local link = content[kind]
		if link then
			local item = Instance.new(link[1])
			item[link[2]] = uri
			if kind == "Video" then item.Size = UDim2.fromScale(1, 1) end
			return {item}
		elseif kind == "Mesh" then
			return {game:GetService("AssetService"):CreateMeshPartAsync(Content.fromAssetId(number))}
		elseif kind == "Package" then
			return game:GetService("InsertService"):LoadPackageAssetAsync(uri)
		end
		assert(kind == "Model" or kind == "MeshPart" or kind == "Animation", "Unsupported asset type")
		return game:GetObjectsAsync(uri)
	end

	-- Apply Studio's script sandbox before any imported code enters the place.
	local function sandbox(item)
		if not item:IsA("LuaSourceContainer") or item.Sandboxed then return false end
		local cap = Enum.SecurityCapability
		item.Sandboxed = true
		item.Capabilities = SecurityCapabilities.new(cap.Basic, cap.Audio, cap.LegacySound, cap.Input, cap.UI,
			cap.CreateInstances, cap.RunServerScript, cap.RunClientScript, cap.Animation, cap.Avatar,
			cap.AvatarBehavior, cap.CSG, cap.Physics, cap.DynamicGeneration, cap.Logging, cap.Material)
		return true
	end

	function studioTools.insert_asset(a)
		assert(a.assetId and a.assetId:match("^%d+$"), "Expected a numeric assetId")
		local parent = if a.parentPath then resolve(a.parentPath) else workspace
		local number, kind, name = tonumber(a.assetId), a.assetType, a.assetName
		if not kind then
			local row = get("toolbox-service/v1/items/details?assetIds=" .. a.assetId).data[1]
			local asset = assert(row and row.asset, "No asset details for this id")
			kind = if table.find(asset.subTypes or {}, "Package") then "Package" else Enum.AssetType:FromValue(asset.typeId).Name
			name = name or asset.name
		end
		local items = load(kind, number, "rbxassetid://" .. a.assetId)
		assert(#items > 0, "No objects in asset")
		local guid, inserted, guarded = H:GenerateGUID(false), {}, false
		local tag = "Assistant:" .. guid
		for _, item in items do
			local ok, service = pcall(game.FindService, game, item.ClassName)
			assert(not (ok and service), "Cannot insert a service")
			if item:IsA("MeshPart") then item:ClearAllChildren() end
			guarded = sandbox(item) or guarded
			for _, child in item:GetDescendants() do guarded = sandbox(child) or guarded end
			item.Name = name or item.Name
			item.SourceAssetId = number
			item:AddTag(tag)
		end
		for _, item in items do
			item.Parent = parent
			table.insert(inserted, {name = item.Name, className = item.ClassName, fullPath = item:GetFullName()})
		end
		return {status = "success", assetId = a.assetId, assetName = items[1].Name, assetType = kind,
			isPackage = kind == "Package", sandboxed = guarded, insertedInstances = inserted, insertGuid = guid, tag = tag}
	end

	function studioTools.upload_image(a)
		assert(a.imagePaths and #a.imagePaths > 0, "Missing imagePaths")
		for _, url in a.imagePaths do
			assert(type(url) == "string" and url:match("^https?://[^/]+"), "Expected HTTP or HTTPS image URLs")
		end
		local app = plugin:GetPluginComponent("AssistantApplication")
		local user = game:GetService("StudioService"):GetUserId()
		local uploaded = {}
		for _, url in a.imagePaths do
			if uploaded[url] then continue end
			local image = app:LoadImageAsync(url, {maxSize = Vector2.new(1920, 1920)})
			local name = "Assistant_" .. image.md5 .. ".png"
			local rows = inventory("user", user, name, "Image", 1)
			local asset = rows[1] and rows[1].assetItem.asset
			local existing = asset and (asset.displayName or asset.name) == name and asset.assetId
			uploaded[url] = "rbxassetid://" .. id(existing or publishImage(image.data, name))
		end
		return {text = H:JSONEncode(uploaded)}
	end
end
