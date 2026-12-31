local base = Instance.new("Part"); base.Anchored, base.Size, base.Position, base.Parent = true, Vector3.new(2000, 2, 2000), Vector3.new(0, -1, 0), workspace
local Store = game:GetService("ReplicatedStorage")
Store.Report.OnServerEvent:Connect(function(_, text) require(Store.Suite).tell(text) end)
