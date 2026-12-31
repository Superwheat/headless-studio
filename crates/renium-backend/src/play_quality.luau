-- Solo copies the ten-step slider to the renderer more than once as
-- the client starts. Keep Edit's exact level through those copies only.
local rendering = settings().Rendering
local user = UserSettings().GameSettings
local level = rendering.QualityLevel
local step = user.SavedQualityLevel.Value
local rounded = if step == 1 then 1 elseif step == 10 then 21 else step * 2
-- Studio puts 3 on step 2, the same as 4.
local slider = if level.Value == 3 then 4 else level.Value
if step == 0 or level.Value == rounded or user.GraphicsQualityLevel ~= slider then return end

local run = game:GetService("RunService")
local watch, expires
run.PreRender:Once(function() expires = os.clock() + 1 end)
watch = run.Heartbeat:Connect(function()
	local now = rendering.QualityLevel
	if (expires and os.clock() >= expires) or user.GraphicsQualityLevel ~= slider then
		watch:Disconnect()
	elseif now.Value == rounded then
		rendering.QualityLevel = level
	elseif now ~= level then
		watch:Disconnect()
	end
end)
