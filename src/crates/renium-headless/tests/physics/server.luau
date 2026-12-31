-- records the stages the place asks for as soon as a test starts
local job = game:GetService("HttpService"):JSONDecode(script:GetAttribute("Job"))
local suite = require(game:GetService("ReplicatedStorage").Suite)
if job.times then suite.spread(job.want, job.seconds, job.times) else suite.play(job.want, job.seconds, job.plain) end
