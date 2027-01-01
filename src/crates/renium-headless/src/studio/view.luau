-- Associate the pixels with visible objects by casting through each
-- region's center. Distinguish even objects with identical names or colors.
local camera = workspace.CurrentCamera
local size = camera.ViewportSize
local player = game:GetService("Players").LocalPlayer
local gui = if player then player:FindFirstChildOfClass("PlayerGui") else game:GetService("StarterGui")
local regions, list = {}, {}
for _, group in a.pixels do
	local x,y,r,g,b,n = table.unpack(group)
	local px, py = (x+.5) * size.X / a.width, (y+.5) * size.Y / a.height
	local item = gui and gui:GetGuiObjectsAtPosition(px,py)[1]
	if not item then
		local ray = camera:ViewportPointToRay(px,py)
		local hit = workspace:Raycast(ray.Origin,ray.Direction*5000)
		item = if hit then hit.Instance else camera
	end
	local row = regions[item]
	if not row then
		local label = if item == camera then "background" else item:GetFullName()
		if item:IsA("Part") then label ..= ", shape: " .. item.Shape.Name end
		if item:IsA("TextLabel") or item:IsA("TextBox") or item:IsA("TextButton") then
			label ..= ", text: " .. item.Text
		end
		row = {name=label, count=0, x=0, y=0, rgb=Vector3.zero}
		regions[item] = row
		table.insert(list, row)
	end
	row.count += n
	row.x += x*n
	row.y += y*n
	row.rgb += Vector3.new(r,g,b)*n
end

local function color(rgb)
	local c = Color3.fromRGB(rgb.X,rgb.Y,rgb.Z)
	local h,s,v = c:ToHSV()
	if v < .12 then return "black" end
	if s < .15 then return if v > .85 then "white" else "gray" end
	local hues = {"red","orange","yellow","green","green","green","cyan","blue","blue","purple","magenta","pink"}
	return hues[math.round(h*12)%12+1]
end
table.sort(list, function(x,y) return x.count > y.count end)
local lines, length = {"Viewport, one row per object. Positions from top left in percent."}, 0
for i, row in list do
	local x, y = 100*row.x/row.count/a.width, 100*row.y/row.count/a.height
	local vertical = if y<35 then "upper" elseif y>65 then "lower" else "middle"
	local horizontal = if x<45 then "left" elseif x>55 then "right" else "center"
	local line = string.format("%d. %s, %s, %s %s (x=%.1f, y=%.1f), covers %.2f%%",
		i, row.name, color(row.rgb/row.count), vertical, horizontal, x, y, 100*row.count/a.width/a.height)
	table.insert(lines,line)
	length += #line
	if length > 3200 then table.insert(lines,"Smaller regions omitted.") break end
end
return table.concat(lines, "\n")
