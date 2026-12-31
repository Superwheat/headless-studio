//! DeveloperStorybook's explicit edit-session commands. Keep package
//! loading and yielding TestEZ/installer calls on the engine task stack.
use super::*;
use renium_ipc::emulation::{StoryCommand, StoryObject};

const LOAD: &str = r#"
local done, id, story, book = ...
local asset
local ok, result = pcall(function()
    asset = game:GetService("InsertService"):LoadLocalAsset("rbxasset://models/DeveloperStorybook/Runtime.rbxm")
    local main = asset:FindFirstChild("DeveloperStorybook") or asset
    if story then
        local loader = require(main.Packages.TestLoader).ModuleLoader
        local tests = loader:load(main.Packages.Dev.TestEZ)
        local config = require(book)
        local roots = if config.mapTests then config:mapTests(story) else {story.Parent}
        tests.TestBootstrap:run(roots, tests.Reporters.TextReporter)
    else
        local util = main.Src.Util
        local install, demote = require(util.installStorybookEmbed), require(util.demoteScripts)
        demote(install(workspace))
        return true
    end
end)
if asset then asset:Destroy() end
done(id, ok, result)
"#;

unsafe extern "C-unwind" fn done(l: L) -> c_int {
    let s = S(l);
    let result = if unsafe { (api().toboolean)(l, 2) } != 0 {
        Ok((s.kind(3) == T_BOOLEAN).then_some(true))
    } else {
        Err(s.text(3).unwrap_or_default())
    };
    emit(s.number(1) as u64, Update::Storybook(result));
    0
}

pub(super) fn apply(s: S, request: u64, action: &StoryCommand) -> Option<Update> {
    match action {
        StoryCommand::Embed(false) => {
            for (service, name) in [
                (c"Workspace", "RunStorybook"),
                (c"StarterGui", "StorybookSplash"),
            ] {
                let item = find(s, s.service(service), name);
                if s.kind(item) != T_NIL {
                    s.method(item, c"Destroy", 0, |_| 0);
                }
            }
            Some(Update::Storybook(Ok(Some(false))))
        }
        StoryCommand::Explore(parts) => {
            explore(s, parts);
            Some(Update::Storybook(Ok(None)))
        }
        StoryCommand::Embed(true) | StoryCommand::RunTests { .. } => {
            let scripts = if let StoryCommand::RunTests { story, book } = action {
                let objs = s.field(REGISTRY, c"renium.objs");
                Some([story, book].map(|id| instance_with(s, objs, *id)))
            } else {
                None
            };
            s.call_global(c"task", c"spawn", 0, |s| {
                compiled(s, LOAD);
                unsafe { (api().pushcclosurek)(s.0, done, c"story".as_ptr(), 0, std::ptr::null()) };
                s.int(request as i64);
                if let Some([story, book]) = scripts {
                    s.dup(story);
                    s.dup(book);
                    5
                } else {
                    3
                }
            });
            None
        }
    }
}

// GPUI mounts do not have DataModel pointers. Mirror only the selected
// host tree for SelectionService, never parent the copy into the place.
fn explore(s: S, parts: &[StoryObject]) {
    let a = api();
    let root = avatar::named(s, "Frame", "Story");
    unsafe { (a.createtable)(s.0, 0, 0) };
    let nodes = s.top();
    for (i, p) in parts.iter().enumerate() {
        let class = if p.button {
            "TextButton"
        } else if p.text.is_some() {
            "TextLabel"
        } else {
            "Frame"
        };
        let item = avatar::named(s, class, &p.name);
        let color = |field, rgb: u32| {
            s.call_global(c"Color3", c"fromRGB", 1, |s| {
                for shift in [16, 8, 0] {
                    s.int(((rgb >> shift) & 255) as i64);
                }
                3
            });
            s.set(item, field);
        };
        color(c"BackgroundColor3", p.style.background);
        s.num(p.style.transparency as f64);
        s.set(item, c"BackgroundTransparency");
        unsafe { (a.pushboolean)(s.0, p.style.visible.into()) };
        s.set(item, c"Visible");
        if let Some(text) = &p.text {
            s.str(text);
            s.set(item, c"Text");
            color(c"TextColor3", p.style.ink);
            s.num(p.style.font as f64);
            s.set(item, c"TextSize");
        }
        for (field, ([x, y], scale)) in [(c"Size", p.size), (c"Position", p.position)] {
            s.call_global(
                c"UDim2",
                if scale { c"fromScale" } else { c"fromOffset" },
                1,
                |s| {
                    s.num(x as f64);
                    s.num(y as f64);
                    2
                },
            );
            s.set(item, field);
        }
        if p.parent == 0 {
            s.dup(root);
        } else {
            unsafe { (a.rawgeti)(s.0, nodes, p.parent as c_int) };
        }
        s.set(item, c"Parent");
        s.int(i as i64 + 1);
        s.dup(item);
        unsafe { (a.rawset)(s.0, nodes) };
        s.truncate(nodes);
    }
    s.method(s.service(c"Selection"), c"Set", 0, |s| {
        unsafe { (a.createtable)(s.0, 1, 0) };
        let list = s.top();
        s.int(1);
        s.dup(root);
        unsafe { (a.rawset)(s.0, list) };
        1
    });
}
