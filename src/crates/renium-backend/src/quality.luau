-- Studio copies manual render levels to UserGameSettings. Returning the
-- renderer alone to Automatic only lasts until Studio reads that copy.
-- On Mac the native renderer already restores the slider and Edit level.
local platform, passLevel, step = ...
local native = platform == "mac"
local test = game:GetService("StudioTestService")
local devices = game:GetService("StudioDeviceSimulatorService")
local rendering = settings().Rendering
local user = UserSettings():GetService("UserGameSettings")
local simulated = false
-- Whether a test or a device had the levels since they were last looked at.
local borrowed = false
local changed = false

local function slider()
	return if native then user.SavedQualityLevel else user.GraphicsQualityLevel
end

local function levels()
	return rendering.EditQualityLevel, rendering.QualityLevel, slider()
end
local edit, level, quality = levels()

-- Studio puts 3 on step 2. Writing 3 directly selects step 1.
local function target(n)
	return if n == 3 then 4 else n
end

-- Scripts set QualityLevel silently. Assist only until Studio moves the
-- slider itself. Even after two ticks, writing ahead of a busy renderer
-- can make it copy the rounded slider over the next choice.
local returning
local saved, assisted, pending
if not native then
	saved = user.SavedQualityLevel
	task.defer(function()
		while task.wait(.5) do
			if saved ~= user.SavedQualityLevel then saved = nil end
			local n = if not borrowed and test.EditModeActive then rendering.QualityLevel.Value else 0
			if n == 0 or user.SavedQualityLevel.Value == math.max(1, target(n) // 2) then
				pending = nil
			elseif saved and not returning and (assisted or pending == n) then
				user.GraphicsQualityLevel = target(n)
				saved, assisted = user.SavedQualityLevel, true
			elseif pending ~= n then
				-- Let Studio move the slider even if the script has gone idle.
				pending = n
				step(500)
			end
		end
	end)
end

-- Studio can already have copied its rounded slider when Heartbeat runs,
-- with the notification still waiting. Keep the last distinct value too.
local function remember()
	if returning and not borrowed and returning.level ~= rendering.QualityLevel then
		returning.previous, returning.level = returning.level, rendering.QualityLevel
	end
end

local function restore()
	if simulated or not borrowed then return end
	borrowed = false
	-- The next Edit request can read or save the slider before Studio syncs it.
	returning = nil
	-- A test can borrow a different level on the same slider step.
	local borrowedLevel = not native and level.Value ~= 0 and rendering.QualityLevel ~= level
	if changed or slider() ~= quality or borrowedLevel then
		changed = false
		-- A script can choose another level before Studio copies the slider
		-- back. Only the copy fires the signal, so remember silent edits
		-- for a second once Edit is stepping again. A long first command
		-- can delay the copy as well as the first Heartbeat.
		local change = { level = level }
		returning = change
		local watch, expires
		watch = game:GetService("RunService").Heartbeat:Connect(function()
			local now = os.clock()
			expires = expires or now + 1
			if returning == change and now >= expires then returning = nil end
			if returning ~= change or borrowed then
				watch:Disconnect()
				return
			end
			remember()
		end)
	end
	if not native then
		user.GraphicsQualityLevel = quality
		-- Studio can stop moving the slider after device simulation in a test.
		saved, assisted = user.SavedQualityLevel, false
	end
	rendering.QualityLevel = level
	if not native then rendering.EditQualityLevel = edit end
end

-- When Studio copies that slider back, the ten positions can round a manual
-- level (for example 5 to 4). Keep the exact level for this one change.
rendering:GetPropertyChangedSignal("QualityLevel"):Connect(function()
	-- Studio spent this tick reading the slider. Give it another
	-- to save any level a script chose in the meantime.
	pending = nil
	if returning and not borrowed and slider() == quality then
		local exact = returning.level
		if exact == rendering.QualityLevel and returning.previous then exact = returning.previous end
		rendering.QualityLevel = exact
	end
	returning = nil
end)

local function soloLevel()
	return if simulated then 0 else level.Value
end
test:GetPropertyChangedSignal("EditModeActive"):Connect(function()
	if test.EditModeActive then return end
	if not simulated then
		edit, level, quality = levels()
		-- Play can start before the slider moves. Remember where it belongs
		-- for Stop, but let the client set it once the test starts.
		if not native and level.Value ~= 0 then quality = target(level.Value) end
	end
	if passLevel then passLevel(soloLevel()) end
	borrowed = true
end)
devices.ConfigurationChanged:Connect(function()
	local was = simulated
	simulated = devices:GetDeviceAsync() ~= "default"
	borrowed = borrowed or simulated
	if was and test.EditModeActive then restore() end
end)
user:GetPropertyChangedSignal("SavedQualityLevel"):Connect(function()
	-- On Mac the renderer may have put the slider back before EditModeActive.
	if native and borrowed and slider() ~= quality then changed = true end
	-- The first command can finish before EditModeActive or the first Heartbeat.
	remember()
	if test.EditModeActive and not borrowed and devices:GetDeviceAsync() == "default" then
		if slider() ~= quality then
			returning = nil
			if native and rendering.QualityLevel == level then
				-- On opening a Mac session only the slider may need correcting.
				borrowed = true
				restore()
			end
		end
		edit, level, quality = levels()
	end
end)
-- A command can occupy the entire interval between the slider's change
-- and its copy back. In that case no Heartbeat sees the command's choice.
local function waitForSlider()
	-- Wine can resume Edit commands while Studio is still restoring the old level.
	while not borrowed and level.Value ~= 0 and (returning or platform == "wine" and not test.EditModeActive) do
		task.wait()
	end
end
return restore, waitForSlider, soloLevel
