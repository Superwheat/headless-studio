# Headless Studio guides

## rbx-docs-search

Use `http_get` on `https://create.roblox.com/docs/llms.txt` with a query for the topic.
For an engine class, try `https://create.roblox.com/docs/reference/engine/classes/Part.md`
with the actual class name. Search for the member first, then set `return_full` to true
to check security, thread safety, deprecations, defaults and examples. Link the reader
to the corresponding Creator Hub URL without the final `.md`.

## rbx-debug

Use `script_grep` to find the failing call and `script_read` for nearby lines.
Run the smallest reproduction with `execute_luau` on the side where the failure occurs.
Wrap it in `xpcall(function() ... end, debug.traceback)` and return the success flag and
trace. Match frames to the numbered source. Compare Client and Server values to distinguish
replication timing from a bad local value. Read `get_console_output` after asynchronous work
and repeat the reproduction after the fix.

## rbx-device-simulator-lua

In Client, call `local d = game:GetService("StudioDeviceSimulatorService") return d:GetDeviceListAsync()`.
Pick an ID from that list. Apply it with `d:SetDeviceAsync("iphone_16")`, substituting the chosen ID.
Read `workspace.CurrentCamera.ViewportSize` and the target GUI's absolute bounds.
Capture the screen and drive an actual button via `user_mouse_input`. Check the resulting
state before moving on. Stop the playtest afterwards to reset the simulated device.

## rbx-unit-test

Look for existing spec modules, test runners and setup hooks with `script_search`.
Use the project's runner and its expected data model when present. For an isolated
ModuleScript in a playtest, require it on the correct side, call its public API and
assert both the expected return value and side effects. Include the failing input in
the assertion. Remove fixtures and disconnect listeners on failure too. Restart the
playtest between source revisions to clear the require cache.

## rbx-perf-profiling

Reproduce the same action after warming assets. Keep the viewport, camera and graphics
settings constant. Collect frame intervals from RunService.Heartbeat and compare median
and high-percentile timings against idle. Bracket suspected work with
`debug.profilebegin("label")` and `debug.profileend()`. Inspect a MicroProfiler capture
from the same action when available. Change one item, repeat the run and report the
timings alongside the conditions.

## rbx-scene-analysis

Start with `search_game_tree` at depth one and inspect large subtrees separately.
On each side, measure `game:GetService("Stats"):GetTotalMemoryUsageMb()` before and
after a repeatable action. Compare class counts and memory after removing the fixtures
and giving the engine time to clean up. Check persistent growth for unparented objects,
active event connections and references held by tables. Use `http_get` to check current
SceneAnalysisService methods and permissions before relying on them.

## rbx-network-simulator

Use a server test with distinct clients to compare the same action under different
network conditions. Inspect the active Studio build's network simulator settings first.
Record the baseline and restore it after the run. Give each action an ID and log when
the server accepts it and when each client sees the result. Check duplicates, reordering,
retries and reconciliation. Use server-observed state for authoritative decisions.

## rbx-configs-experimentation

Read the published config schema, defaults and targeting rules first. Consult the current
ConfigService reference via `http_get`. Fetch a snapshot on the server and keep a local
default for a missing key or failed fetch. Validate the value's type and range before
use. Handle refreshes at a consistent point in play. Exercise both variants and a failed
fetch, and log each exposure once per assignment.

## rbx-instrument-analytics

Inventory AnalyticsService calls with `script_grep`. Map each to the server action that
confirms it. Count purchases only after receipt handling succeeds. Record economy events
with currency, amount, balance and source or sink. Use a stable session ID and increasing
steps for a funnel. Test duplicate requests and retries with a recorder in a private
fixture. Keep user text and personal data out of event fields.

## rbx-open-cloud-usage

Call `get_permissions` for the open experience. Look up the current Cloud endpoint in
`https://create.roblox.com/docs/cloud/llms.txt` using `http_get`. Check method, resource IDs,
required scopes, body and pagination. Start with a read and follow the returned cursor.
Use `open_cloud_invoke` only for the requested resource. For a change, verify the affected
object afterwards and avoid repeating a write on an ambiguous response.

## rbx-permissions

Confirm the selected `studio_id`, open place and universe. Compare the required scope and
method in the Cloud reference with `get_permissions`. Distinguish a missing Studio grant
from a creator or group permission. For uploads, check the approved folder. For in-game
HTTP requests, check the experience's HTTP setting and any domain restriction.
When requests and forms are available, use `request_permission_change` with a reason for
the smallest necessary change. Never repeat a declined request. Otherwise report the
missing permission to the caller. Keep authentication in Studio.

## rbx-import-asset

Check units, pivot, transforms, material slots and texture references in the source.
Use `http_get` to find the current Cloud Assets upload specification. Check the creator
and approved directory before invoking a multipart upload with `open_cloud_invoke`.
Poll the operation until it returns an asset ID or error. Pass the ID to `insert_asset`,
then inspect bounds, collision, appearance and any imported scripts before testing.

## rbx-create-skill

Choose a short unique lowercase name without the reserved `rbx-` prefix. Write a
description that distinguishes when to use the skill. In the body, give concrete inputs,
steps, expected results and a way to check failure. Avoid project secrets and personal
data. Use `create_skill` with `skill_name`, `skill_description` and `skill_body`. For an
existing skill use `edit_skill` with only the fields to change. Check
`list_roblox_skills` and retrieve it by name with `get_roblox_skill`.

## rbx-plugins

Build and test Studio plugins in a separate place. Read the Plugin and PluginToolbar
API references with `http_get`. Test opening and closing each widget and reloading the
plugin. Disconnect events on unload and wrap edits in ChangeHistoryService recordings.
Verify that undo restores the selection and edited instances before publishing.

## rbx-server-authority

Use the Server Authority guide to check prerequisites for the current engine.
Audit code that writes simulation state and move gameplay decisions to the server.
Keep predicted simulation deterministic and avoid repeating effects on resimulation.
Test a server and multiple clients with latency, looking for corrections and desync.

## rbx-ugc-validation

Validate avatar items against the current Creator Hub specifications before upload.
Inspect the selected model, attachment names, mesh sizes, textures, rig and cages.
Run Studio's validation for the intended asset type and fix each reported instance
before repeating the check. Upload validation and moderation are separate steps.

## rbx-generate-animation

Check the target rig and its joints before starting. Use `generate_animation` with
a description of one motion or the existing R6 animation ID. Use the duration and
rig fields shown in `tools/list`. For a background job, pass its ID to
`wait_job_finished` until it completes. Check the created clip on the intended
R15 rig and look for root drift, foot sliding and discontinuities at the loop point.
