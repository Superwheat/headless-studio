-- Run a single Plugin Management command without opening the window or keeping its subscriptions.
local function managePlugin(job)
	local studio = game:GetService("StudioService")
	local http = game:GetService("HttpService")
	local asset, action = job.asset, job.action
	local id = string.format("%.0f", asset)
	local function status()
		local data = http:JSONDecode(studio.InstalledPluginData)[id]
		if not data then return { asset = asset, installed = false } end
		return { asset = asset, installed = true, enabled = data.Enabled ~= false,
			autoUpdate = data.AutoUpdate == true, version = data.AssetVersion }
	end
	local before = status()
	if action == "status" then return before end
	if action ~= "install" then assert(before.installed, "plugin is not installed") end
	if action == "install" or action == "update" then
		local url = "https://develop.roblox.com/v1/plugins?pluginIds=" .. id
		local page = game:GetService("HttpRbxApiService"):GetAsyncFullUrl(url)
		local info = assert(http:JSONDecode(page).data[1], "plugin version is unavailable")
		if before.installed and studio:IsPluginUpToDate(asset, info.versionId) then return before end
		studio:TryInstallPlugin(asset, info.versionId)
		local after = status()
		assert(after.installed and studio:IsPluginUpToDate(asset, info.versionId), "Studio did not install the requested plugin version")
		return after
	end
	local key, value
	if action == "uninstall" then
		key, value = "installed", false
		local plugins = game:FindService("PluginService")
		if plugins then
			plugins:UninstallCloudPluginAsync("cloud_" .. id)
		else
			studio:UninstallPlugin(asset)
		end
	elseif action == "enable" or action == "disable" then
		key, value = "enabled", action == "enable"
		if before.enabled == value then return before end
		studio:SetPluginEnabled(asset, value)
	else
		key, value = "autoUpdate", action == "autoUpdate"
		if before.autoUpdate == value then return before end
		game:GetService("PluginManagementService"):SetAutoUpdate(asset, value)
	end
	-- Studio reports the new state locally before saving it to Roblox. A second
	-- change or close in that interval can lose the write, even after ListCloudPluginsAsync.
	task.wait(2)
	local after = status()
	assert(after[key] == value, `Studio did not confirm {action} for plugin {id}`)
	return after
end
