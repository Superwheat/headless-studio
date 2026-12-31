-- ConstraintToolModel. Keep live instances, ray hits and undo tokens inside the edit model.
do
	local tool
	local selection = game:GetService("Selection")
	local function filter(s)
		table.clear(s.skip)
		if s.ghost then table.insert(s.skip,s.ghost) end
		local part = s.pass and s.initial and s.initial.Parent
		if part then table.insert(s.skip,part) end
		if part==s.faded then return end
		s.faded = part
		if s.hidden then
			for obj,t in s.hidden do obj.LocalTransparencyModifier = t end
			s.hidden = nil
		end
		if part then
			s.hidden = {}
			local function fade(obj)
				s.hidden[obj] = obj.LocalTransparencyModifier
				obj.LocalTransparencyModifier = 0.5
			end
			if part:IsA("BasePart") then fade(part) end
			for _,obj in part:GetChildren() do
				if obj:IsA("Decal") then fade(obj) end
			end
		end
	end

	local function draw(s,cf,resize)
		api.attachmentAxes(s.cursor,s.folder,s.scale,cf,s.valid,resize)
		if s.initial then
			api.attachmentAxes(s.origin,s.folder,s.scale,s.initial.WorldCFrame,true,resize)
		end
	end

	local function clear(s)
		handlers._clearGuides(s)
		if s.ancestry then s.ancestry:Disconnect() end
		if s.line then s.line:Destroy() end
		if s.ghost then s.ghost:Destroy() end
		if s.origin then
			for _,adorn in s.origin do adorn:Destroy() end
			s.origin = nil
		end
		s.spin,s.ghost,s.ghostTarget = nil,nil,nil
		s.initial,s.fresh,s.line,s.ancestry,s.at = nil,nil,nil,nil,nil
		filter(s)
	end

	local function first(s,item,fresh)
		clear(s)
		s.initial,s.fresh = item,fresh
		filter(s)
		s.origin = {}
		s.ancestry = item.AncestryChanged:Connect(function()
			if s.initial==item and not item:IsDescendantOf(workspace) then clear(s) end
		end)
		local line = Instance.new("CylinderHandleAdornment")
		line.Adornee,line.AlwaysOnTop,line.ZIndex = workspace.Terrain,true,0
		line.Radius,line.Visible,line.Parent = 0.05*s.scale,false,s.folder
		s.line = line
	end

	local function close(s)
		local pending = s.fresh and s.initial and s.initial.Parent
		clear(s)
		if s.scaleLink then s.scaleLink:Disconnect() end
		s.detailLink:Disconnect()
		s.cameraLink:Disconnect()
		if s.viewLink then s.viewLink:Disconnect() end
		s.folder:Destroy()
		tool = nil
		if pending then
			local ok,name = History:GetCanUndo()
			if ok and name==s.recording then History:Undo() end
		end
	end

	local function state(s)
		return {class=s.class,multiple=s.multiple,passAllowed=s.passAllowed,pass=s.pass==true,
			weld=Studio.ShowWeldDetails,details=Studio.ShowConstraintDetails}
	end

	local aim
	local function open(s)
		if tool then close(tool) end
		if s.class=="AnimationConstraint" then
			local ok,enabled = pcall(game.GetFastFlag,game,"SimCreateAnimationConstraint")
			if not ok or not enabled then return end
		end
		tool = s
		s.recording = "ConstraintToolDragging_"..s.class
		s.multiple = plugin:GetSetting("MultipleConstraintMode")==true
		s.passAllowed = game:DefineFastFlag("EnableConstraintToolPartPassthroughFeature",false)
		s.ghostAllowed = game:DefineFastFlag("EnableConstraintToolGhostAssemblyFeature",false)
		s.tilt = CFrame.new(0,0,0, 0,1,0, 1,0,0, 0,0,-1)
		s.params,s.skip = RaycastParams.new(),{}
		s.folder = Instance.new("Folder")
		s.folder.Name,s.folder.Archivable,s.folder.Parent = "ConstraintTool",false,game:GetService("CoreGui")
		local highlight = Instance.new("Highlight")
		highlight.FillTransparency,highlight.OutlineColor = 1,Color3.fromRGB(121,172,255)
		highlight.DepthMode,highlight.Enabled,highlight.Parent = Enum.HighlightDepthMode.AlwaysOnTop,false,s.folder
		s.highlight = highlight
		local function changed(key)
			local detail = key=="ShowWeldDetails" or key=="ShowConstraintDetails"
			if not detail and (not s.point or key~="CFrame" and key~="ViewportSize" and key~="FieldOfView") then return end
			s.detailsDirty = s.detailsDirty or detail
			if s.scheduled then return end
			s.scheduled = true
			task.defer(function()
				s.scheduled = nil
				if tool~=s then return end
				if s.point and workspace.CurrentCamera then aim(s) end
				if s.detailsDirty or s.point then
					event(H:JSONEncode({Modeling={ConstraintTool=s.detailsDirty and state(s) or "frame"}}))
					s.detailsDirty = nil
				end
			end)
		end
		local function camera()
			if s.viewLink then s.viewLink:Disconnect() end
			local cam = workspace.CurrentCamera
			if cam then
				s.viewLink = cam.Changed:Connect(changed)
				changed("CFrame")
			end
		end
		s.detailLink = Studio.Changed:Connect(changed)
		s.cameraLink = workspace:GetPropertyChangedSignal("CurrentCamera"):Connect(camera)
		camera()
		s.cursor,s.scale = {},1
		s.scaleLink = handlers._constraintScale(function(scale)
			if tool~=s or s.scale==scale then return end
			s.scale = scale
			if s.line then s.line.Radius = 0.05*scale end
			draw(s,s.at,true)
			event(H:JSONEncode({Modeling={ConstraintTool="frame"}}))
		end)
		local items = selection:Get()
		if #items==1 and items[1]:IsA("Attachment") then
			first(s,items[1],false)
			draw(s,nil)
		end
		selection:Set({})
	end

	aim = function(s,move)
		local item,cf = handlers._constraintTarget(s)
		local a = s.initial
		if move and s.highlight.Adornee==item and s.at==cf then return nil,nil,true end
		s.at = cf
		s.highlight.Enabled,s.highlight.Adornee = item~=nil,item
		if s.line then s.line.Visible = item~=nil end
		if not item then
			handlers._clearGuides(s)
			s.spin = nil
			draw(s,nil)
			return
		end
		local parent = item:IsA("Attachment") and item.Parent or item
		local valid = not a or s.one or s.same or a.Parent~=parent
		s.valid = valid
		if not s.spin then draw(s,cf) end
		if a then
			local from = a.WorldPosition
			local length = (cf.Position-from).Magnitude
			if s.ghostAllowed and s.ghostTarget~=item then
				if s.ghost then s.ghost:Destroy() end
				s.ghost,s.ghostTarget = api.attachmentGhost(a.Parent),item
				filter(s)
			end
			if s.ghost then
				s.ghost:SetPrimaryPartCFrame(cf * a.WorldCFrame:ToObjectSpace(a.Parent.CFrame))
			end
			s.line.Color3 = valid and Color3.fromRGB(121,172,255) or Color3.new(1,0,0)
			s.line.Height = length
			if length>0 then s.line.CFrame = CFrame.lookAt(from,cf.Position)*CFrame.new(0,0,-length/2) end
		end
		return valid and item,cf
	end

	-- Bin/main keeps the two placements separate while the tool is active,
	-- then undoes/redoes the pair together. Store only document ids, not tool state.
	local records
	local function history(name,redo)
		local h = records[name]
		if not h then return end
		local src,dst = h.undo,h.redo
		if redo then src,dst = dst,src end
		local entry = table.remove(src)
		if entry==nil then return end
		table.insert(dst,entry)
		local s = tool
		if s and s.recording==name then
			local id = h.undo[#h.undo]
			local item = id and objs[id]
			if item and item:IsDescendantOf(workspace) then
				first(s,item,true)
			elseif s.initial then clear(s) end
			if s.point then aim(s) end
			event(H:JSONEncode({Modeling={ConstraintTool="frame"}}))
		elseif redo and entry~=0 and src[#src]==0 then
			local ok,nextName = History:GetCanRedo()
			if ok and nextName==name then History:Redo() end
		elseif not redo and entry==0 and (src[#src] or 0)~=0 then
			local ok,nextName = History:GetCanUndo()
			if ok and nextName==name then History:Undo() end
		end
	end

	local function record(s)
		if not records then
			records = {}
			History.OnUndo:Connect(function(name) history(name,false) end)
			History.OnRedo:Connect(function(name) history(name,true) end)
		end
		local h = records[s.recording] or {undo={},redo={}}
		records[s.recording] = h
		table.clear(h.redo)
		table.insert(h.undo,s.initial and idOf(s.initial) or 0)
	end

	local function place(s,item,cf)
		local a = s.initial
		local bone = s.class=="Bone"
		local fresh = bone or not item:IsA("Attachment")
		local b = item
		if fresh then
			b = Instance.new(bone and "Bone" or "Attachment")
			b.CFrame,b.Parent = item.CFrame:ToObjectSpace(cf),item
			selection:Set({b})
		end
		if s.one and (bone or s.class=="Attachment") then return fresh end
		if not s.one and not a then
			if fresh then b.Name = "Attachment0" end
			first(s,b,fresh)
			if s.rotation then s.rotation *= s.tilt end
			s.tilt = CFrame.identity
			return fresh
		end
		local joint = Instance.new(s.class,(s.one and b or a).Parent)
		joint.Attachment0 = s.one and b or a
		if not s.one then
			if fresh then b.Name = "Attachment1" end
			joint.Attachment1 = b
			local length = (a.WorldPosition-b.WorldPosition).Magnitude
			if s.class=="RopeConstraint" or s.class=="RodConstraint" then
				joint.Length,joint.Visible = length,true
			elseif s.class=="SpringConstraint" then
				joint.FreeLength,joint.Visible = length,true
			end
			s.tilt = CFrame.identity
		end
		selection:Set({joint})
		if s.properties then
			for key,v in s.properties do joint[key] = type(v)=="table" and Vector3.new(table.unpack(v)) or v end
		end
		clear(s)
		return true,true
	end

	function handlers._constraint(request,cmd)
		local s = tool
		local update = "frame"
		if cmd.class then
			open(cmd)
			s = tool
		elseif s and cmd.key=="escape" then
			close(s)
		elseif s and cmd.key=="m" then
			s.multiple = not s.multiple
			plugin:SetSetting("MultipleConstraintMode",s.multiple)
			if s.point then aim(s) end
		elseif s and cmd.key=="g" and s.passAllowed then
			s.pass = not s.pass
			filter(s)
			if s.point then aim(s) end
		elseif s and (cmd.key=="r" or cmd.key=="t") then
			local before = s.tilt
			s.tilt = api.attachmentTurn(s.rotation,workspace.CurrentCamera.CFrame,cmd.key=="t") * before
			if s.at then
				s.spin = before
				aim(s)
				if s.spin then update = "turn" end
			end
		elseif s and cmd.phase then
			if s.spin then
				draw(s,s.at*s.tilt:Inverse()*s.spin:Lerp(s.tilt,cmd.phase))
				if cmd.phase==1 then s.spin = nil end
			else update = "idle" end
		elseif s and cmd.point then
			s.point = cmd.point
			if cmd.click then s.spin = nil end
			local item,cf,idle = aim(s,not cmd.click)
			if idle then update = "idle" end
			if cmd.click and item then
				local id = History:TryBeginRecording(s.recording,"Placing Constraint")
				local ok,changed,done = pcall(place,s,item,cf)
				if id then
					History:FinishRecording(id,ok and changed and Enum.FinishRecordingOperation.Commit or Enum.FinishRecordingOperation.Cancel)
					if ok and changed and not s.one then record(s) end
				end
				if not ok then error(changed,0) end
				if done and not s.multiple then close(s) else aim(s) end
			end
		end
		if not tool then update=false
		elseif cmd.class or cmd.key=="m" or cmd.key=="g" then
			update=state(s)
		end
		reply(request,{Modeling={ConstraintTool=update}})
	end
end
