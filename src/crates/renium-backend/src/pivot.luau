-- getDefaultModelPivot operates in the document so descendant rotations, extents
-- and the oriented bounds never have to cross IPC.
do
	function handlers._pivotStatus(obj)
		if not obj then return "NoSelection" end
		if not obj:IsA("PVInstance") or obj==workspace or obj==workspace.Terrain then return "InvalidTarget" end
		if obj:IsA("ProceduralModel") and select(2,pcall(game.GetFastFlag,game,"DraggerEditProcModels2"))==true then return "ProceduralModel" end
	end

	local overlay
	function handlers._pivotColor()
		local selection=game:GetService("Selection")
		local active=selection.ShowActiveInstanceHighlight and selection.ActiveInstance~=nil
		return settings().Studio[if active then "Active Color" else "Select Color"]
	end

	function handlers._pivotTouch(owner,pos,result)
		if not overlay or not result.snap then return result end
		local probe=Instance.new("Part")
		probe.Size,probe.Position=Vector3.new(0.01,0.01,0.01),pos
		probe.Archivable,probe.Parent=false,workspace.Terrain
		local parts=probe:GetTouchingParts()
		probe:Destroy()
		local target=overlay.contact or owner
		for _,p in parts do
			if p==target or p:IsDescendantOf(target) then return result end
		end
		for _,p in parts do
			if p==owner or p:IsDescendantOf(owner) then
				result.own=true
				overlay.contact=owner
				return result
			end
		end
		for _,p in parts do
			if p.Locked then continue end
			local size=p.Size
			result.bounds={{p.CFrame:GetComponents()},{size.X,size.Y,size.Z}}
			overlay.contact=p
			break
		end
		return result
	end

	local function selectionChanged()
		local list=game:GetService("Selection"):Get()
		local status=if #list>1 then "MultipleSelection" else handlers._pivotStatus(list[1])
		if overlay.status==status then return end
		if overlay.toast then
			game:GetService("ToastNotificationService"):HideNotification(overlay.toast)
			overlay.toast=nil
		end
		overlay.status=status
		game:GetService("DraggerService").ShowPivotIndicator=status==nil
		if status and overlay.gui then overlay.gui.Enabled=false end
		if status and status~="NoSelection" then
			local text=if status=="InvalidTarget" then "Object does not have a pivot"
				elseif status=="MultipleSelection" then "Multiple objects selected" else "ProceduralModel pivots are not editable"
			game:GetService("ToastNotificationService"):ShowNotification(text,status)
			overlay.toast=status
		end
	end

	-- Sphere sides snap the angle itself. Poles and cylinder caps still accept
	-- planar snapping. Cylinder walls keep the axial grid but no soft snaps.
	function handlers._curvedSurface(part,hit,grid)
		local cf,size=part.CFrame,part.Size
		local p=cf:PointToObjectSpace(hit.Position)
		local ball=part.Shape==Enum.PartType.Ball
		local origin=api.curvedPoint(ball,p,size,grid)
		local n,t,face,at
		if ball then
			n=origin.Unit
			t=n:Cross(if math.abs(n.Y)>0.99 then Vector3.xAxis else Vector3.yAxis).Unit
			face=Vector3.zero
			at=if origin.X==0 and origin.Z==0 then hit.Position else cf:PointToWorldSpace(origin)
		elseif math.abs(math.abs(p.X)-size.X*0.5)<0.001 then
			local r=math.min(size.Y,size.Z)*0.5
			n,t=cf:VectorToObjectSpace(hit.Normal),Vector3.yAxis*math.sign(p.X)
			face,at=Vector3.new(r,0,r),hit.Position
		else
			n,t=Vector3.new(0,origin.Y,origin.Z).Unit,Vector3.xAxis
			face,at=Vector3.new(0,0,size.X),hit.Position
		end
		return cf*CFrame.fromMatrix(origin,n:Cross(t),n),face,at
	end

	local function curved(part,hit,grid,wires,majorOnly,m)
		local cf,size=part.CFrame,part.Size
		local p=cf:PointToObjectSpace(hit.Position)
		local ball=part.Shape==Enum.PartType.Ball
		local r=math.min(if ball then size.X else math.huge,size.Y,size.Z)*0.5
		local function snap(x)
			return if grid>0 then math.floor(x/grid+0.5)*grid else x
		end
		local x,y,z=Vector3.xAxis,Vector3.yAxis,Vector3.zAxis
		local function ring(i,origin,u,v,radius)
			local path=table.create(28)
			for side=1,4 do
				for t=-3,3 do table.insert(path,origin+(u*3+v*t).Unit*radius) end
				u,v=v,-u
			end
			wires[i]:AddPath(path,true)
		end
		for i=1,2 do
			local wire=wires[i]
			wire:Clear()
			wire.CFrame=cf
			wire.Transparency=0
			wire.Color3=if i==1 then settings().Studio.DraggerPassiveColor else settings().Studio.DraggerActiveColor
		end
		if ball then
			ring(1,Vector3.zero,x,y,r)
			ring(1,Vector3.zero,y,z,r)
			ring(1,Vector3.zero,z,x,r)
		else
			for i=-1,1 do ring(1,x*(i*size.X*0.5),y,z,r) end
			for _,axis in {y,z,-y,-z} do wires[1]:AddLine(axis*r-x*size.X*0.5,axis*r+x*size.X*0.5) end
		end
		if majorOnly then return end
		local origin=cf:PointToObjectSpace(m.Position)
		if ball then
			local radial=Vector3.new(origin.X,0,origin.Z)
			if math.abs(m.UpVector:Dot(cf.YVector))<=0.99 then
				ring(2,y*origin.Y,x,z,radial.Magnitude)
				ring(2,Vector3.zero,y,radial.Unit,r)
				return m
			end
		elseif math.abs(math.abs(p.X)-size.X*0.5)>=0.001 then
			ring(2,x*(origin.X+snap(p.X-origin.X)),y,z,r)
		end
		local at=m:PointToObjectSpace(hit.Position)
		return m*CFrame.new(snap(at.X),0,snap(at.Z))
	end

	function handlers._clearGuides(drag)
		local state=drag or overlay
		for _,key in if state then {"guides","held"} else {} do
			for _,item in state[key] or {} do item:Destroy() end
			state[key]=nil
		end
	end

	local function adornment(class,onTop)
		local item=Instance.new(class)
		item.Archivable,item.Adornee,item.ZIndex,item.AlwaysOnTop=false,workspace.Terrain,0,onTop
		item.Parent=game:GetService("CoreGui")
		return item
	end

	-- HoverSnapDisplay: the grid on the face under the pointer, from its nearest corner, the major
	-- lines of a ball or cylinder, and the point a drag would hold. Without `hit` they go.
	local hover={}
	function handlers._hoverGuide(hit)
		local studio,dragger=settings().Studio,game:GetService("DraggerService")
		local part=hit and studio["Show Hover Over"] and studio.DraggerShowHoverRuler and hit.Instance
		local shape=part and part:IsA("Part") and part.Shape
		local special=shape==Enum.PartType.Ball or shape==Enum.PartType.Cylinder
		local grid=if dragger.LinearSnapEnabled then dragger.LinearSnapIncrement else 0
		if not part or not part:IsA("PVInstance") or grid<=0 and not special then
			if hover.guides then
				handlers._clearGuides(hover)
				hover.at=nil
				event('"SceneChanged"')
			end
			return
		end
		local m,at,x,z=nil,part.CFrame,0,0
		if grid>0 then
			m=handlers._surface(hit,grid)
			local p=m:PointToObjectSpace(hit.Position)
			x,z=math.floor(p.X/grid+0.5)*grid,math.floor(p.Z/grid+0.5)*grid
			at=m*CFrame.new(x,0,z)
		end
		local radius=0.15*handlers._handleScale(at.Position)
		if hover.part==part and hover.m==m and hover.at==at and hover.radius==radius then return end
		hover.part,hover.m,hover.at,hover.radius=part,m,at,radius
		local items=hover.guides
		if not items then
			items={adornment("WireframeHandleAdornment",false),adornment("WireframeHandleAdornment",true),
				adornment("WireframeHandleAdornment",false),adornment("SphereHandleAdornment",true)}
			items[4].AdornCullingMode=Enum.AdornCullingMode.Never
			hover.guides=items
		end
		if special then curved(part,hit,0,{items[3],items[2]},true) else items[3]:Clear() end
		local color=studio.DraggerPassiveColor
		for i=1,2 do
			local wire=items[i]
			wire:Clear()
			wire.CFrame,wire.Color3,wire.Transparency=at*CFrame.new(-x,0,-z),color,if i==1 then 0.4 else 0.85
		end
		local ball=items[4]
		ball.Visible,ball.CFrame,ball.Radius,ball.Color3=grid>0,at,radius,color
		if grid>0 then api.snapRuler(items[1],items[2],grid,studio.DraggerMajorGridIncrement,x,z,nil,nil) end
		event('"SceneChanged"')
	end

	-- FreeformDragger._renderSnapRelation: the dragged point, `at`, and its way to the surface.
	function handlers._draggedPoint(state,at,m)
		local items=state.held
		if not items then
			if not at then return end
			items={adornment("SphereHandleAdornment",true),adornment("BoxHandleAdornment",true)}
			for _,item in items do item.AdornCullingMode=Enum.AdornCullingMode.Never end
			state.held=items
		end
		for _,item in items do item.Visible,item.Color3=at~=nil,settings().Studio.DraggerActiveColor end
		if not at then return end
		local scale,n=handlers._handleScale(at.Position),m.YVector
		local off=(at.Position-m.Position):Dot(n)
		items[1].Radius,items[1].CFrame=0.15*scale,at
		items[2].Size=Vector3.new(0.05*scale,off,0.05*scale)
		items[2].CFrame=CFrame.fromMatrix(at.Position-n*off*0.5,n:Cross(m.ZVector).Unit,n)
	end

	-- TargetGridView and TargetSoftSnapView share two depth passes throughout the drag.
	function handlers._snapGuide(drag,m,loc,face,step,hit,a,b,c,d)
		local state=drag or overlay
		if not state then return end
		local part=hit and hit.Instance
		local shape=part and part:IsA("Part") and part.Shape
		local special=shape==Enum.PartType.Ball or shape==Enum.PartType.Cylinder
		if not a and step<=0 and not special then return handlers._clearGuides(drag) end
		local wires=state.guides
		if not wires then
			wires={}
			for i=1,2 do wires[i]=adornment("WireframeHandleAdornment",i==2) end
			state.guides=wires
		end
		for i=3,4 do if wires[i] then wires[i].Visible=false end end
		if special then
			local box=game:GetService("DraggerService").UseBoundingBoxes
			if not box or (not a and step<=0) then return curved(part,hit,step,wires,box,m) end
		end
		local color=settings().Studio.DraggerActiveColor
		for i=1,2 do
			local wire=wires[i]
			wire:Clear()
			wire.CFrame=if a then CFrame.identity else m
			wire.Transparency=if i==1 then 0 elseif a then 0.6 else 0.5
			wire.Color3=color
		end
		if a then
			for i=3,4 do
				if type(b)=="number" then
					local box=wires[i]
					if not box then
						box=adornment("BoxHandleAdornment",true)
						wires[i]=box
					end
					box.CFrame,box.Size,box.Color3,box.Visible=CFrame.new(a),Vector3.one*b,color,true
				else
					wires[1]:AddLine(a,b)
					wires[2]:AddLine(a,b)
				end
				if not c then break end
				a,b=c,d
			end
			return
		end
		if state.fullCross==nil then
			state.fullCross=select(2,pcall(game.DefineFastFlag,game,"DraggerShowFullCross",false))==true
		end
		local extra=shape and state.fullCross and face or nil
		api.snapRuler(wires[1],wires[2],step,settings().Studio.DraggerMajorGridIncrement or 5,
			loc.X,loc.Z,extra and extra.X,extra and extra.Z)
	end

	function handlers._pivotOverlay(list)
		local n=#list%22
		if n~=1 or list[#list]~=1 then
			handlers._pivotFrame=nil
			handlers._clearGuides()
		end
		if n==0 then
			if overlay then
				if overlay.gui then overlay.gui:Destroy() end
				if overlay.toast then game:GetService("ToastNotificationService"):HideNotification(overlay.toast) end
				game:GetService("DraggerService").ShowPivotIndicator=overlay.old
				overlay,handlers._pivotSelection=nil,nil
			end
			return
		end
		if not overlay then
			overlay={old=game:GetService("DraggerService").ShowPivotIndicator,status=false}
			handlers._pivotSelection=selectionChanged
			selectionChanged()
		end
		if n==1 or overlay.status then
			if overlay.gui then overlay.gui.Enabled=false end
			return
		end
		if not overlay.gui then
			local gui,ring=Instance.new("ScreenGui"),Instance.new("ImageLabel")
			gui.Name,gui.Archivable="PivotHoverHighlight",false
			ring.Name,ring.BackgroundTransparency="PivotHoverImage",1
			ring.Size,ring.AnchorPoint=UDim2.fromOffset(32,32),Vector2.new(0.5,0.5)
			ring.Parent,gui.Parent=gui,game:GetService("CoreGui")
			overlay.gui,overlay.ring=gui,ring
		end
		local ring=overlay.ring
		local hover=list[#list]==1
		overlay.contact=nil
		ring.Image=if hover then "rbxasset://Textures/PivotEditor/HoveredPivot.png" else "rbxasset://Textures/PivotEditor/SelectedPivot.png"
		ring.ImageColor3=if hover then handlers._pivotColor() else Color3.new(1,1,1)
		ring.Position=UDim2.fromOffset(list[#list-2],list[#list-1])
		overlay.gui.Enabled=true
	end

	local function bucket(list,r)
		local axis,angle=r:ToAxisAngle()
		for _,b in list do
			if math.abs(angle-b.angle)<0.001 and axis:FuzzyEq(b.axis,0.001) then return b end
		end
		local b={axis=axis,angle=angle,rotation=r,count=0,size=0}
		table.insert(list,b)
		return b
	end

	function handlers._clearModelPivot(model)
		if handlers._pivotStatus(model) then return end
		local part=model.PrimaryPart
		if part then
			if part.PivotOffset~=CFrame.identity then
				part.PivotOffset=CFrame.identity
				model.WorldPivot=model:GetPivot()
			end
			return
		end
		local groups={}
		for _,child in model:GetDescendants() do
			if not child:IsA("PVInstance") then continue end
			local r=child:GetPivot().Rotation
			local b=bucket(groups,handlers._primaryRotation(r):Inverse()*r)
			b.count+=1
			if child:IsA("BasePart") then
				local s=child.ExtentsSize
				b.size+=math.max(s.X,s.Y,s.Z)
			end
			b.rotations=b.rotations or {}
			local exact=bucket(b.rotations,r)
			exact.count+=1
		end
		local common,largest
		for _,b in groups do
			if not common or b.count>common.count then common=b end
			if b.size>(if largest then largest.size else 0) then largest=b end
		end
		if not largest then return end
		local group=if common.size<largest.size or common.count==1 then largest else common
		local mode=group.rotations[1]
		for _,b in group.rotations do
			if b.count>mode.count then mode=b end
		end
		model.WorldPivot=mode.rotation
		local bounds=model:GetBoundingBox()
		if bounds~=model.WorldPivot then model.WorldPivot=bounds end
	end
end
