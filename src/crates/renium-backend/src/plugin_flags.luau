-- Declarations belong to each DataModel. Studio supplies the rollout values.
do
	local api = ...
	if api.pluginFlags then
		local flags = game:GetService("HttpService"):JSONDecode(api.pluginFlags)
		api.pluginFlags = nil
		if api.test or api.child then flags = flags.test end
		if api.child then
			-- PluginLoader/defineLuaFlags normally runs with the Edit tools.
			pcall(game.DefineFastFlag, game, "PluginLoaderAddMultipleButtonInfos", false)
		end
		if flags then
			local define = { boolean = game.DefineFastFlag, number = game.DefineFastInt, string = game.DefineFastString }
			for key, version in flags.versions do
				pcall(game.SetFlagVersion, game, key, version)
			end
			for key, default in flags.defaults do
				pcall(define[type(default)], game, key, default)
			end
		end
	end
end
