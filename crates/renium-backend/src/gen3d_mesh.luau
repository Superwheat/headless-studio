-- Shared with headless generation. Check each distinct mesh once before exporting.
local function checkMeshExport(parts,s)
	local universe=game.GameId>0
	local subject={subjectType=if universe then "Universe" else "User",subjectId=if universe then game.GameId else game:GetService("StudioService"):GetUserId()}
	local requests,names,denied={},{},{}
	for _,part in parts do
		if not part:IsA("MeshPart") then continue end
		local uri=part.MeshContent.Uri or ""
		local id=tonumber(uri:match("^rbxassetid://(%d+)") or uri:match("[?&][iI][dD]=(%d+)") or uri:match("^(%d+)$") or "")
		if not id or id<=0 then continue end
		if not names[id] then
			names[id]={}
			table.insert(requests,{subject=subject,action="ForkAsset",assetId=id})
		end
		table.insert(names[id],part.Name)
	end
	local unverified="Unable to verify export permissions."
	for i=1,#requests,50 do
		assert(not s or not s.closed)
		local batch=table.move(requests,i,math.min(i+49,#requests),1,{})
		local ok,results=pcall(function()
			local url="https://apis.roblox.com/asset-permissions-api/v1/assets/check-permissions"
			return H:JSONDecode(game:GetService("HttpRbxApiService"):PostAsyncFullUrl(url,H:JSONEncode({requests=batch}))).results
		end)
		assert(ok and type(results)=="table",unverified)
		for j,req in batch do
			local result=assert(results[j],unverified)
			if not result.value or result.value.status~="HasPermission" then
				for _,name in names[req.assetId] do table.insert(denied,name) end
			end
		end
	end
	if #denied>0 then error("You do not have permission to export the following parts: "..table.concat(denied,", "),0) end
end

local function applyMesh(target,source,restore)
	local size,collision,render=target.Size,target.CollisionFidelity,target.RenderFidelity
	target:ApplyMesh(source)
	target.Size=size
	if target.CollisionFidelity~=collision then target.CollisionFidelity=collision end
	if target.RenderFidelity~=render then target.RenderFidelity=render end
	local appearance=source:FindFirstChildOfClass("SurfaceAppearance")
	local old=target:FindFirstChildOfClass("SurfaceAppearance")
	if old and (appearance or restore or source.TextureContent.SourceType~=Enum.ContentSourceType.None) then old.Parent=nil end
	if appearance then appearance.Parent=target end
end
