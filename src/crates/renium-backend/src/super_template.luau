-- TelemetryExample only calls the service on explicit activation.
serve("superTemplateEvent", function(request)
	local name = "SuperTemplateExampleButtonClicked"
	local ok, sent = pcall(function()
		return game:GetService("TelemetryService"):LogEvent({
			eventName = name,
			backends = { Enum.TelemetryBackend.EventIngest },
			lastUpdated = { 2026, 11, 18 },
			description = "The user clicked TelemetryExample's button in SuperTemplate.",
			links = "https://roblox.atlassian.net/wiki/spaces/Client/pages/1538701118/RobloxTelemetry+Game+Engine+Telemetry+Roblox",
		}, {
			standardizedFields = { Enum.TelemetryStandardizedField.AddSessionInfo },
			customFields = { source = "TelemetryExample" },
		})
	end)
	if not (ok and sent) then warn("TelemetryService rejected " .. name) end
	reply(request, { SuperTemplateResult = ok and sent == true })
end)
