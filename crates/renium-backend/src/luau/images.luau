-- asked(image) returns nil if nobody asked. done(image, loaded) records the answer and returns
-- whether we already watch this image. Pass nil to recheck on demand, omit it to forget the image.
local asked, done, draw, panelsOnly, remember = ...
local provider = game:GetService("ContentProvider")
local guiService = game:GetService("GuiService")
local screen = guiService:GetInsetArea(Enum.ScreenInsets.None)
local safe = guiService:GetInsetArea(Enum.ScreenInsets.DeviceSafeInsets)

-- The engine loads no image that nobody can see. Of one in the world only a picture knows.
local function shown(image, seen)
	local low, high = image.AbsolutePosition, image.AbsolutePosition + image.AbsoluteSize
	local function within(from, to)
		return low.X < to.X and low.Y < to.Y and high.X > from.X and high.Y > from.Y
	end
	local function clipped(gui)
		-- As in input.luau, a canvas group always clips, but rotation disables clipping.
		if not (gui.ClipsDescendants or gui:IsA("CanvasGroup")) or gui.AbsoluteRotation ~= 0 then return false end
		local pos, size = gui.AbsolutePosition, gui.AbsoluteSize
		if gui:IsA("ScrollingFrame") then
			local window = gui.AbsoluteWindowSize
			if gui.VerticalScrollBarPosition == Enum.VerticalScrollBarPosition.Left then
				pos += Vector2.new(size.X - window.X, 0)
			end
			size = window
		end
		return not within(pos, pos + size)
	end
	local at = image
	while at and not at:IsA("LayerCollector") do
		if at:IsA("GuiObject") and (not at.Visible or at ~= image and clipped(at)) then
			return false
		end
		at = at.Parent
	end
	-- Studio loads even a transparent button. Only a label skips the texture.
	if not at or not at.Enabled or image.ImageTransparency >= 1 and image:IsA("ImageLabel") then
		return false
	elseif at:IsA("PluginGui") then
		-- A picture of the place doesn't draw the plugin's panel.
		return within(at.AbsolutePosition, at.AbsolutePosition + at.AbsoluteSize), at
	elseif not at:IsA("ScreenGui") then
		if not seen then draw() end
		return seen
	end
	-- A ScreenGui has a size even in storage. In Play only the player's copy of StarterGui is drawn.
	local root = at:FindFirstAncestorWhichIsA("BasePlayerGui")
	if not root or root:IsA("StarterGui") and not game:GetService("RunService"):IsEdit() then
		return false
	end
	-- ScreenInsets positions the GUI. Only the device's safe area can clip it.
	local area = if at.ClipToDeviceSafeArea and at.ScreenInsets ~= Enum.ScreenInsets.None then safe else screen
	return within(area.Min, area.Max)
end

local function load(image)
	local uri = image.Image
	local watched = done(image, uri == "" and image.ImageContent.SourceType == Enum.ContentSourceType.Object)
	if uri ~= "" then
		task.spawn(provider.PreloadAsync, provider, { image }, function(id, status)
			if id == uri and image.Image == uri and status == Enum.AssetFetchStatus.Success then
				done(image, true)
			end
		end)
	end
	return watched
end

local function watch(image, panel)
	local destroying, changed, closed
	local function forget()
		destroying:Disconnect()
		changed:Disconnect()
		if closed then closed:Disconnect() end
		-- The next picture would be the first without the old one.
		task.wait()
		done(image)
	end
	destroying = image.Destroying:Once(forget)
	local changing = false
	changed = image:GetPropertyChangedSignal("ImageContent"):Connect(function()
		-- Studio keeps the previous texture for the rest of this frame. Refresh the
		-- last replacement next frame, before a script's first read of IsLoaded.
		if changing then return end
		changing = true
		task.wait()
		changing = false
		if not changed.Connected then return end
		if not image.Parent then
			forget()
		elseif not shown(image, true) then
			done(image, nil)
		else
			load(image)
		end
	end)
	-- Unlike a hidden ScreenGui, a closed panel gives up its textures.
	if panel then closed = panel:GetPropertyChangedSignal("Enabled"):Once(forget) end
end

local function check(image)
	if remember and image.IsLoaded and not done(image, true) then
		watch(image, image:FindFirstAncestorWhichIsA("PluginGui"))
	end
	local seen = asked(image)
	if seen == nil then return end
	local visible, panel = shown(image, seen)
	if visible and not load(image) then watch(image, panel) end
end

-- Querying all of game also loads the scripts in CorePackages.
local function scan(root)
	if root then
		for _, image in root:QueryDescendants("ImageLabel, ImageButton") do check(image) end
	end
end
scan(game:FindService("PluginGuiService"))
if not panelsOnly then
	local players = game:FindService("Players")
	local player = players and players.LocalPlayer
	scan(player and player:FindFirstChildOfClass("PlayerGui"))
	scan(game:FindService("CoreGui"))
	scan(game:FindService("StarterGui"))
	scan(workspace)
end
