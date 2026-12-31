-- Gen3d's edit DataModel. Only the open composer owns listeners and a draft.
do
	local active
	local runs={}
	local drafts,drawDraft,close
	local function flag(key)
		local ok, value = pcall(game.GetFastFlag, game, key)
		if not ok then
			pcall(game.DefineFastFlag, game, key, false)
			ok, value = pcall(game.GetFastFlag, game, key)
		end
		return ok and value
	end

	local meshSelection
	function handlers._gen3dActions(actions)
		local direct, mesh = flag("Gen3dUseActionsDirectly2"), flag("DebugGen3dMeshGen")
		handlers._gen3dSelection=mesh and meshSelection or nil
		local function add(name, label, tip, icon)
			local uri = "Gen3d/" .. name
			for _, a in actions do
				if a.uri == uri then
					if direct then a.icon = icon end
					return
				end
			end
			table.insert(actions, {uri = uri, model = "Standalone", text = label, tooltip = tip, icon = icon, shortcut = ""})
		end
		add("Toggle", "Texture", "Generate and apply texture", direct and "RibbonMeshTextureTool" or "MeshTextureTool")
		add("ToggleSceneGen", "Generate Scene", "Generate a scene from a prompt and reference images using AI.", direct and "RibbonGenerateScene" or "")
		if (mesh or not direct) and flag("RibbonEnableGenerateButton") and game:GetEngineFeature("RibbonGenerateTab") then
			add("Generate", "Generate", "Generate a 3D Object", direct and "RibbonGenerateMesh" or "Generate3D")
		end
	end

	local function update(s, data)
		if s and s.draft then
			if data.accepted or data.dismiss then close(s)
			elseif not s.busy then drawDraft(s,data) end
			return
		end
		if s and active ~= s and runs[s.id] ~= s then return end
		data.id = s and s.id
		event(H:JSONEncode({Gen3d = H:JSONEncode(data)}))
	end

	local function watch(s, signal, fn)
		table.insert(s.listeners, signal:Connect(fn))
	end

	local function disconnect(s)
		for _, c in s.listeners do c:Disconnect() end
		table.clear(s.listeners)
	end

	-- LoadingSkeleton3D.Box. The engine tracks adornments in world space.
	-- Only running jobs animate and every handle belongs to a single target.
	local function unmark(s,target)
		local m=s.marks[target]
		if not m then return end
		s.marks[target]=nil
		if m.tween then m.tween:Cancel() end
		disconnect(m)
		m.folder:Destroy()
	end

	-- Share one set of connections between the fill and its projected label.
	-- A model move can touch every part, but needs only one bounding box.
	local function trackBounds(s,target,m)
		local function xyz(v) return {v.X,v.Y,v.Z} end
		function m.axes()
			local cf,h=m.at,m.size*0.5
			return {xyz(cf.Position),xyz(cf.XVector*h.X),xyz(cf.YVector*h.Y),xyz(cf.ZVector*h.Z)}
		end
		local queued=false
		local function sample()
			queued=false
			if s.marks[target]~=m then return end
			local at,size
			if target:IsA("Model") then at,size=target:GetBoundingBox() else at,size=target.CFrame,target.Size end
			if m.fill and size~=m.size then m.fill.Size=if size.Magnitude<0.001 then Vector3.one*4 else size end
			if m.at==at and m.size==size then return end
			m.at,m.size=at,size
			if s.draft then drawDraft(s) end
			if m.slot and not s.busy then update(s,{moved=m.slot,at=m.axes()}) end
		end
		local function refresh()
			if queued then return end
			queued=true
			task.defer(sample)
		end
		local function track(p)
			if not p:IsA("BasePart") then return end
			m.listeners[p]=p.Changed:Connect(function(key)
				if key=="Size" or key=="CFrame" then refresh() end
			end)
		end
		if target:IsA("BasePart") then track(target) else
			for _,p in target:GetDescendants() do track(p) end
			watch(m,target.DescendantAdded,function(p) track(p); refresh() end)
			watch(m,target.DescendantRemoving,function(p)
				if m.listeners[p] then m.listeners[p]:Disconnect(); m.listeners[p]=nil; refresh() end
			end)
		end
		sample()
	end

	local function mark(s,target,state)
		if s.closed or not target or not target.Parent then return end
		local m=s.marks[target]
		if m and m.state==state then return end
		local callout=s.callout and (s.tool=="Mesh" or s.tool=="Texture" and s.mesh)
		if not m then
			local folder=Instance.new("Folder")
			folder.Name,folder.Archivable="LoadingSkeleton3DBox",false
			m={folder=folder,listeners={}}
			s.marks[target]=m
			watch(m,target.AncestryChanged,function()
				if not target:IsDescendantOf(workspace) then
					if s.draft then close(s); return end
					if m.slot and not s.busy then update(s,{moved=m.slot}) end
					unmark(s,target)
				end
			end)
			if not callout and s.animated then
				local fill=Instance.new("BoxHandleAdornment",folder)
				fill.Name,fill.Adornee,fill.Shading="Fill",target,Enum.AdornShading.Default
				m.fill=fill
			else
				local outline=Instance.new("SelectionBox",folder)
				outline.Name,outline.Adornee="Outline",target
				outline.LineThickness=if callout then 0.015 else 0.03
				m.outline=outline
				if not callout then
					local fill=Instance.new("Highlight",folder)
					fill.Name,fill.Adornee="Fill",target
					fill.DepthMode,fill.OutlineTransparency=Enum.HighlightDepthMode.Occluded,1
					m.highlight=fill
				end
			end
			folder.Parent=game:GetService("CoreGui")
		end
		m.state=state
		if not m.axes and (m.fill or s.tool=="Texture" and state=="succeeded") then trackBounds(s,target,m) end
		local color=s.colors[state]
		if m.outline then
			m.outline.Color3=if callout and (state=="running" or state=="pending") then s.colors.content else color
		end
		local transparency=if state=="pending" then 0.85 elseif state=="running" then 0.7 elseif state=="succeeded" then 0.75 else 0.6
		if m.highlight then
			m.highlight.FillColor,m.highlight.OutlineColor=color,color
			m.highlight.FillTransparency=transparency
		elseif m.fill then
			if m.tween then m.tween:Cancel(); m.tween=nil end
			if state=="running" then
				local shimmer=s.colors.shimmer
				m.fill.Color3,m.fill.Transparency=shimmer,0.5
				local goal={Transparency=0.4}
				if not game:GetService("GuiService").ReducedMotionEnabled then goal.Color3=shimmer:Lerp(Color3.new(1,1,1),0.2) end
				local info=TweenInfo.new(0.75,Enum.EasingStyle.Sine,Enum.EasingDirection.InOut,-1,true)
				m.tween=game:GetService("TweenService"):Create(m.fill,info,goal)
				m.tween:Play()
			else
				m.fill.Color3,m.fill.Transparency=color,transparency
			end
		end
	end
	handlers._gen3dMark=mark
	handlers._gen3dUnmark=unmark

	local function clear(s)
		disconnect(s)
		for target in s.marks do unmark(s,target) end
		if s.tool=="Scene" and s.box then s.box:Destroy() end
		s.box=nil
	end

	function handlers._gen3dWait(s, seconds)
		assert(not s.closed)
		local thread = coroutine.running()
		local wake = task.delay(seconds, task.spawn, thread)
		s.waiting[wake] = thread
		coroutine.yield()
		s.waiting[wake] = nil
		assert(not s.closed)
	end

	function close(s)
		if s.closed then return end
		if s.draft then
			update(nil,{draft=s.draft})
			drafts[s.draft]=nil
			if not next(drafts) then drafts=nil end
			s.draft=nil
		end
		s.closed = true
		if s.captures then for screen in s.captures do screen:Destroy() end end
		for wake, thread in s.waiting do
			task.cancel(wake)
			task.defer(thread)
		end
		if s.bound then
			pcall(function() plugin:GetPluginComponent("AssistantBridge"):StopCodeAsync(s.bound) end)
		end
		for _,out in s.outputs do if out.x then out.x:Destroy() end end
		clear(s)
	end

	-- Project on selection/viewport changes for GenerationPopover, or on an
	-- actual click for FloatingPopover. No per-frame corner cache or heartbeat.
	local function project(s,click)
		local cam=workspace.CurrentCamera
		if not cam or cam.ViewportSize.X==0 or cam.ViewportSize.Y==0 then return end
		local left,top,right,bottom=math.huge,math.huge,-math.huge,-math.huge
		local front=false
		local function include(world)
			local pos=cam:WorldToViewportPoint(world)
			front=front or pos.Z>0
			left,top=math.min(left,pos.X),math.min(top,pos.Y)
			right,bottom=math.max(right,pos.X),math.max(bottom,pos.Y)
		end
		local selection=if click then game:GetService("Selection"):Get() else s.targets
		for _,x in selection do
			local frame,size
			if x:IsA("Model") then frame,size=x:GetBoundingBox()
			elseif x:IsA("BasePart") then frame,size=x.CFrame,x.Size
			elseif x:IsA("PVInstance") then include(x:GetPivot().Position) end
			if size then
				local half=size/2
				for i=-1,1,2 do
					for j=-1,1,2 do
						for k=-1,1,2 do include(frame*Vector3.new(i*half.X,j*half.Y,k*half.Z)) end
					end
				end
			end
		end
		if click then
			local x,y=handlers._point(click.x,click.y,1,1)
			if not front or x<left-24 or x>right+24 or y<top-24 or y>bottom+24 then update(s,{dismiss=true}) end
		elseif left~=math.huge then
			update(s,{anchor={handlers._share(Vector2.new((left+right)/2,top+(bottom-top)*0.9))}})
		elseif not s.anchored or not s.keepPopup then
			update(s,{anchor={0.5,0.5}})
		end
		s.anchored=true
	end

	local function classify(s)
		local items = game:GetService("Selection"):Get()
		local kind = if #items == 0 then "none" elseif #items == 1 then "single" else "multi"
		for _, item in items do
			if item:IsA("MeshPart") then continue end
			if item:IsA("Model") then
				local class = if s.replaceParts then "BasePart" else "MeshPart"
				if #items == 1 and item:FindFirstChildWhichIsA(class, true) then continue end
				local n = 0
				for _, part in item:GetDescendants() do
					if part:IsA("MeshPart") then n += 1 end
				end
				if n == 1 or (n > 1 and s.multiMesh) or s.replaceParts and item:FindFirstChildWhichIsA(class, true) then continue end
			end
			kind = "invalid"
			break
		end
		s.targets = items
		if not s.mesh then project(s) end
		update(s, {selection = kind, count = #items, name = items[1] and items[1].Name})
	end

	-- PlacementOps.computeTerrainGroundLocation and computeInsertLocation.
	local function dropPoint(scene)
		local camera = workspace.CurrentCamera
		if not camera then return Vector3.zero end
		local origin, look = camera.CFrame.Position, camera.CFrame.LookVector
		local params = RaycastParams.new()
		params.IgnoreWater = true
		local cap = scene and flag("Gen3dPlacementGroundDistanceCap")
		local range = if scene and not cap then 15000 else 2048
		if scene then
			params.FilterDescendantsInstances = {workspace.Terrain}
			params.FilterType = Enum.RaycastFilterType.Include
		end
		local hit = workspace:Raycast(origin, look * range, params)
		if hit then return hit.Position end
		if math.abs(look.Y) >= 1e-5 then
			local t = -origin.Y / look.Y
			if t >= 0 and (if scene then t <= range else t < 512) then return origin + look * t end
		end
		local p = origin + look * (if cap then 2048 else 512)
		if not scene then return p end
		hit = workspace:Raycast(Vector3.new(p.X, math.max(0,p.Y), p.Z), Vector3.new(0,-15000,0), params)
		return if hit then hit.Position else Vector3.new(p.X,0,p.Z)
	end

	local function bounds(s)
		local b = s.box
		local size, pos = b.Size, if s.bottom then b:GetPivot().Position else b.Position
		update(s,{bounds = {size.X,size.Y,size.Z,pos.X,pos.Y,pos.Z}})
	end

	-- PlacementOps.computeClearCFrame tries the preferred drop first, then
	-- ten pairs of sites along the camera's horizontal right vector.
	local function clearDrop(pos,size)
		local avoid=game:GetService("CollectionService"):GetTagged("RBXGen3dMeshBox")
		local overlap=OverlapParams.new()
		overlap.RespectCanCollide,overlap.MaxParts=true,1
		overlap.FilterDescendantsInstances=avoid
		local function clearAt(p)
			for _,box in avoid do
				if not box:IsA("BasePart") or not box:IsDescendantOf(workspace) then continue end
				local ext=size/2+handlers._gen3dHalfSize(box)
				local d=(p-box.Position):Abs()
				if d.X<ext.X and d.Y<ext.Y and d.Z<ext.Z then return false end
			end
			return #workspace:GetPartBoundsInBox(CFrame.new(p),size*0.75,overlap)==0
		end
		if clearAt(pos) then return pos end
		local camera=workspace.CurrentCamera
		local right=if camera then camera.CFrame.RightVector else Vector3.xAxis
		local dir=Vector3.new(right.X,0,right.Z)
		dir=if dir.Magnitude>1e-5 then dir.Unit else Vector3.xAxis
		local step=dir*(dir:Abs():Dot(size)+2)
		local ray=RaycastParams.new()
		ray.IgnoreWater,ray.FilterDescendantsInstances=true,avoid
		local rise=Vector3.yAxis*(size.Y/2)
		for i=1,10 do
			for sign=1,-1,-2 do
				local p=pos+step*(i*sign)
				local hit=workspace:Raycast(p+rise,-4*rise,ray)
				if hit then p=hit.Position+rise end
				if clearAt(p) then return p end
			end
		end
		return pos
	end

	local function parentBox(b,parent)
		local label=if parent then "Insert AI Generation Box" else "Remove AI Generation Box"
		local id=History:TryBeginRecording(label,label)
		b.Parent=parent
		if id then History:FinishRecording(id,Enum.FinishRecordingOperation.Commit) end
	end

	function handlers._gen3dDiscard(s)
		if s.box and s.box.Parent then parentBox(s.box,nil) end
	end

	local function spawnBox(s)
		local scene = s.tool == "Scene"
		local b = Instance.new("Part")
		s.box = b
		b.Name = if scene then "Gen3dSceneBox" else "Gen3dMeshBox"
		b.Anchored, b.CanCollide, b.CanTouch, b.CanQuery = true, false, false, false
		b.Transparency, b.Archivable = 1, not scene
		b.Size = if scene then Vector3.new(2048,32,2048) else Vector3.new(6,3,6)
		b.Position = dropPoint(scene) + Vector3.yAxis * (b.Size.Y / 2)
		if s.bottom then b.PivotOffset = CFrame.new(0,-b.Size.Y/2,0) end
		if scene then
			b:AddTag("Gen3dSceneGenBox")
			b.Parent=workspace
		else
			b.Position=clearDrop(b.Position,b.Size)
			b:SetAttribute("RBX_Gen3dBoxSessionId",H:GenerateGUID(false))
			for key,v in s.saved do b:SetAttribute("RBX_Gen3dMesh"..key,v) end
			b:AddTag("RBXGen3dMeshBox")
			parentBox(b,workspace)
			local cam=workspace.CurrentCamera
			if cam and not select(2,cam:WorldToViewportPoint(b.Position)) then cam:ZoomToExtents(b.CFrame,b.Size) end
		end
		return b
	end

	local function editBox(s)
		local b=s.box or spawnBox(s)
		mark(s,b,"pending")
		if s.tool=="Scene" and workspace.CurrentCamera then
			workspace.CurrentCamera:ZoomToExtents(b.CFrame,b.Size)
		end
		b.Locked=false
		game:GetService("Selection"):Set({b})
		pcall(function()
			if plugin:GetSelectedRibbonTool() ~= Enum.RibbonTool.Scale then
				plugin:SelectRibbonTool(Enum.RibbonTool.Scale, UDim2.new())
			end
		end)
		if s.tool=="Scene" then
			for _, prop in {"Size","CFrame"} do
				watch(s,b:GetPropertyChangedSignal(prop),function()
					if s.box == b and not s.changing then bounds(s) end
				end)
			end
			bounds(s)
		end
		watch(s,b.Destroying,function()
			if s.box == b then s.box=nil; update(s,if s.tool=="Mesh" then {dismiss=true} else {lost=true}) end
		end)
	end

	local meshKeys={"Prompt","Output","Parts","MaxTriangles","ReferenceIds","SelectedReference","NamingParts","GenerationId"}
	local function readMesh(b)
		local fields={}
		for _,key in meshKeys do fields[key]=b:GetAttribute("RBX_Gen3dMesh"..key) end
		return fields
	end

	function handlers._gen3dMeshEdit(s,label,changes)
		if s.closed or not s.box or s.restorePending then return end
		local b=s.box
		local changed=false
		for _,key in meshKeys do
			if changes[key]~=nil and (changes[key] or nil)~=s.saved[key] then changed=true; break end
		end
		if not changed then return end
		local _,previous=History:GetCanUndo()
		local append=label==s.label and previous==s.stepId
		if not append then s.stepId=H:GenerateGUID(false) end
		s.label=label
		local recording=History:TryBeginRecording(s.stepId,label)
		b:SetAttribute("RBX_Gen3dStep",s.stepId)
		for _,key in meshKeys do
			if changes[key]~=nil then
				s.saved[key]=changes[key] or nil
				b:SetAttribute("RBX_Gen3dMesh"..key,s.saved[key])
			end
		end
		if recording then
			local finish=Enum.FinishRecordingOperation
			History:FinishRecording(recording,if append then finish.Append else finish.Commit)
		end
	end

	local function selectedBox(selected)
		if #selected~=1 then return end
		local part=selected[1]
		while part and part~=workspace do
			if part:IsA("BasePart") and part:HasTag("RBXGen3dMeshBox") and part:IsDescendantOf(workspace)
				and type(part:GetAttribute("RBX_Gen3dBoxSessionId"))=="string" then return part end
			part=part.Parent
		end
	end

	-- Focus may come from the box itself or any selected descendant.
	function meshSelection()
		local s=active
		if s and (s.tool~="Mesh" or s.busy) or not Run:IsEdit() then return end
		local selected=game:GetService("Selection"):Get()
		if s and s.box then
			for _,item in selected do
				if item==s.box or item:IsDescendantOf(s.box) then return end
			end
		end
		local part=selectedBox(selected)
		if part then
			update(nil,{focusMesh=part:GetAttribute("RBX_Gen3dBoxSessionId")})
		elseif s then update(s,{dismiss=true}) end
	end

	-- Collapsed boxes keep the materialized instance and its actions, never
	-- editor buffers or downloaded images. Unfinished references resume by ID.
	function drawDraft(s,data)
		local m=s.marks[s.box]
		if not m or not m.axes then return end
		if not s.busy then s.images,s.references,s.referenceIds=nil,nil,nil end
		if data then s.failure=data.error and (if data.retry=="accept" then "Publishing failed" else "Generation failed") end
		local finished=not s.busy and #s.outputs>0
		local message=s.failure or (if s.busy and s.progress then s.progress
			elseif finished then "Finished"
			elseif s.saved.NamingParts then "Select part names"
			elseif s.saved.ReferenceIds then "Select preview"
			else "Generate mesh")
		update(nil,{draft=s.draft,at=m.axes(),message=message,callout=s.callout,tips=s.tips,
			finished=finished,failed=s.failure~=nil})
	end

	handlers._gen3dDrawDraft=drawDraft
	local function collapse(s)
		if s.tool~="Mesh" or not s.box or not s.box:IsDescendantOf(workspace) then close(s); return end
		local m=s.marks[s.box]
		if not m then close(s); return end
		if not m.axes then trackBounds(s,s.box,m) end
		s.draft=s.box:GetAttribute("RBX_Gen3dBoxSessionId")
		drafts=drafts or {}
		drafts[s.draft]=s
		drawDraft(s)
	end

	local function openMesh(s,triangles)
		local part=selectedBox(game:GetService("Selection"):Get())
		if drafts and drafts[s.focus] then part=drafts[s.focus].box end
		if s.focus and (not part or part:GetAttribute("RBX_Gen3dBoxSessionId")~=s.focus) then
			update(s,{dismiss=true})
			return
		end
		if part then
			s.box=part
			s.saved=readMesh(part)
			local old=drafts and drafts[part:GetAttribute("RBX_Gen3dBoxSessionId")]
			if old then
				s.outputs,old.outputs=old.outputs,{}
				close(old)
			end
			s.saved.Finished=#s.outputs>0
			update(s,{saved=s.saved})
		else
			s.saved={Prompt="",Output="meshAndTexture",MaxTriangles=triangles,Parts='{"type":"auto"}'}
			spawnBox(s)
		end
		editBox(s)
		if #s.outputs>0 then mark(s,s.box,"succeeded") end
		local function restore()
			if not s.box or s.closed then return end
			local saved=readMesh(s.box)
			for _,key in meshKeys do
				if s.saved[key]~=saved[key] then
					if s.busy then s.restorePending=true; return end
					s.saved,s.label=saved,nil
					for _,out in s.outputs do out.x:Destroy() end
					table.clear(s.outputs)
					update(s,{saved=saved})
					return
				end
			end
		end
		s.restore=restore
		watch(s,History.OnUndo,restore)
		watch(s,History.OnRedo,restore)
	end

	local function open(s)
		s.waiting, s.outputs = {}, {}
		s.marks={}
		for key,rgb in s.colors do s.colors[key]=Color3.new(rgb[1],rgb[2],rgb[3]) end
		s.animated=flag("LoadingSkeleton3DAnimatedFill")
		s.callout=flag("LoadingSkeleton3DStatusCallout")
		s.images = {}
		s.canUpload = flag("Gen3dImageAndSceneGenImageAssetUpload")
		s.previewUpload = flag("Gen3dTexturePreviewImageAssetUpload")
		if s.tool ~= "Scene" then
			local ok,model=pcall(game.GetFastString,game,"Assistant"..s.tool.."GenImageGenModelOverride")
			s.imageModel=if ok then model else "gemini"
		end
		s.asyncUpload = flag("TextureGenAsyncAssetUpload")
		s.flow = flag("Gen3dAssetPublishModelFlow")
		s.replace = flag("TextureGenStudioReplaceInPlace")
		s.rotate = flag("Gen3dRotateMeshServerSide") or nil
		s.listeners = {}
		active = s
		s.bottom = s.tool == "Scene" and flag("Gen3dSceneBoundsBottomPivot")
		s.complex = flag("Gen3dTextureGenReapplyComplexModels")
		s.replaceParts = s.complex and flag("Gen3dMeshReapplyReplaceNonMeshParts")
		s.multiMesh = flag("Gen3dTextureGenMultiMeshExport")
		local ok, triangles = pcall(game.GetFastInt,game,"AssistantMeshGenMaxTrianglesDefault")
		s.mesh=flag("DebugGen3dMeshGen")
		local options={quality=flag("AssistantGenerateSceneQuality"),mesh=s.mesh,tips=flag("LoadingSkeleton3DActionTooltips"),
			triangles=if ok then triangles else 10000,uv=flag("Gen3dTextureGenKeepExistingUv"),
			persist=flag("Gen3dTextureGenPersistPreferences"),draggable=flag("TextureGenDraggablePopover")}
		s.tips=options.tips
		update(s,options)
		if s.tool == "Texture" then
			s.atOrigin=flag("Gen3dExportMeshAtOrigin")
			s.originFix=flag("Gen3dExportOriginBasePartCFrameFix")
			s.stripFaces=flag("Gen3dStripFaceInstancesFromExport")
			s.checkExport=flag("Gen3dExportPermissionCheck")
			s.previewAsset=flag("Gen3dTextureGenPreviewAssetIdUpload")
			s.batched=flag("Gen3dTextureGenBatchedPreview")
			s.indexed=flag("Gen3dTexturePreviewReferences")
			if flag("TextureGenTexturePromptTemplateEnabled") then
				local ok,value=pcall(game.GetFastString,game,"TextureGenTexturePromptTemplate")
				if ok and value~="" then s.textureTemplate=value end
			end
			s.skipAuto=flag("Gen3dTextureGenSkipCameraFitForAutoView")
			if not s.batched then
				s.captures={}
				s.aligned=flag("Gen3dSeedImageViewportAlignedCapture")
				s.localView=flag("Gen3dSeedImageCaptureRespectsTransform")
			end
			if flag("TextureGenImageGenPromptTemplateEnabled") then
				local ok,value=pcall(game.GetFastString,game,"TextureGenImageGenPromptTemplate")
				if ok and value:find("{user prompt}",1,true) then s.template=value end
			end
			s.uploadAsset=flag("Gen3dTextureGenAssetIdUpload")
			s.reapply=flag("Gen3dTextureGenReapplyMeshInPlace")
			s.fixRotation=flag("Gen3dTextureGenReapplyImportRotationFix")
			s.flipPart=s.fixRotation and flag("Gen3dTextureGenFlipReappliedPart")
			s.flip=CFrame.Angles(0,math.pi,0)
			s.flipFast=flag("Gen3dCompensateImportRotationRbxTexture1")
			s.flipQuality=flag("Gen3dCompensateImportRotationRbxTexture2")
			s.cachePlan=flag("Gen3dTextureGenReapplyCachedAssetId")
			s.derotate=flag("Gen3dTextureGenDerotatePreviewExport")
			s.passCamera=flag("Gen3dTexturePassthroughExtrinsic")
			s.matchPreview=s.complex or flag("Gen3dTextureGenPlanMatchesPreviewSource")
			s.allowRotated=flag("Gen3dTextureGenPartialReapply")
			s.descend=s.complex or flag("Gen3dFlattenExporterWrappers")
			s.tolerate=flag("Gen3dTextureGenTolerateExtraMeshParts")
			s.sources={}
			s.canvas=flag("Gen3dTextureCameraBackendCanvas")
			if not s.mesh then
				s.keepPopup=flag("Gen3dTextureGenKeepPopupOnInvalidSelection")
				if workspace.CurrentCamera then
					watch(s,workspace.CurrentCamera:GetPropertyChangedSignal("ViewportSize"),function() project(s) end)
				end
			end
			classify(s)
			watch(s,game:GetService("Selection").SelectionChanged,function() classify(s) end)
		elseif s.tool == "Mesh" then
			openMesh(s,options.triangles)
		end
	end

	local function abort(s)
		if runs[s.id]~=s then return end
		update(s,{scene="cancelled"})
		runs[s.id]=nil
		close(s)
	end

	local function generateScene(s,a)
		local n=0
		for _,run in runs do if not run.failed then n+=1 end end
		if n>=3 or not s.box or not s.box.Parent then
			update(s,{error=if n>=3 then "The scene-generation request is invalid." else "The scene bounds box is no longer available."})
			return
		end
		disconnect(s)
		runs[s.id]=s
		s.requestId=H:GenerateGUID(false)
		active=nil
		local b=s.box
		b.Locked=true
		game:GetService("Selection"):Set({})
		mark(s,b,"running")
		watch(s,b.Destroying,function() s.box=nil; abort(s) end)
		local pos=b.Position
		update(s,{scene="started",center={pos.X,pos.Y,pos.Z}})
		handlers._gen3dRun(s,a,function(_,data)
			if runs[s.id]~=s then return end
			if data.accepted then
				mark(s,b,"succeeded")
				task.delay(1.5,unmark,s,b)
				update(s,{scene="done"})
				runs[s.id]=nil
				disconnect(s)
				task.delay(3,function() b:Destroy() end)
			elseif data.error then
				s.failed=true
				b.Locked=false
				mark(s,b,"failed")
				update(s,{scene="failed",error=data.error})
			else update(s,data) end
		end)
	end

	serve("gen3d",function(request,a)
		if a.op == "open" and Run:IsEdit() then
			if active then close(active) end
			open(a)
		elseif a.op=="stop" then
			if active then close(active); active=nil end
			for _,s in runs do abort(s) end
			if drafts then for _,s in drafts do close(s) end end
		elseif a.draft and drafts and drafts[a.draft] then
			local s=drafts[a.draft]
			if not s.busy and #s.outputs>0 then
				if a.op=="accept" then
					handlers._gen3dRun(s,a,update)
				elseif a.op=="revert" then
					handlers._gen3dMeshEdit(s,"Undo AI Mesh",{GenerationId=false})
					for _,out in s.outputs do out.x:Destroy() end
					table.clear(s.outputs)
					mark(s,s.box,"pending")
					drawDraft(s,{})
				end
			end
		elseif runs[a.id] then
			local s=runs[a.id]
			if a.op=="abort" or a.op=="close" then abort(s)
			elseif a.op=="retry" and s.failed then
				if active then close(active) end
				disconnect(s)
				active,s.failed,runs[s.id]=s,nil,nil
				update(s,{scene="restore"})
				editBox(s)
			end
		elseif active and a.id == active.id then
			local s = active
			if a.op == "close" then
				active=nil
				collapse(s)
			elseif s.tool=="Mesh" and a.op=="discard" then
				handlers._gen3dDiscard(s)
			elseif s.tool=="Mesh" and (a.op=="undoMesh" or a.op=="cancelMesh") then
				handlers._gen3dMeshEdit(s,if a.op=="undoMesh" then "Undo AI Mesh" else "Cancel AI Mesh Generation",{GenerationId=false})
				active=nil
				if s.busy then close(s) else
					for _,out in s.outputs do out.x:Destroy() end
					table.clear(s.outputs)
					mark(s,s.box,"pending")
					collapse(s)
				end
			elseif a.op=="outside" and s.mesh and s.tool~="Mesh" then
				project(s,a)
			elseif a.op == "remove" and not s.busy then
				table.remove(s.images,a.index)
			elseif a.op=="generate" and s.tool=="Scene" and not s.busy then
				generateScene(s,a)
			elseif a.op=="edit" and s.tool=="Mesh" and not s.busy then
				handlers._gen3dMeshEdit(s,a.label,a.attrs)
			elseif a.op=="resume" and s.tool=="Mesh" then
				handlers._gen3dRun(s,a,update)
			elseif (a.op=="settle" and s.tool=="Texture") or a.op == "generate" or a.op == "accept" or a.op == "revert" or a.op == "pick" or a.op == "choices" or a.op == "parts" then
				handlers._gen3dRun(s,a,update)
			elseif a.op == "bounds" and s.tool == "Scene" then
				clear(s)
				if a.show then editBox(s) end
			elseif a.op == "axis" and s.box then
				local b, i, v = s.box, a.axis, a.value
				if math.abs(v) < math.huge and (i > 3 or (v >= 1 and v <= 2048)) then
					local pivot = b:GetPivot()
					local old = if i <= 3 then b.Size elseif s.bottom then pivot.Position else b.Position
					local nextValue = Vector3.new(if i%3==1 then v else old.X, if i%3==2 then v else old.Y, if i%3==0 then v else old.Z)
					s.changing = true
					if i <= 3 then
						b.Size = nextValue
						if s.bottom then b.PivotOffset = CFrame.new(0,-b.Size.Y/2,0); b:PivotTo(pivot) end
					elseif s.bottom then b:PivotTo(CFrame.new(nextValue)*pivot.Rotation)
					else b.Position = nextValue end
					s.changing = false
					bounds(s)
				end
			end
		end
		reply(request, "Committed")
	end)
end
