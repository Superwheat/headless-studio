-- Engine-only operations for the Gen3d composers. Jobs own their continuations.
do
	local base = "https://apis.roblox.com/cube-generation-gateway/api/v1/"
	local function post(path, body)
		return H:JSONDecode(Http:PostAsyncFullUrl(base .. path, H:JSONEncode(body)))
	end

	local function fetch(url)
		local thread = coroutine.running()
		H:RequestInternal({Url=url,Method="GET"}):Start(function(_, response)
			task.defer(thread, response)
		end)
		local response = coroutine.yield()
		if not response or (response.StatusCode or 0) <= 0 then return end
		assert(response.StatusCode >= 200 and response.StatusCode < 300, response.StatusMessage)
		return response.Body
	end

	local function download(url)
		assert(type(url) == "string" and url:match("^https://"), "Image unavailable")
		return assert(fetch(url), "Failed to download the generated result")
	end

	local function job(s, path, body, limit, existing, started)
		assert(not s.closed)
		local id = existing or assert(post(path,body).jobId, "Missing jobId")
		if started and not existing and not s.closed then started(id) end
		local url = base .. path .. "/" .. H:UrlEncode(id)
		for left = limit or 120, 1, -1 do
			assert(not s.closed)
			local raw = fetch(url)
			assert(not s.closed)
			if raw then
				local data = H:JSONDecode(raw)
				local state = string.lower(data.status or "")
				if state == "completed" or state == "succeeded" or state == "success" then
					assert(data.result or path == "texture-generations", "Generation completed without a result")
					return data.result, id
				elseif state == "terminated" or state == "failed" or state == "error" then
					error(data.errorMessage or data.error or "Generation failed", 0)
				elseif state == "canceled" or state == "cancelled" then
					error("Generation was canceled", 0)
				end
			end
			assert(left > 1, "Operation timed out")
			handlers._gen3dWait(s,3)
		end
	end

	local function tag(s,x,id,kind,model)
		x:SetAttribute("RBX_AI_GENERATED",true)
		x:SetAttribute("RBX_AI_GENERATION_ID",id)
		x:SetAttribute("RBX_AI_GENERATION_TYPE",kind)
		x:AddTag("RBXAIGeneratedAsset")
		if s.flow then
			local flow=if kind=="Scene" then "scene" elseif kind=="GenerateMesh" then "mesh"
				elseif model=="rbx-texture-2" then "texture2" else "texture1"
			x:SetAttribute("RBX_AI_MODEL_FLOW",flow)
			x:AddTag("AssistantAIGeneratedAsset")
		end
	end

	local function xyz(v) return {x=v.X, y=v.Y, z=v.Z} end
	local function bounds(x)
		if x:IsA("Model") then return x:GetBoundingBox() end
		return x.CFrame, x.Size
	end
	local function place(x,target)
		local cf,size = bounds(x)
		local at,limit = bounds(target)
		local ratios = limit / size
		local factor = math.min(ratios.X, ratios.Y, ratios.Z)
		if factor > 0 and factor < math.huge then
			if x:IsA("Model") then x:ScaleTo(x:GetScale()*factor) else x.Size *= factor end
			cf = bounds(x)
		end
		x:PivotTo(at * cf:ToObjectSpace(x:GetPivot()))
	end

	-- IPC packets must fit even when a reference approaches the 5 MiB limit.
	local function thumbnail(s,update,slot,bytes)
		local encoded=buffer.tostring(game:GetService("EncodingService"):Base64Encode(buffer.fromstring(bytes)))
		for i=1,#encoded,393216 do
			update(s,{slot=slot,chunk=encoded:sub(i,i+393215),last=i+393215>=#encoded})
		end
	end

	local function pick(s,update)
		local app=plugin:GetPluginComponent("AssistantApplication")
		local key="Gen3dReferenceImageInitDirectory"
		local ok,dir=pcall(function() return app:GetUserSettingsAsync(key) end)
		if s.closed then return end
		local path=app:OpenFileDialogAsync({"jpg","jpeg","png"},"Select an image",if ok and type(dir)=="string" then dir else ".")
		if s.closed or type(path)~="string" or path=="" then return {picked=false} end
		local folder=path:match("^(.*)[/\\]")
		if folder then pcall(function() app:SetUserSettingsAsync(key,folder) end) end
		assert(not s.closed)
		local bytes=app:ImportFileBinaryAsync(path,5242880)
		assert(not s.closed)
		assert(type(bytes)=="string" and #bytes>0,"File is empty or could not be read: "..path)
		table.insert(s.images,{bytes=bytes})
		thumbnail(s,update,0,bytes)
	end

	local imageRequired="Reference images must be uploaded as assets before image generation"
	local function imageAsset(image,description,required)
		if not image.id then
			local user=Studio:GetUserId()
			local service=game:GetService("PublishService")
			local ok,asset=pcall(service.CreateAssetOrAssetVersionAndPollAssetWithTelemetryAsyncWithAddParamErrorJson,service,image.bytes,{
				AssetType="Image",AssetName="Gen3dReferenceImage_"..user.."_"..os.time(),Description=description,
				CreatorId=user,CreatorType=Enum.AssetCreatorType.User,ContentType="",Token="",AdditionalParameters={PublishAsPackage=false},
			})
			if not ok or not asset or type(asset.AssetId)~="number" then error(required,0) end
			image.id=asset.AssetId
			image.bytes=nil
		end
		return image.id
	end

	local function imageIds(s,a)
		if #s.images==0 then return end
		local texture=s.tool=="Texture" and s.batched
		local description=if s.tool=="Scene" then "Reference image for scene generation"
			elseif texture then "Reference image for texture preview" else "Reference image for image generation"
		local required=if texture then "The texture preview mesh and hint image must be uploaded as assets"
			elseif s.tool=="Scene" then "Scene reference images must be uploaded as assets" else imageRequired
		if not (if texture then s.previewUpload else s.canUpload) then error(required,0) end
		local ids={}
		for i,image in s.images do
			assert(not s.closed)
			ids[i]=imageAsset(image,description,required)
		end
		return ids
	end

	-- Both the three-option picker and a batch of selected targets use at
	-- most three active jobs. Each completion immediately takes the next item.
	local function parallel(s,count,run)
		local thread=coroutine.running()
		local pending,index,ready=math.min(3,count),0,0
		local failure
		local function worker()
			while index<count and not s.closed do
				index+=1
				local ok,err=pcall(run,index)
				if ok then ready+=1 else failure=err end
			end
			pending-=1
			if pending==0 then task.defer(thread) end
		end
		assert(pending>0,"Selection is empty")
		for _=1,pending do task.defer(worker) end
		coroutine.yield()
		if ready==0 then error(failure or "Unable to generate previews.",0) end
		return ready<count and tostring(failure) or nil
	end

	local function previewLoader(s,a,target,count,seed)
		local texture=s.tool=="Texture"
		local prompt,ids=a.prompt,a.images
		local auto=seed~=nil or a.auto
		if s.template then prompt=s.template:gsub("{user prompt}",function() return a.prompt end,1) end
		if prompt=="" then prompt=nil end
		local refs={}
		if texture and s.batched then
			local asset,extrinsic,intrinsic,scale=handlers._gen3dSource(s,target,true,auto and s.skipAuto)
			local result,id=job(s,"texture-previews",{
				assetId=asset,imageAssetId=ids and ids[1],textPrompt=prompt,n=count,
				partialResults=s.indexed or nil,previewResolution=if s.indexed then 512 else nil,
				cameraExtrinsic=not auto and extrinsic or nil,cameraIntrinsic=not auto and intrinsic or nil,
			},60)
			for _,entry in (if result[1] then result else {result}) do
				local images=s.indexed and entry.images
				if images and #images>0 then
					table.sort(images,function(x,y) return (x.index or math.huge)<(y.index or math.huge) end)
				else images=entry.imageUrls end
				for _,item in images or {} do
					local ref=if type(item)=="string" then {previewUrl=item} else item
					ref.asset,ref.previewId,ref.scale=asset,id,scale
					ref.extrinsic=entry.camera and entry.camera.extrinsic or extrinsic
					ref.intrinsic=entry.camera and entry.camera.intrinsic or intrinsic
					table.insert(refs,ref)
				end
			end
		elseif texture then
			if not s.canUpload then error(imageRequired,0) end
			assert(not s.closed)
			local bytes=handlers._gen3dSeed(s,target)
			assert(not s.closed)
			ids=if ids then table.clone(ids) else {}
			table.insert(ids,1,imageAsset({bytes=bytes},"Reference image for image generation",imageRequired))
		end
		return function(i)
			if not texture or not s.batched then
				local previous=a.ids and a.ids[i]
				if a.ids then assert(type(previous)=="string" and previous~="","Missing preview ID") end
				local result=job(s,"image-generations",{
					textPrompt=prompt,model=s.imageModel,imageAssetIds=ids,removeBackground=true,seed=seed,
				},60,previous,function(id)
					if not texture then
						local ids=s.referenceIds
						for j=#ids+1,i-1 do ids[j]="" end
						ids[i]=id
						handlers._gen3dMeshEdit(s,"Generate AI Mesh Previews",{ReferenceIds=H:JSONEncode(ids),
							SelectedReference=false,NamingParts=false,GenerationId=false})
					end
				end)
				refs[i]={previewUrl=result.image.presignedUrl}
			end
			local ref=refs[i]
			if not ref or not ref.previewUrl then
				error(if ref and ref.moderationStatus then "Texture preview image was not returned (moderation status: "..ref.moderationStatus..")"
					else "Texture preview did not return an image for this slot",0)
			end
			local bytes=download(ref.previewUrl)
			assert(not s.closed)
			if texture and not ref.index then ref.bytes=bytes end
			return ref,bytes
		end
	end

	local function choices(s,a,update)
		s.references={}
		if s.tool=="Mesh" then s.referenceIds={} end
		if s.sources then
			for target in s.marks do handlers._gen3dUnmark(s,target) end
			table.clear(s.sources)
			s.target=assert(s.targets[1])
		end
		if s.target then handlers._gen3dMark(s,s.target,"running") end
		local load=previewLoader(s,a,s.target,3)
		local failure=parallel(s,3,function(i)
			local ref,bytes=load(i)
			s.references[i]=ref
			thumbnail(s,update,i,bytes)
		end)
		if s.target then handlers._gen3dMark(s,s.target,"pending") end
		return {choices=true,partial=failure~=nil,naming=a.naming}
	end

	local function fetchScene(s,a)
		local b = assert(s.box,"The scene bounds box is no longer available.")
		local result,id = job(s,"generate-scene", {
			textPrompts = if a.prompt ~= "" then {a.prompt} else nil, imageAssetIds=a.images,
			sceneSize=xyz(b.Size),originWorldCoordinate=xyz(b.Position),useMeshGen=a.mesh,
			adminOptions=if a.quality ~= "low" then {quality=a.quality} else nil,
		},240)
		local source = download(assert(result.scriptUrl,"Scene generation completed but no script was returned."))
		assert(not s.closed and s.box == b)
		return source,id
	end

	local function execute(s,source,id)
		assert(not s.closed)
		local bridge = plugin:GetPluginComponent("AssistantBridge")
		local token = bridge:BindCodeAsync(source)
		if s.closed then return bridge:StopCodeAsync(token) end
		local recording = History:TryBeginRecording("Generate","Generate")
		if not recording then
			bridge:StopCodeAsync(token)
			error("Another recording is in progress",0)
		end
		s.bound = token
		local ok,err = pcall(function()
			local script = Instance.new("Script")
			script.Name, script.Disabled = "GeneratedLayout", true
			script:AddTag("RBXAI-GeneratedLayout-" .. (s.requestId:match("([^%-]+)$") or s.requestId))
			tag(s,script,id,"Scene")
			script.Parent = workspace
			game:GetService("ScriptEditorService"):UpdateSourceAsync(script,function() return source end)
			assert(not s.closed)
			if game:GetEngineFeature("AssistantExecuteLuauArguments") then
				bridge:RunCodeAsync(token,nil)
			else
				bridge:RunBoundCodeAsync(token)
			end
		end)
		s.bound = nil
		History:FinishRecording(recording, if ok and not s.closed then Enum.FinishRecordingOperation.Commit else Enum.FinishRecordingOperation.Cancel)
		if not ok then
			if not s.closed then pcall(bridge.StopCodeAsync, bridge, token) end
			error(err,0)
		end
	end

	-- Downloads overlap, but script execution and its undo recording are FIFO.
	local executing,queue=false,{}
	local function scene(s,a,update)
		local source,id=fetchScene(s,a)
		update(s,{scene="executing"})
		if executing then
			table.insert(queue,coroutine.running())
			coroutine.yield()
		end
		executing=true
		local ok,err=pcall(execute,s,source,id)
		local nextRun=table.remove(queue,1)
		executing=nextRun~=nil
		if nextRun then task.spawn(nextRun) end
		if not ok then error(err,0) end
	end

	local function texture(s,a,target,ref)
		local asset,extrinsic,intrinsic,scale=ref.asset,ref.extrinsic,ref.intrinsic,ref.scale
		local compensate=if a.model=="rbx-texture-2" then s.flipQuality else s.flipFast
		local preflip=s.reapply and compensate and not s.fixRotation
		if not asset or s.reapply and (not s.cachePlan or preflip or not s.sources[target]) then
			asset,extrinsic,intrinsic,scale=handlers._gen3dSource(s,target,false,a.auto,preflip,ref.index)
		end
		assert(not s.closed and target.Parent)
		local hint=if not ref.index then imageAsset(ref,"Hint image for texture generation",
			"The texture hint image must be uploaded as an asset before texture generation") else nil
		if a.model~="rbx-texture-2" or ref.index then extrinsic,intrinsic=nil,nil end
		local _,id=job(s,"texture-generations",{
			assetId=asset,imageAssetId=hint,cameraExtrinsic=extrinsic,cameraIntrinsic=intrinsic,
			textPrompt=if s.textureTemplate then string.format(s.textureTemplate,a.prompt) else a.prompt,
			model=a.model,keepExistingUv=if a.index then a.uv else nil,
			texturePreviewId=if ref.index then ref.previewId else nil,imageIndex=ref.index,rotateMesh=s.rotate,
		})
		local out={id=id,target=target,model=a.model,compensate=compensate,scale=scale}
		if a.model~="rbx-texture-2" then
			out.upgrade={prompt=a.prompt,auto=a.auto,index=a.index,uv=a.uv,model="rbx-texture-2"}
			out.ref=ref
		end
		return out
	end

	local function preview(s,a,target)
		local ref=if a.index and not a.generation then assert(s.references[a.index],"Missing preview image") else nil
		local result,id = job(s,"model-generations", {
			textPrompt=a.prompt, imageS3Url=ref and ref.previewUrl,
			predefinedSchema=if a.parts then nil else "Body1",schemaDefinition=a.parts,
			suggestedSize=xyz(target.Size), maxTriangleCount=a.triangles, shouldGenerateTexture=a.texture,
		},nil,a.generation,function(id)
			handlers._gen3dMeshEdit(s,"Generate AI Mesh",{GenerationId=id})
		end)
		local x = game:GetService("GenerationService"):LoadModelFromUrlAsync(result.modelRbxmUrl)
		if s.closed or not target.Parent then x:Destroy(); error("Generation was canceled",0) end
		x.Name = a.prompt
		tag(s,x,id,"GenerateMesh")
		place(x,target)
		x.Archivable=false
		x:AddTag("RBX_Gen3dMeshPreview")
		x:SetAttribute("RBX_Gen3dMeshPreviewOwner",Studio:GetUserId())
		table.insert(s.outputs,{x=x,id=id,target=target})
		x.Parent = workspace
	end

	local function meshes(root,mixed)
		if root:IsA("MeshPart") then return {root} end
		local parts={}
		for _,p in root:GetDescendants() do
			if p:IsA("MeshPart") or mixed and p:IsA("BasePart") then table.insert(parts,p) end
		end
		return parts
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

	-- PartReinsert. Suspend affected joints while changing endpoints, and
	-- record property edits in order so reverting restores the original graph.
	local function suspend(root,replaced)
		local disabled={}
		local objects=root:GetDescendants()
		table.insert(objects,root)
		for _,x in objects do
			if x:IsA("JointInstance") and x.Enabled and (replaced[x.Part0] or replaced[x.Part1])
				or x:IsA("Constraint") and x.Enabled and (replaced[x.Attachment0] or replaced[x.Attachment1]) then
				x.Enabled=false
				table.insert(disabled,x)
			end
		end
		return disabled,objects
	end

	local function reinsert(root,pairs,preservePhysics)
		local changes,affected={},{}
		local function set(x,key,value)
			table.insert(changes,{x,key,x[key]})
			x[key]=value
		end
		for old,new in pairs do
			affected[old],affected[new]=true,true
			for _,child in old:GetChildren() do
				if child:IsA("Attachment") then affected[child]=true end
			end
		end
		local disabled,objects=suspend(root,affected)
		for old,new in pairs do
			for _,key in {"Name","Anchored","CanCollide","CanQuery","CanTouch","CastShadow","Massless","CollisionGroup",
				"Transparency","Locked"} do new[key]=old[key] end
			if preservePhysics then
				for _,key in {"CustomPhysicalProperties","RootPriority"} do new[key]=old[key] end
			end
			for k,v in old:GetAttributes() do new:SetAttribute(k,v) end
			for _,name in old:GetTags() do new:AddTag(name) end
			new.PivotOffset=new.CFrame:ToObjectSpace(old:GetPivot())
			new.Parent=nil
			set(new,"Parent",old.Parent)
			for _,child in old:GetChildren() do
				if child:IsA("SurfaceAppearance") or child:IsA("DataModelMesh") then continue end
				local world=child:IsA("Attachment") and child.WorldCFrame
				if world then table.insert(changes,{child,"CFrame",child.CFrame}) end
				set(child,"Parent",new)
				if world then child.WorldCFrame=world end
			end
		end
		for _,x in objects do
			local joint=x:IsA("JointInstance")
			if joint or x:IsA("WeldConstraint") or x:IsA("NoCollisionConstraint") then
				for _,key in {"Part0","Part1"} do
					local old=x[key]
					local new=pairs[old]
					if not new then continue end
					if joint then
						local pose=if key=="Part0" then "C0" else "C1"
						set(x,pose,new.CFrame:ToObjectSpace(old.CFrame)*x[pose])
					end
					set(x,key,new)
				end
			elseif x:IsA("ObjectValue") and pairs[x.Value] then set(x,"Value",pairs[x.Value])
			elseif x:IsA("Model") and pairs[x.PrimaryPart] then set(x,"PrimaryPart",pairs[x.PrimaryPart]) end
		end
		for old in pairs do set(old,"Parent",nil) end
		for _,x in disabled do x.Enabled=true end
		return function()
			local paused=suspend(root,affected)
			for i=#changes,1,-1 do
				local change=changes[i]
				change[1][change[2]]=change[3]
			end
			for _,x in paused do x.Enabled=true end
		end
	end

	-- Exporters can collapse names. Use the nearest group only within half
	-- the minimum separation, preserving input order for coincident parts.
	local function byPosition(plan,sources,locked,flip)
		local groups,mapped,radius={},table.clone(locked),math.huge
		for i,p in ipairs(plan) do
			if locked[i] then continue end
			local same,nearest=nil,math.huge
			for _,g in groups do
				local d=(g.offset-p.offset).Magnitude
				if d<=0.001 and (g.size-p.size).Magnitude<=0.001 then same=g; break end
				nearest=math.min(nearest,d)
			end
			if same then table.insert(same.indices,i) else
				radius=math.min(radius,nearest/2)
				table.insert(groups,{offset=p.offset,size=p.size,indices={i},next=1})
			end
		end
		if #groups==1 then radius=math.max(0.001,groups[1].size.Magnitude) end
		if radius<=0 then return end
		for _,source in sources do
			local pos=if flip then flip*source.Position else source.Position
			local best,distance=nil,math.huge
			for _,g in groups do
				local d=(pos-g.offset).Magnitude
				if d<distance then best,distance=g,d end
			end
			if distance>radius or not best.indices[best.next] then return end
			mapped[best.indices[best.next]]=source
			best.next+=1
		end
		return mapped
	end

	local function resolve(s,plan,root,flip)
		if plan.primary or #plan==1 then
			local single=meshes(root)
			return if #single==1 then single else nil
		end
		local sources,entries={},{}
		local function collect(entry)
			if entry:IsA("MeshPart") then table.insert(sources,entry); return true end
			local start=#sources
			for _,child in entry:GetChildren() do
				if not collect(child) then return false end
			end
			if #sources==start+1 then entries[#sources]=entry
			elseif #sources>start then
				if not entry:IsA("Model") or not s.descend then return false end
			end
			return true
		end
		for _,entry in (if root:IsA("MeshPart") then {root} else root:GetChildren()) do
			local start=#sources
			if not collect(entry) or #sources==start then return end
		end
		local mapped,duplicates,matched,invalid={},{},0,false
		for i,source in sources do
			local token=entries[i] and entries[i].Name:match("^G3D(%d+)_")
			local index=tonumber(token or source.Name:match("^G3D(%d+)_") or "")
			if not index or not plan[index] then invalid=true
			elseif mapped[index]~=nil then
				if mapped[index] then
					duplicates[index]={mapped[index]}
					matched-=1
					mapped[index]=false
				end
				table.insert(duplicates[index],source)
			else
				mapped[index]=source
				matched+=1
			end
		end
		if #sources==#plan and matched<#plan then
			local resolved
			if not invalid then
				local collapsed={}
				for i=1,#plan do
					local group=duplicates[i]
					if group then table.move(group,1,#group,#collapsed+1,collapsed) end
				end
				resolved=byPosition(plan,collapsed,mapped,flip)
			end
			resolved=resolved or byPosition(plan,sources,{},flip)
			if resolved then return resolved end
		end
		if matched==0 or not s.complex and matched~=#sources then return end
		return mapped
	end

	-- Resolve the entire mapping before touching any live part. Ambiguous
	-- imports take the regular replace/place-beside path.
	local function reapply(s,out,x,plan,flip)
		local target=if s.replace then out.target else handlers._gen3dClone(out.target)
		if not target then return end
		local parts=meshes(target,s.replaceParts)
		if #plan~=#parts then return end
		local mapped=resolve(s,plan,x,flip)
		if not mapped then return end
		local first=parts[1]
		local turn=not flip and s.flipPart and out.compensate and first
			and (if plan.primary then first.CFrame else first:GetPivot()).Rotation:FuzzyEq(CFrame.identity,0.001)
		if turn then
			if not plan.primary and #meshes(target,true)~=1 then return end
			if not first:IsA("MeshPart") or #first:GetJoints()>0 then return end
			for _,child in first:GetDescendants() do
				if child:IsA("Attachment") or child:IsA("FaceInstance") or child:IsA("SurfaceGuiBase") then return end
			end
		end
		local replacements,poses={},{}
		local rotation=target:GetPivot().Rotation
		for i,p in parts do
			if plan[i].name~=p.Name or s.replace and plan[i].part~=p then return end
			if p:IsA("MeshPart") and (p.HasSkinnedMesh or p:FindFirstChildOfClass("WrapTarget")
				or p:FindFirstChildOfClass("Bone") or not p.Archivable) then return end
			if not mapped[i] then
				if not s.complex and not plan[i].optional then return end
			elseif flip or plan[i].baked or not p:IsA("MeshPart") then
				local incoming=if flip then flip*mapped[i].CFrame else mapped[i].CFrame
				local pose=CFrame.new(p.Position)*rotation*CFrame.new(incoming.Position-plan[i].offset)
				if flip then pose*=incoming.Rotation end
				if (flip or not p:IsA("MeshPart")) and not pose.Rotation:FuzzyEq(p.CFrame.Rotation,0.0001)
					and (p:FindFirstChildWhichIsA("FaceInstance") or p:FindFirstChildWhichIsA("SurfaceGuiBase")) then return end
				replacements[p],poses[mapped[i]]=mapped[i],pose
			end
		end
		if s.replace then
			out.prior={attrs=target:GetAttributes(),generated=target:HasTag("RBXAIGeneratedAsset"),
				assistant=target:HasTag("AssistantAIGeneratedAsset"),meshes={}}
			for i,p in parts do
				if not mapped[i] or replacements[p] then continue end
				local copy=assert(p:Clone())
				copy:ClearAllChildren()
				local appearance=p:FindFirstChildOfClass("SurfaceAppearance")
				if appearance then appearance:Clone().Parent=copy end
				table.insert(out.prior.meshes,{p,copy})
			end
		end
		if next(replacements) then
			for new,pose in poses do new.CFrame=pose end
			local undo=reinsert(target,replacements,s.complex)
			if out.prior then out.prior.undo=undo end
		end
		for i,p in parts do
			if mapped[i] and not replacements[p] then applyMesh(p,mapped[i],false) end
		end
		if turn then out.turn=first end
		if not x:IsDescendantOf(target) then x:Destroy() end
		return target
	end

	-- Extra meshes are tolerated only when a single primary can be identified.
	local function primaryMesh(root,tolerate)
		local parts=meshes(root)
		if #parts==1 then return parts[1] end
		assert(tolerate,"Expected exactly one part when loading textured model asset, got "..#parts)
		local token,wrapper,shallow,depth=nil,nil,nil,math.huge
		for _,p in parts do
			if p.Name:match("^G3D1_") then token=if token==nil then p else false
			elseif p.Parent.Name:match("^G3D1_") then wrapper=if wrapper==nil then p else false end
			local n,parent=0,p.Parent
			while parent~=root do n+=1; parent=parent.Parent end
			if n<depth then shallow,depth=p,n elseif n==depth then shallow=false end
		end
		return assert(token or wrapper or shallow,"Textured model asset root is not a MeshPart")
	end

	-- GenerationUtils.collectFlattenedParts removes only known export
	-- containers. A user model named Workspace nested inside one stays intact.
	local function textureAsset(s,out,objects)
		local parts=meshes(out.target,s.replaceParts)
		out.single=#parts==1 and parts[1]:IsA("MeshPart") and parts[1]
		local flatten=not out.single and s.descend
		local model=Instance.new("Model")
		local function collapse(node)
			if not node:IsA("Model") then return node end
			local list=node:GetChildren()
			if #list~=1 or not list[1]:IsA("MeshPart") or node.Name~=list[1].Name.."_Node" then return node end
			list[1].Parent=node.Parent
			node:Destroy()
			return list[1]
		end
		local function unwrap(node,exporter)
			local group=node:IsA("Model")
			local wrapper=group and (node.Name=="world" or node.Name=="Roblox Generated Object")
			if wrapper or group and exporter and node.Name=="Workspace" then
				local list=node:GetChildren()
				if not wrapper and #list==1 and list[1]:IsA("Model") then list=list[1]:GetChildren() end
				for _,child in list do unwrap(child,flatten and wrapper) end
				node:Destroy()
				return
			end
			if flatten then
				node=collapse(node)
				for _,p in node:GetDescendants() do collapse(p) end
			end
			node.Parent=model
		end
		for _,node in objects do unwrap(node,flatten) end
		local list=model:GetChildren()
		if not out.single then
			assert(#list>0,"No parts returned when loading textured model asset")
			return model
		end
		assert(s.tolerate or #list==1,"Expected exactly one part when loading textured model asset, got "..#list)
		local x=primaryMesh(model,s.tolerate)
		if s.tolerate then
			for _,child in x:GetDescendants() do
				if child:IsA("BasePart") then child:Destroy() end
			end
		end
		x.Parent=nil
		model:Destroy()
		if out.scale and out.scale~=1 then x.Size/=out.scale end
		return x
	end

	local function insertTexture(s,out,x)
		local source=out.target
		local parent=assert(source.Parent)
		local plan=s.sources[source]
		local multi=not out.single
		local flip=multi and s.complex and (s.fixRotation or not s.reapply) and out.compensate and s.flip
		local pivot=if multi then source:GetPivot() else out.single.CFrame
		if not plan then pivot=if multi or s.atOrigin then CFrame.new(pivot.Position) else source:GetPivot() end
		local applied=plan and reapply(s,out,x,plan,flip)
		if applied then x=applied else
			x.Name=x.Name:gsub("^G3D%d+_","")
			for _,p in x:GetDescendants() do p.Name=p.Name:gsub("^G3D%d+_","") end
		end
		local move=CFrame.identity
		if s.replace then
			x.Name=source.Name
			if x~=source then out.parent=parent; source.Parent=nil end
		else
			local _,size=bounds(source)
			local _,newSize=bounds(x)
			move=CFrame.new((size.X+newSize.X)/2+1,0,0)
			x.Name=source.Name.." (Textured)"
		end
		if not applied and multi then
			x:PivotTo(pivot*move*(flip or CFrame.identity)*x:GetPivot())
		elseif applied and not s.replace and s.tolerate then
			x:PivotTo(pivot*move*pivot:Inverse()*x:GetPivot())
		elseif not applied or not s.replace then x:PivotTo(pivot*move) end
		if not applied and out.compensate and not flip then x:PivotTo(x:GetPivot()*s.flip) end
		if out.turn then
			out.turn.CFrame*=s.flip
			out.flipped=out.turn.CFrame.Rotation
		end
		out.final=x
		out.unique="RBXAI-TexturedMesh-"..H:GenerateGUID(false)
		x:AddTag(out.unique)
		tag(s,x,out.id,"TextureGen",out.model)
		x.Parent=parent
	end

	local function revert(out)
		if out.prior then
			local x=out.target
			if out.prior.undo then out.prior.undo() end
			for _,pair in out.prior.meshes do applyMesh(pair[1],pair[2],true) end
			if out.flipped and out.turn.CFrame.Rotation:FuzzyEq(out.flipped,0.0001) then
				out.turn.CFrame*=CFrame.Angles(0,math.pi,0)
			end
			x:RemoveTag(out.unique)
			for _,k in {"RBX_AI_GENERATED","RBX_AI_GENERATION_ID","RBX_AI_GENERATION_TYPE","RBX_AI_MODEL_FLOW"} do
				x:SetAttribute(k,out.prior.attrs[k])
			end
			if not out.prior.generated then x:RemoveTag("RBXAIGeneratedAsset") end
			if not out.prior.assistant then x:RemoveTag("AssistantAIGeneratedAsset") end
		else
			out.final.Parent=nil
			if out.parent then out.target.Parent=out.parent end
		end
	end

	local function recorded(label,fn)
		local recording=assert(History:TryBeginRecording(label,label))
		local ok,err=pcall(fn)
		History:FinishRecording(recording,if ok then Enum.FinishRecordingOperation.Commit else Enum.FinishRecordingOperation.Cancel)
		if not ok then error(err,0) end
	end

	local function insert(s,output)
		local texture = output~=nil
		local outputs=if texture then {output} else s.outputs
		local ready={}
		for _,out in outputs do
			local universe = if game.GameId > 0 then game.GameId else nil
			if not out.asset then
				local result
				if texture and not s.asyncUpload then
					result=post("texture-generations/"..H:UrlEncode(out.id).."/upload-asset",{universeId=universe})
				else
					result=job(s,"asset-upload",{generationId=out.id,universeId=universe})
				end
				out.asset=assert(result.assetId)
			end
			assert(not s.closed and (if texture then out.target.Parent else out.x.Parent))
			local objects=game:GetObjectsAsync("rbxassetid://"..int(out.asset))
			if s.closed then
				for _, object in objects do object:Destroy() end
				return
			end
			local x=assert(objects[1])
			if texture then x=textureAsset(s,out,objects)
			elseif #objects>1 or not x:IsA("PVInstance") then
				x=Instance.new("Model")
				for _,child in objects do child.Parent=x end
			end
			if not texture then
				local world=x:FindFirstChild("world")
				if world and world:IsA("Model") then
					for _,child in world:GetChildren() do child.Parent=x end
					world:Destroy()
				end
				x.Name=out.x.Name
				place(x,out.x)
				tag(s,x,out.id,"GenerateMesh")
			end
			table.insert(ready,x)
		end
		assert(not s.closed)
		recorded(if texture then "Insert AI Textured Model" else "Insert AI Generated Mesh",function()
			for i,x in ready do
				if texture then insertTexture(s,output,x) else x.Parent=workspace end
			end
		end)
		if texture then
			s.sources[output.target]=nil
			if output.target~=output.final then handlers._gen3dUnmark(s,output.target) end
			handlers._gen3dMark(s,output.final,"succeeded")
			table.insert(s.outputs,output)
			return
		end
		for _,out in s.outputs do out.x:Destroy() end
		table.clear(s.outputs)
		handlers._gen3dDiscard(s)
		game:GetService("Selection"):Set(ready)
	end

	-- Consume each decision once. Upgrades start from the original mesh and
	-- reuse the selected preview without regenerating the reference image.
	local function settle(s,a)
		local out=assert(s.outputs[a.slot])
		if a.action=="upgrade" then assert(out.upgrade) end
		if a.action~="accept" then
			recorded("Revert AI Textured Model",function() revert(out) end)
		end
		handlers._gen3dUnmark(s,out.final)
		table.remove(s.outputs,a.slot)
		if a.action=="upgrade" then
			handlers._gen3dMark(s,out.target,"running")
			out.ref.asset=nil
			insert(s,texture(s,out.upgrade,out.target,out.ref))
		end
		return if #s.outputs==0 then {accepted=true} else {done=true}
	end

	local function results(s)
		local rows=table.create(#s.outputs)
		for i,out in s.outputs do
			local m=s.marks[out.final]
			if m then m.slot=i end
			rows[i]={at=m and m.axes(),upgrade=out.upgrade~=nil,callout=s.callout and s.mesh,tips=s.tips}
		end
		return rows
	end

	local nextSeed=1
	local function batch(s,a)
		local targets=table.clone(s.targets)
		table.clear(s.sources)
		local message=parallel(s,#targets,function(i)
			local target=targets[i]
			handlers._gen3dMark(s,target,"running")
			assert(target.Parent)
			local seed=nextSeed
			nextSeed+=1
			local load=previewLoader(s,a,target,1,seed)
			insert(s,texture(s,a,target,load(1)))
		end)
		return {done=true,warning=message}
	end

	function handlers._gen3dRun(s,a,update)
		if s.busy then return end
		s.busy=true
		task.spawn(function()
			local mesh=s.tool=="Mesh" and a.op~="pick"
			if mesh then
				s.progress=if a.op=="accept" then "Publishing..." elseif a.op=="parts" then "Choosing parts..."
					elseif a.op=="choices" then "Generating preview" else "Generating..."
				handlers._gen3dMark(s,s.box,"running")
				if s.draft then s.failure=nil; handlers._gen3dDrawDraft(s) end
			end
			local ok,data=pcall(function()
				if a.op=="pick" then return pick(s,update) end
				if a.op=="parts" then
					local names
					if a.prompt:match("%S") then
						local result=job(s,"segmentation-suggestions",{textPrompt=a.prompt},20)
						if result.segmentation~="none" then names=result.parts end
					end
					local parts=if names and #names>0 then {type="custom",names=names} else {type="one"}
					handlers._gen3dMeshEdit(s,"Name AI Mesh Parts",{NamingParts=true,Parts=H:JSONEncode(parts)})
					return {parts=names or false}
				end
				if a.op=="choices" or a.op=="generate" and not a.index then a.images=imageIds(s,a) end
				if a.op=="choices" or a.op=="resume" and not a.generation then return choices(s,a,update) end
				if a.op=="settle" then return settle(s,a) end
				if a.op=="revert" then
					recorded("Revert AI Textured Model",function()
						for _,out in s.outputs do revert(out) end
					end)
					return {accepted=true}
				elseif a.op=="accept" then
					if s.tool=="Mesh" then insert(s) end
					return {accepted=true}
				elseif s.tool=="Scene" then
					scene(s,a,update)
					return {accepted=true}
				elseif s.tool=="Texture" then
					if not a.index then return batch(s,a) end
					handlers._gen3dMark(s,s.target,"running")
					insert(s,texture(s,a,s.target,s.references[a.index]))
					s.references=nil
				else
					preview(s,a,s.box)
				end
				return {done=true}
			end)
			s.busy=false
			if s.closed then return end
			if s.restorePending then
				s.restorePending=nil
				local saved=s.saved
				s.restore()
				if saved~=s.saved then return end
			end
			if not ok then
				if s.box then s.box.Locked=false end
				if s.tool=="Mesh" and (a.op=="generate" or a.generation) then
					handlers._gen3dMeshEdit(s,"Generate AI Mesh",{GenerationId=false})
				end
				if a.op~="accept" and a.op~="revert" and a.op~="settle" then
					for _,out in s.outputs do if out.x then out.x:Destroy() end end
					table.clear(s.outputs)
				end
				data={error=tostring(data),retry=a.op}
				if a.op=="pick" then data.picked=false end
			end
			if mesh then
				local state=if not ok then "failed" elseif data.done or data.accepted then "succeeded" else "pending"
				handlers._gen3dMark(s,s.box,state)
			elseif s.tool=="Texture" then
				if a.op=="settle" and not ok and #s.outputs>0 then data={done=true,warning=data.error} end
				if data and data.done then data.results=results(s) end
				for target,m in s.marks do
					if m.state=="running" then handlers._gen3dMark(s,target,"failed") end
				end
			end
			if data then update(s,data) end
		end)
	end
end
