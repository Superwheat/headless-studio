-- Studio converts an infinite diagonal angle to a NaN vertical angle. Its
-- lighting pass cannot draw that projection. Keep the last usable angle.
do
	local connection
	local function watch()
		if connection then connection:Disconnect() end
		local camera = workspace.CurrentCamera
		if not camera then return end
		local last = 70
		local function changed()
			local angle = camera.FieldOfView
			if math.abs(angle) < math.huge then
				last = angle
			else
				camera.FieldOfView = last
			end
		end
		changed()
		connection = camera:GetPropertyChangedSignal("FieldOfView"):Connect(changed)
	end
	workspace:GetPropertyChangedSignal("CurrentCamera"):Connect(watch)
	watch()
end
