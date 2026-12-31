local player = game:GetService("Players").LocalPlayer
local model = assert(player.Character, "The player has no character")
local humanoid = assert(model:FindFirstChildOfClass("Humanoid"), "The character has no Humanoid")
local root = assert(humanoid.RootPart, "The character has no root part")
local goal
if a.instance_path then
	goal = resolve(a.instance_path):GetPivot().Position
else
	assert(a.x and a.y and a.z, "Specify x, y and z or an instance_path")
	goal = Vector3.new(a.x, a.y, a.z)
end

local path = game:GetService("PathfindingService"):CreatePath()
path:ComputeAsync(root.Position, goal)
assert(path.Status == Enum.PathStatus.Success, "No path to the target")
local speed = humanoid.WalkSpeed
local ok, why = pcall(function()
	humanoid.WalkSpeed *= a.speed_multiplier or 1
	local deadline = os.clock() + 50
	for _, waypoint in path:GetWaypoints() do
		assert(model.Parent and humanoid.Health > 0, "The character is gone")
		assert(os.clock() < deadline, "Navigation timed out")
		if waypoint.Action == Enum.PathWaypointAction.Jump then humanoid.Jump = true end
		humanoid:MoveTo(waypoint.Position)
		assert(humanoid.MoveToFinished:Wait(), "The character could not reach a waypoint")
	end
end)
humanoid.WalkSpeed = speed
path:Destroy()
if not ok then error(why, 0) end
return {root.Position.X, root.Position.Y, root.Position.Z}
