-- Solo copies the ten-step slider to the renderer more than once as
-- the client starts. Keep Edit's exact level through those copies only.
local rendering = settings().Rendering
local user = UserSettings().GameSettings
local inherited, native = ...
local level = if inherited == 0 then rendering.QualityLevel else Enum.QualityLevel:FromValue(inherited)
if level.Value == 0 then return end
-- A script can start Play immediately after setting the level in Edit.
-- Studio puts 3 on step 2, the same as 4.
local slider = if level.Value == 3 then 4 else level.Value
-- The native Mac view already sets the slider. On Windows and Wine the
-- previous step can have reached the renderer before this client starts.
if not native then
	if user.GraphicsQualityLevel ~= slider then user.GraphicsQualityLevel = slider end
	if rendering.QualityLevel ~= level then rendering.QualityLevel = level end
end
local step = user.SavedQualityLevel.Value
local rounded = if step == 1 then 1 elseif step == 10 then 21 else step * 2
if level.Value == rounded then return end

local run = game:GetService("RunService")
local watch, before, expires
run.PreRender:Once(function() expires = os.clock() + 1 end)
local function keepLevel()
	local now = rendering.QualityLevel
	local moved = if native then user.SavedQualityLevel.Value ~= step else user.GraphicsQualityLevel ~= slider
	if (expires and os.clock() >= expires) or moved or (now ~= level and now.Value ~= rounded) then
		watch:Disconnect()
		if before then before:Disconnect() end
	elseif now.Value == rounded then
		rendering.QualityLevel = level
	end
end
watch = run.Heartbeat:Connect(keepLevel)
-- The client also copies the slider after rendering. A script resuming
-- from task.wait() can read that copy before Heartbeat listeners run.
if native then keepLevel() else before = run.PreAnimation:Connect(keepLevel) end
