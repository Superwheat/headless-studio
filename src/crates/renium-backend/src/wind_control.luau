-- WindControl owns its listeners while open. The properties button uses the same toggle.
do
	local active
	local function state(s)
		local v = workspace.GlobalWind
		return {Modeling={WindControl={value={v.X,v.Y,v.Z}, anchor=s.anchor}}}
	end

	local function emit(data)
		event(H:JSONEncode({Modeling={WindControl=data}}))
	end

	-- WindhoseSimulation: three particles per bone. The first triangle is pinned.
	local function cloth(s)
		local cone = s.model.Cone
		local nodes, bones, links, samples = {}, {}, {}, {}
		local mounts = {-Vector3.yAxis*0.25, Vector3.new(math.sqrt(3),1,0)/8, Vector3.new(-math.sqrt(3),1,0)/8}
		local function basis(i)
			local a,b,c = nodes[i-2].p,nodes[i-1].p,nodes[i].p
			local center = (a+b+c)/3
			local y,z = (center-a).Unit, (b-a):Cross(c-a).Unit
			return CFrame.fromMatrix(center,y:Cross(z),y,z)
		end
		local function link(i,j,k,d)
			local a,b = nodes[i],nodes[j]
			table.insert(links,{a=a,b=b,k=k,d=d,rest=(a.p-b.p).Magnitude})
		end
		local bone = cone
		for i=1,6 do
			bone = bone:FindFirstChildOfClass("Bone")
			local n = 3*i
			for j,m in mounts do
				nodes[n-3+j] = {p=bone.WorldPosition+m, v=Vector3.zero, f=Vector3.zero, mass=1-i*0.05}
			end
			bones[i] = {bone=bone, bind=basis(n):ToObjectSpace(bone.WorldCFrame)}
			for a=n-2,n do
				link(a,a==n and n-2 or a+1,i==1 and 58 or 28,i<=2 and 5 or 7)
			end
			for gap=1,math.min(2,i-1) do
				for a=n-2,n do
					for b=n-2,n do
						if gap==2 then link(a-6,b,24,7)
						elseif i==2 then link(a-3,b,28,5)
						elseif a==b then link(a-3,b,28,7)
						else link(a-3,b,10,2) end
					end
				end
			end
		end
		cone.CFrame, cone.Size = CFrame.identity, cone.Size*0.4
		local index,total,time = 1,0,0
		local function stop()
			if s.step then
				s.step:Disconnect()
				s.step = nil
				if active == s then emit({moving=false}) end
			end
		end
		local function tick(elapsed)
			local sample = math.clamp(elapsed,1/120,0.02)
			total += sample - (samples[index] or 0)
			samples[index],index = sample,index%10+1
			local dt = total/#samples
			local cf = s.stick.CFrame.Rotation
			local dir = cf.LookVector
			local speed = math.min(30,workspace.GlobalWind.Magnitude*0.56)
			local gravity = -math.clamp(workspace.Gravity/98.1,0,4)*(1-speed/30)
			for i,b in bones do
				b.cf = basis(i*3)
				local parent = i==1 and cone.CFrame or b.bone.Parent.WorldCFrame
				b.bone.CFrame = parent:ToObjectSpace(b.cf*b.bind)
			end
			for j,m in mounts do nodes[j].p = cf*m - dir*0.45 end
			local peak = 0
			for j=4,18 do
				local p = nodes[j]
				p.v = p.v*(1-0.00015*dt) + p.f*(dt/p.mass)
				p.p += p.v*dt
				peak = math.max(peak,p.v:Dot(p.v))
				local i = math.floor(j/3)
				local frame = bones[i].cf
				p.f = Vector3.yAxis*(gravity*i) + dir*((2-math.max(0,dir:Dot(frame.LookVector)))*0.25*speed)
				if i==5 then p.f += (frame.RightVector+frame.UpVector)*(speed*math.sin(speed*time)) end
			end
			for _,l in links do
				local a,b = l.a,l.b
				local delta = b.p-a.p
				local length = delta.Magnitude
				local axis = delta/math.max(length,1e-5)
				local force = axis*(l.k*math.clamp(length-l.rest,-1,1) - l.d*axis:Dot(a.v-b.v))
				a.f += force
				b.f -= force
			end
			if time>math.pi then time-=math.pi end
			time += elapsed
			if speed==0 and peak<1e-6 then
				for j=4,18 do if nodes[j].f.Magnitude>0.001 then return end end
				stop()
			end
		end
		s.animate = function()
			if not s.screen.Enabled then stop()
			elseif not s.step then
				s.step = Run.RenderStepped:Connect(tick)
				emit({moving=true})
			end
		end
		s.gravity = workspace:GetPropertyChangedSignal("Gravity"):Connect(s.animate)
	end

	local function pose(s)
		local yaw = CFrame.Angles(0,s.yaw,0)
		local cf = yaw * CFrame.Angles(s.pitch,0,0)
		local dir = cf.LookVector
		s.stick.CFrame = cf - dir
		s.arrow.CFrame = s.stick.CFrame + dir * (0.5 * (s.arrow.Size.Z + s.stick.Size.Z))
		s.indicator.CFrame = yaw - yaw.LookVector/2 - Vector3.yAxis/2
		s.model.Cone.CFrame = CFrame.lookAt(-5*dir, -10*s.arrow.Position)
		s.animate()
		return dir
	end

	local function readWind(s)
		local v = workspace.GlobalWind
		if v.Magnitude > 0 then
			s.pitch = math.asin(math.clamp(v.Unit.Y,-1,1))
			s.yaw = v.Z == 0 and (v.X < 0 and math.pi/2 or -math.pi/2) or math.atan2(-v.X,-v.Z)
		end
		pose(s)
	end

	local function highlight(s, hover)
		local hot = s.drag or hover
		if hot == s.hot then return end
		s.hot = hot
		local ring, axis = hot == 1, hot == 2
		s.ring.Size = s.rs + (ring and Vector3.one*0.05 or Vector3.zero)
		s.stick.Size = s.ss + (axis and Vector3.new(0.1,0.1,-0.75) or Vector3.new(0.05,0.05,-0.75))
		s.arrow.Size = s.as + (axis and Vector3.one*0.05 or Vector3.zero)
		s.ring.Transparency = ring and 0 or 0.2
		s.stick.Transparency = axis and 0 or 0.2
		s.arrow.Transparency = s.stick.Transparency
		pose(s)
	end

	local function mount(s)
		local insert = game:GetService("InsertService")
		local ok, m = pcall(insert.LoadLocalAsset,insert,"rbxasset://models/WindControl/windhose.rbxm")
		if not ok or not m then return end
		if active ~= s then m:Destroy() return end
		s.model = m
		s.ring, s.stick, s.arrow = m.UnitSelectRingXZ, m.UnitSelectStickDownPositiveZ, m.ArrowTipDownPositiveZ
		s.rs, s.ss, s.as = s.ring.Size*Vector3.new(1,2,1), s.stick.Size*Vector3.new(4,4,1), s.arrow.Size*Vector3.new(4,4,2)
		s.stick.Color = Color3.new(0,0,1)
		s.indicator = Instance.new("Part",m)
		s.indicator.Material, s.indicator.Color = s.ring.Material, Color3.new(0,1,0)
		s.indicator.Size, s.indicator.Transparency = Vector3.new(0.05,0.05,s.rs.Z/2), 1
		s.filter = RaycastParams.new()
		s.filter.FilterDescendantsInstances = {m.Cone}
		local screen = Instance.new("ScreenGui")
		screen.Name, screen.Archivable, screen.IgnoreGuiInset = "WindControl", false, true
		local view = Instance.new("ViewportFrame",screen)
		view.BackgroundTransparency, view.Size = 1, UDim2.fromOffset(180,160)
		view.AnchorPoint, view.Position = Vector2.new(table.unpack(s.anchor)), UDim2.fromScale(table.unpack(s.anchor))
		local back = Instance.new("Frame",view)
		back.ZIndex, back.Position, back.Size = 0, UDim2.fromOffset(-50,40), UDim2.fromOffset(210,120)
		back.BorderSizePixel, back.BackgroundColor3, back.BackgroundTransparency = 0, Color3.new(0.4,0.4,0.4), 0.65
		Instance.new("UICorner",back)
		local cam = Instance.new("Camera",view)
		cam.CameraType, cam.FieldOfView = Enum.CameraType.Scriptable, 70
		s.screen, s.view, view.CurrentCamera, m.Parent = screen, view, cam, view
		local function orient()
			local cf = workspace.CurrentCamera.CFrame
			cam.CFrame = cf.Rotation - cf.LookVector*3 - Vector3.yAxis/2
			view.LightDirection = cf:VectorToWorldSpace(-Vector3.one)
		end
		local function bindCamera()
			if s.rotate then s.rotate:Disconnect() end
			if workspace.CurrentCamera then
				s.rotate = workspace.CurrentCamera:GetPropertyChangedSignal("CFrame"):Connect(orient)
				orient()
			end
		end
		s.camera = workspace:GetPropertyChangedSignal("CurrentCamera"):Connect(bindCamera)
		bindCamera()
		screen.Enabled = not s.hidden
		cloth(s)
		highlight(s,0)
		readWind(s)
		screen.Parent = game:GetService("CoreGui")
	end

	local function changeWind(s, value)
		if value == workspace.GlobalWind then return end
		if not s.recording and Run:IsEdit() then
			api.prepareRecording(History)
			s.recording = History:TryBeginRecording("GlobalWind")
		end
		workspace.GlobalWind = value
	end

	local function finishWind(s)
		if s.recording then
			History:FinishRecording(s.recording, Enum.FinishRecordingOperation.Commit)
			s.recording = nil
			return true
		end
	end

	local function pointer(s,a)
		if a.phase == "leave" then highlight(s,0) return end
		local point = Vector2.new(table.unpack(a.pointer))
		local view = s.view
		if a.phase == "up" then
			s.drag, s.down, s.hit = nil, nil, nil
			s.indicator.Transparency = 1
		elseif s.down and not s.drag then
			local delta = point - s.down
			view.Position = s.start + UDim2.fromOffset(delta.X,delta.Y)
			emit({offset={view.Position.X.Offset,view.Position.Y.Offset}})
			return
		end
		local p = (point-view.AbsolutePosition)/view.AbsoluteSize
		local ray = view.CurrentCamera:ViewportPointToRay(p.X,p.Y,0)
		local step = ray.Direction*500
		local hit = s.model:Raycast(ray.Origin, step, s.filter)
		local part = hit and hit.Instance
		local hover = part == s.ring and 1 or (part == s.stick or part == s.arrow) and 2 or nil
		if a.phase == "down" then
			s.down, s.start, s.drag = point, view.Position, hover
			s.indicator.Transparency = hover == 1 and 0 or 1
			if hover == 1 then s.usage.greenCircleCount += 1 end
			if hover then emit({mode=hover}) end
		end
		highlight(s,hover or 0)
		if not s.drag or a.phase ~= "move" or not workspace.CurrentCamera then return end
		local cameraType = workspace.CurrentCamera.CameraType
		if cameraType == Enum.CameraType.Attach or cameraType == Enum.CameraType.Scriptable then return end
		local yaw = s.drag == 1
		local n = yaw and Vector3.yAxis or s.stick.CFrame.RightVector
		local t = ((yaw and -0.5 or 0)-n:Dot(ray.Origin))/n:Dot(step)
		local v = ray.Origin + step * (t >= 0 and t <= 1 and t or 1)
		if yaw then
			local d = v * Vector3.new(1,0,1)
			if d.Magnitude == 0 then return end
			d = d.Unit
			local last = s.hit or d
			s.yaw += (d:Cross(last).Y >= 0 and -1 or 1)*math.acos(math.clamp(d:Dot(last),-1,1))
			s.hit = d
		elseif CFrame.Angles(0,s.yaw,0).LookVector:Dot(v) < 0 then
			s.pitch = math.asin(math.clamp(-v.Unit.Y,-1,1))
		else return end
		local dir = pose(s)
		if workspace.GlobalWind.Magnitude == 0 then
			emit({direction={dir.X,dir.Y,dir.Z}})
		else
			changeWind(s, dir * workspace.GlobalWind.Magnitude)
		end
	end

	local function log(name, data)
		data.placeId = game.PlaceId
		pcall(function()
			local bus = game:GetService("MessageBusService")
			bus:Call(bus:GetMessageId("Logging","logEventFromLua"), {
				eventType="RobloxTelemetry", data={customFields=data},
				config={eventName=name,backends={"EventIngest"},throttlingPercentage=10000,
					lastUpdated={23,8,7},links="https://roblox.atlassian.net/l/cp/ysYjQfcq",
					description=name=="windsockOrigin" and "Open the Windsock widget in Studio. Does not fire when dismissing the widdget"
						or "Reports aggregate counts of the three main interaction types in the windsock widget"},
			})
		end)
	end

	local function close(s,ctx)
		finishWind(s)
		active = nil
		s.wind:Disconnect()
		if s.view then
			local size = s.screen.AbsoluteSize
			for _,axis in {"X","Y"} do
				local span = size[axis] - s.view.AbsoluteSize[axis]
				plugin:SetSetting("WindControl_Position"..axis, span > 0 and math.clamp(s.view.AbsolutePosition[axis]/span,0,1) or 0.5)
			end
			s.screen.Enabled = false
			s.animate()
			s.gravity:Disconnect()
			s.camera:Disconnect()
			if s.rotate then s.rotate:Disconnect() end
			s.screen:Destroy()
		end
		local u = s.usage
		if u.sliderCount+u.greenCircleCount+u.textFieldCount>0 then
			u.ctx = ctx
			log("windsockUsage",u)
		end
	end

	if plugin and plugin.HostDataModelType == Enum.StudioDataModelType.Edit then
		pcall(function()
			local connection = game:GetService("MemStorageService"):Bind("openGlobalWindControl", function()
				event(H:JSONEncode({Modeling={WindControl="toggle"}}))
			end)
			plugin.Unloading:Connect(function()
				if active then close(active,"placeClosing") end
				connection:Disconnect()
			end)
		end)
	end

	function handlers._windControl(request, a)
		local s = active
		if a.open and not s then
			local size = if workspace.CurrentCamera then workspace.CurrentCamera.ViewportSize else Vector2.zero
			s = {yaw=math.pi/2, pitch=0, anchor={
				size.X > 180 and (plugin:GetSetting("WindControl_PositionX") or 1) or 0.5,
				size.Y > 160 and (plugin:GetSetting("WindControl_PositionY") or 0) or 0.5,
			}}
			active = s
			s.usage = {sliderCount=0,textFieldCount=0,greenCircleCount=0}
			log("windsockOrigin",{ctx=a.origin})
			task.spawn(mount,s)
			s.wind = workspace:GetPropertyChangedSignal("GlobalWind"):Connect(function()
				if active ~= s then return end
				if s.view and not s.drag then readWind(s) end
				event(H:JSONEncode(state(s)))
			end)
			return reply(request, state(s))
		elseif s and a.open == false then
			close(s,"widgetDisabled")
		elseif s and a.use then
			s.usage[a.use] += 1
		elseif s and a.hidden ~= nil then
			s.hidden = a.hidden
			if s.screen then
				s.screen.Enabled = not s.hidden
				s.animate()
			end
		elseif s and s.view and a.pointer then
			pointer(s,a)
		elseif s and a.value then
			changeWind(s, Vector3.new(table.unpack(a.value)))
		end
		if s and (a.phase=="up" or a.hidden or a.value and not a.sliding) and finishWind(s) then
			return reply(request, "Committed", true)
		end
		reply(request, {Modeling=false})
	end
end
