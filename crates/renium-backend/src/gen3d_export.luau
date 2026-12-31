-- Engine-side mesh export. Each action makes at most one permission check per
-- distinct mesh asset and reuses the normalized source for the three previews.
do
	local function permissions(s,parts)
		local universe=game.GameId>0
		local subject={subjectType=if universe then "Universe" else "User",subjectId=if universe then game.GameId else Studio:GetUserId()}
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
			assert(not s.closed)
			local batch=table.move(requests,i,math.min(i+49,#requests),1,{})
			local ok,results=pcall(function()
				local url="https://apis.roblox.com/asset-permissions-api/v1/assets/check-permissions"
				return H:JSONDecode(Http:PostAsyncFullUrl(url,H:JSONEncode({requests=batch}))).results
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

	-- GenerationUtils.appendMeshVertices keeps the first vertex per occupied
	-- cell. Reuse the vertex ID array and release editable memory before fitting.
	local function vertices(part,points)
		if not part:IsA("MeshPart") or part.MeshId=="" then return false end
		local ok,mesh=pcall(function()
			return game:GetService("AssetService"):CreateEditableMeshAsync(Content.fromUri(part.MeshId))
		end)
		if not ok or not mesh then return false end
		local samples=mesh:GetVertices()
		local lo,hi=Vector3.one*math.huge,-Vector3.one*math.huge
		for i,id in samples do
			local p=mesh:GetPosition(id)
			if p.Magnitude<math.huge then
				lo,hi=lo:Min(p),hi:Max(p)
				samples[i]=p
			else samples[i]=false end
		end
		mesh:Destroy()
		if lo.X==math.huge then return false end
		local extent=(hi-lo):Max(Vector3.one*1e-6)
		local center,scale,cell,seen=(lo+hi)/2,part.Size/extent,extent/48,{}
		for _,p in samples do
			if not p then continue end
			local v=((p-lo)/cell):Floor()
			local key=(v.X*49+v.Y)*49+v.Z
			if not seen[key] then
				seen[key]=true
				table.insert(points,part.CFrame*((p-center)*scale))
			end
		end
		return true
	end

	local function corners(points,frame,half)
		for i=-1,1,2 do
			for j=-1,1,2 do
				for k=-1,1,2 do table.insert(points,frame*(half*Vector3.new(i,j,k))) end
			end
		end
	end

	function handlers._gen3dHalfSize(p)
		local cf,h=p.CFrame,p.Size/2
		return cf.XVector:Abs()*h.X+cf.YVector:Abs()*h.Y+cf.ZVector:Abs()*h.Z
	end

	-- AdaptiveFramingOps fits twice, first conservatively, then to the foreground.
	local function camera(s,parts,size)
		local canvas=s.canvas
		local cam=workspace.CurrentCamera
		if not cam then return end
		local lo,hi=Vector3.one*math.huge,-Vector3.one*math.huge
		for _,p in parts do
			local extent=handlers._gen3dHalfSize(p)
			lo,hi=lo:Min(p.Position-extent),hi:Max(p.Position+extent)
		end
		local center,half=(lo+hi)/2,(hi-lo)/2
		local dir=cam.CFrame.Position-center
		dir=if dir.Magnitude<0.001 then Vector3.zAxis else dir.Unit
		local up=if math.abs(dir.Y)>0.999 then Vector3.zAxis else Vector3.yAxis
		local f=1/math.tan(math.rad(cam.FieldOfView)/2)
		local radius=math.max(size.X,size.Y,size.Z)*f+size.Z/2
		local sx,sy=0,0
		local basis=CFrame.lookAt(Vector3.zero,-dir,up)
		local points={}
		if canvas then
			for _,p in parts do
				assert(not s.closed)
				if not vertices(p,points) then corners(points,p.CFrame,p.Size/2) end
			end
		else corners(points,CFrame.new(center),half) end
		local reach=0
		for i,p in points do
			local delta=p-center
			reach=math.max(reach,delta.Magnitude)
			points[i]=basis:VectorToObjectSpace(delta)
		end
		local min,max=math.max(0.001,reach*0.01),math.max(radius,reach)*4
		radius=math.clamp(radius,min,max)
		for _,fill in {0.81,0.9} do
			for i=1,8 do
				local l,t,r,b=math.huge,math.huge,-math.huge,-math.huge
				for _,p in points do
					local depth=radius-p.Z
					if depth<=1e-6 then continue end
					local x,y=p.X*f/(2*depth),p.Y*f/(2*depth)
					l,t,r,b=math.min(l,x),math.min(t,y),math.max(r,x),math.max(b,y)
				end
				if l==math.huge then break end
				sx,sy=(l+r)/2,(t+b)/2
				local nextRadius=math.clamp(radius*math.max(r-l,b-t)/fill,min,max)
				local stable=i>1 and math.abs(nextRadius-radius)/math.max(radius,1e-6)<0.01
				radius=nextRadius
				if stable then break end
			end
		end
		local w,h=cam.ViewportSize.X,cam.ViewportSize.Y
		if canvas then w,h,sx,sy=1024,1024,sx*0.5,sy*0.5 end
		local x,y,z,r00,r01,r02,r10,r11,r12,r20,r21,r22=(basis+center+dir*radius):Inverse():GetComponents()
		return {r00,r01,r02,x,r10,r11,r12,y,r20,r21,r22,z,0,0,0,1},{h*f/2,0,w/2-sx*h,0,h*f/2,h/2+sy*h,0,0,1}
	end

	function handlers._gen3dClone(source)
		local restore={}
		local function prepare(p)
			if not p.Archivable then p.Archivable=true; table.insert(restore,p) end
		end
		prepare(source)
		for _,p in source:GetDescendants() do prepare(p) end
		local ok,clone=pcall(source.Clone,source)
		for _,p in restore do p.Archivable=false end
		assert(ok and clone,"Failed to clone instance for asset publish")
		return clone
	end

	-- PreviewCaptureOps.captureOnce. Only a legacy preview needs a camera
	-- and a two-second render window, both owned by the active request.
	function handlers._gen3dSeed(s,target)
		local screen=Instance.new("ScreenGui")
		screen.Name="Gen3dPreviewCapture"
		screen.Archivable=false
		screen.SafeAreaCompatibility=Enum.SafeAreaCompatibility.None
		screen.ScreenInsets=Enum.ScreenInsets.None
		local viewport=Instance.new("ViewportFrame",screen)
		viewport.AnchorPoint=Vector2.one
		viewport.Position=UDim2.fromOffset(1,1)
		viewport.Size=UDim2.fromOffset(512,512)
		viewport.BackgroundColor3=Color3.new()
		viewport.BackgroundTransparency=1
		local model=Instance.new("Model",viewport)
		handlers._gen3dClone(target).Parent=model
		local size=model:GetExtentsSize()
		model:PivotTo(CFrame.identity)
		local view=Instance.new("Camera",viewport)
		local az,el=math.rad(45),math.rad(30)
		local dir=Vector3.new(math.cos(el)*math.sin(az),math.sin(el),math.cos(el)*math.cos(az))
		local up=Vector3.yAxis
		local cam=workspace.CurrentCamera
		if s.aligned then
			view.FieldOfView=10
			if cam then
				local pivot=target:GetPivot()
				local offset=cam.CFrame.Position-pivot.Position
				if offset.Magnitude>0.0001 then
					dir=offset.Unit
					if s.localView then
						dir=pivot:VectorToObjectSpace(dir)
						up=pivot:VectorToObjectSpace(cam.CFrame.UpVector)
					end
				end
			end
		end
		local radius=math.max(size.X,size.Y,size.Z)/math.tan(math.rad(view.FieldOfView)/2)+size.Z/2
		view.CFrame=CFrame.lookAt(dir*(radius*0.5),Vector3.zero,up)
		viewport.CurrentCamera=view
		s.captures[screen]=true
		screen.Parent=game:GetService("CoreGui")
		handlers._gen3dWait(s,2)
		local ok,id=pcall(function() return viewport:CaptureSnapshotAsync() end)
		screen:Destroy()
		s.captures[screen]=nil
		assert(ok and type(id)=="string" and id~="","Failed to snapshot selection: "..tostring(id))
		assert(not s.closed)
		local app=plugin:GetPluginComponent("AssistantApplication")
		local encoded=app:GetImageDataBase64Async(id,{format="png"})
		assert(type(encoded)=="string" and encoded~="","Failed to encode snapshot: "..tostring(encoded))
		return buffer.tostring(game:GetService("EncodingService"):Base64Decode(buffer.fromstring(encoded)))
	end

	function handlers._gen3dSource(s,target,preview,auto,preflip,indexed)
		local source=target
		local parts={}
		if target:IsA("Model") then
			for _,p in target:GetDescendants() do
				if p:IsA("MeshPart") or s.replaceParts and p:IsA("BasePart") then table.insert(parts,p) end
			end
			if #parts==1 and parts[1]:IsA("MeshPart") then source=parts[1] end
		else parts[1]=target end
		if s.checkExport then permissions(s,parts) end
		assert(not s.closed and target.Parent)
		local required=if preview then "The texture preview mesh and hint image must be uploaded as assets"
			else "The mesh must be uploaded as an asset before texture generation"
		if not (if preview then s.previewAsset else s.uploadAsset) then error(required,0) end
		local size=if source:IsA("Model") then source:GetExtentsSize() else source.Size
		local at=source:GetPivot()
		local scale=if source:IsA("MeshPart") and s.atOrigin then 2/math.max(size.X,size.Y,size.Z) else 1
		local extrinsic,intrinsic
		if not auto then
			extrinsic,intrinsic=camera(s,parts,size)
			assert(not s.closed and target.Parent)
		end

		local primary=s.tolerate and source:IsA("BasePart")
		local frame=if primary then source.CFrame else at
		local plan
		if s.reapply and (not preview or s.derotate or s.cachePlan and frame.Rotation:FuzzyEq(CFrame.identity,0.001)) then
			plan={primary=primary}
			for i,p in parts do
				local baked=not primary and p:IsA("MeshPart") and not p.CFrame.Rotation:FuzzyEq(frame.Rotation,0.0001)
				if baked and not s.allowRotated then plan=nil; break end
				plan[i]={part=p,name=p.Name,optional=s.complex and p.Transparency>=1,baked=baked,
					size=p.Size,offset=frame:PointToObjectSpace(p.Position)}
			end
		end
		-- Change the export frame on the clone only. Transform each camera
		-- row by its inverse so a projected point stays on the same pixel.
		local clone=handlers._gen3dClone(source)
		local transform=if plan then CFrame.new(frame.Position)*frame:Inverse() else CFrame.identity
		local origin=transform*(if s.originFix and source:IsA("BasePart") then source.Position else at.Position)
		if preflip then transform=CFrame.new(origin)*s.flip*CFrame.new(-origin)*transform end
		local shift=if source:IsA("Model") or s.atOrigin then origin else Vector3.zero
		clone:PivotTo(transform*at-shift)
		if scale~=1 then clone.Size*=scale end
		if extrinsic then
			for i=1,9,4 do
				local axis=Vector3.new(extrinsic[i],extrinsic[i+1],extrinsic[i+2])
				if preview or not s.passCamera then axis=transform:VectorToWorldSpace(axis) end
				extrinsic[i],extrinsic[i+1],extrinsic[i+2]=axis.X,axis.Y,axis.Z
				extrinsic[i+3]=(extrinsic[i+3]+(shift-transform.Position):Dot(axis))*scale
			end
		end
		local mismatch=if s.derotate and plan then preflip else not transform.Rotation:FuzzyEq(CFrame.identity,0.0001)
		s.sources[target]=if indexed and s.matchPreview and mismatch then nil else plan
		local n=0
		local function tokenize(p)
			if plan and (p:IsA("MeshPart") or s.replaceParts and p:IsA("BasePart")) then
				n+=1
				local name=p.Name:gsub("[^%w_]","_"):gsub("_+","_"):gsub("^_+",""):gsub("_+$",""):sub(1,24)
				p.Name="G3D"..n.."_"..(if name=="" then "mesh" else name)
			end
		end
		tokenize(clone)
		for _,p in clone:GetDescendants() do
			if s.stripFaces and p:IsA("FaceInstance") then p:Destroy() else tokenize(p) end
		end
		local bytes=game:GetService("StudioAssetService"):SerializeInstances({clone})
		clone:Destroy()
		assert(not s.closed and target.Parent)
		local group=game.CreatorType==Enum.CreatorType.Group and game.CreatorId>0
		local service=game:GetService("PublishService")
		local ok,asset=pcall(service.CreateAssetOrAssetVersionAndPollAssetWithTelemetryAsyncWithAddParam,service,bytes,{
			AssetType="Model",AssetName="Gen3d texture source",Description="Gen3d texture source",AssetId=0,
			CreatorId=if group then game.CreatorId else Studio:GetUserId(),
			CreatorType=if group then Enum.AssetCreatorType.Group else Enum.AssetCreatorType.User,
			ContentType="model/x-rbxm",Token="",AdditionalParameters={PublishAsPackage=false},
		})
		if not ok or not asset or type(asset.AssetId)~="number" then error(required,0) end
		return asset.AssetId,extrinsic,intrinsic,scale
	end
end
