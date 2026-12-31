-- Without a close handler Studio can end the server in the middle of
-- a PlayerRemoving write. Keep stepping until those handlers return.
local pending = ...
-- EndTest or LeaveTest can start a save before the editor asks for Stop.
-- A check of the threads created after that request would miss it.
local untracked
game:GetService("Players").PlayerRemoving:Connect(function()
	if pending(true) then
		untracked = os.clock()
	else
		-- Keep the listeners that yielded, but stop collecting unrelated
		-- threads if this server keeps running after a player leaves.
		task.wait()
		pending()
	end
end)
game:BindToClose(function()
	if game.GameId == 0 then return end
	local start = os.clock()
	repeat task.wait() until os.clock() - start >= 29
		or (not untracked or os.clock() - untracked >= 29) and not pending()
end)
