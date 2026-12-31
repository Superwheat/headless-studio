--!optimize 2
-- Tutorials/Src/Util/setupPlay mounts PlayRoot only after waiting for the local avatar.
local event = ...
local H = game:GetService("HttpService")
local players = game:GetService("Players")
task.spawn(function()
	while not players.LocalPlayer do
		players:GetPropertyChangedSignal("LocalPlayer"):Wait()
	end
	local player = players.LocalPlayer
	local character = player.Character or player.CharacterAdded:Wait()
	local humanoid = character:WaitForChild("Humanoid", 20)
	if humanoid then
		humanoid.StateChanged:Connect(function(_, state)
			event(H:JSONEncode({ TourState = { humanoid = state.Name } }))
		end)
	end
	event(H:JSONEncode({ TourState = { playReady = true } }))
end)
