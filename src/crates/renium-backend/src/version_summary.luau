-- PlaceVersionHistory/Src/Network/{GetGeneratedNotes,WaitForGeneratedNotes,WaitAndFetchSummary}.
if api.standalone or api.test then return end
local enabled = select(2, pcall(function() return game:GetEngineFeature("PVHGenerateNotes") end)) == true
cloudEvent({pvhGenerate = enabled})
if not enabled then return end

local function flag(name)
    return select(2, pcall(game.DefineFastFlag, game, "PVHGenerateNotes" .. name, false)) == true
end
local quota, noContent, skip404 = flag("QuotaMessage"), flag("204NoContent"), flag("Deprecate404")
local ok, seconds = pcall(game.DefineFastInt, game, "PVHGenerateNotesTimeoutSeconds", 20)
local active, listener, timer
local function stop()
    if active then send(active.request, "null", false) end
    if listener then listener:Disconnect() end
    if timer and timer ~= coroutine.running() then task.cancel(timer) end
    active, listener, timer = nil, nil, nil
end

serve("versionSummary", function(request, args)
    stop()
    if args.token == 0 then return send(request, "null", false) end
    args.request = request
    active = args
    local function finish(reason, notes)
        if active ~= args then return end
        stop()
        cloudEvent({versionSummary = args.token, reason = reason, notes = notes})
    end
    if args.blocked then return finish("Unavailable") end
    local url = "https://apis.roblox.com/place-version-history-summary-api/v1/places/" .. args.place .. "/"
    local function fetch(path, body, accept)
        local started = pcall(function()
            H:RequestInternal({
                Method = body and "POST" or "GET", Url = url .. path, Body = body,
                Headers = {["Content-Type"] = "application/json"},
            }):Start(function(success, response)
                if active ~= args then return end
                if type(response) ~= "table" then return finish("Unavailable") end
                local status, raw = response.StatusCode, response.Body or ""
                if body then
                    if (noContent and status == 204) or (not skip404 and status == 404 and raw:find("No version notes were found to summarize.", 1, true)) then
                        return finish("NoSaveNotes")
                    elseif quota and status == 429 and raw:find("Daily summary quota exceeded.", 1, true) then
                        return finish("QuotaExceeded")
                    end
                end
                local decoded, data = pcall(H.JSONDecode, H, raw)
                if not success or not decoded or type(data) ~= "table" or not pcall(accept, data) then finish("Unavailable") end
            end)
        end)
        if not started then finish("Unavailable") end
    end
    local function result(data)
        assert(type(data.title) == "string" and type(data.summarizedVersionNotes) == "string" and type(data.contributors) == "table")
        for _, user in data.contributors do assert(type(user) == "number") end
        finish(nil, {title = data.title, description = data.summarizedVersionNotes})
    end
    fetch("summarize-versions", args.date and H:JSONEncode({createdDate = args.date}) or "{}", function(data)
        local id = data.operationId
        assert(type(id) == "string")
        listener = game:GetService("NotificationService").RobloxEventReceived:Connect(function(packet)
            if active ~= args or packet.namespace ~= "PlaceVersionHistoryPlugin" then return end
            local parsed, detail = pcall(H.JSONDecode, H, packet.detail)
            if parsed and type(detail) == "table" and detail.operationId == id then
                listener:Disconnect()
                task.cancel(timer)
                listener, timer = nil, nil
                fetch("version-notes-summaries/" .. H:UrlEncode(id), nil, result)
            end
        end)
        timer = task.delay(ok and seconds or 20, finish, "Unavailable")
    end)
end)
