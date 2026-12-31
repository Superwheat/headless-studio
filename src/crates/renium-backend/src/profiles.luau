-- VerifiedBadgeDisplayStore asks for the same player every frame after a
-- failure. Share the store's signal while Studio rate-limits the request.
task.defer(function()
	local packages = game:GetService("CorePackages").Workspace.Packages._Workspace
	local stores = packages.UserProfiles.UserProfiles.Stores
	local store = require(stores.UserProfileStore).get()
	local badges = stores.VerifiedBadgeDisplayStore:GetFullName()
	local fetch = store.fetchNamesByUserIds
	local recent = {}
	store.fetchNamesByUserIds = function(ids, callback, platform)
		local id = ids[1]
		-- A failed signal has lost its initial profile. Chat, the player list and
		-- the menu need the name bindings of a fresh one.
		if callback or platform or #ids ~= 1 or debug.info(2, "s") ~= badges then
			return fetch(ids, callback, platform)
		end
		if not recent[id] then
			recent[id] = fetch(ids)
			task.delay(5, function() recent[id] = nil end)
		end
		return recent[id]
	end
end)
