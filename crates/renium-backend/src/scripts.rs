// The Luau that runs in the engine. The shell's tests compile it too: a script that does not
// compile leaves the whole window without answers.
const DEBUGGER: &str = concat!(
    include_str!("json.luau"), "\n",
    include_str!("debugger.luau"), "\nreturn handlers"
);
const TOUR: &str = concat!(include_str!("tour.luau"), "\nreturn handlers");

/// The command bar's chunk in a test DataModel.
const COMMAND: &str = concat!(
    include_str!("json.luau"), "\n",
    include_str!("plugin_flags.luau"), "\n",
    include_str!("command.luau")
);

macro_rules! services {
    ($($extra:expr),*) => {
        concat!(
            include_str!("json.luau"), "\n",
            include_str!("avatar_settings.luau"), "\n",
            include_str!("terrain.luau"), "\n",
            include_str!("asset_import.luau"), "\n",
            include_str!("asset_export.luau"), "\n",
            include_str!("asset_config.luau"), "\n",
            include_str!("controller.luau"), "\n",
            include_str!("store_plugin.luau"), "\n",
            include_str!("localization.luau"), "\n",
            include_str!("plugin_flags.luau"), "\n",
            include_str!("backend.luau"),
            "\n;(function()\n",
            $($extra,)*
            "\nend)();\nreturn handlers"
        )
    };
}

// Engine prompts and settings still apply without the shell's editing tools.
const HEADLESS_SERVICES: &str = services!(
    include_str!("studio_path.luau"),
    "\n",
    include_str!("studio_tools.luau"),
    "\n",
    include_str!("gen3d_mesh.luau"),
    "\n",
    include_str!("generation.luau"),
    "\n",
    include_str!("studio_assets.luau"),
    "\n",
    include_str!("studio_assistant.luau"),
    "\nserve('mcp', function(request, a) reply(request, {Mcp = studioTool(a.name, a.args, event)}) end)\nend)();(function()\n",
    include_str!("dialog.luau"),
    "\nend)();(function()\n",
    include_str!("moderation_dialog.luau"),
    "\nend)();(function()\n",
    include_str!("collaboration_join.luau"),
    "\nend)();(function()\n",
    include_str!("team_changes.luau"),
    "\nend)();(function()\n",
    include_str!("studio_settings.luau")
);

const SERVICES: &str = services!(
    include_str!("explorer_stream.luau"),
    "\nend)();(function()\n",
    include_str!("reimport.luau"),
    "\nend)();(function()\n",
    include_str!("animated_image.luau"),
    "\nend)();(function()\n",
    include_str!("annotations.luau"),
    "\nend)();(function()\n",
    include_str!("annotations_editor.luau"),
    "\nend)();(function()\n",
    include_str!("asset_quality_visuals.luau"),
    "\n",
    include_str!("asset_quality.luau"),
    "\nend)();(function()\n",
    include_str!("nested_package.luau"),
    "\nend)();(function()\n",
    include_str!("creator_config.luau"),
    "\nend)();(function()\n",
    include_str!("footer.luau"),
    "\nend)();(function()\n",
    include_str!("dialog.luau"),
    "\nend)();(function()\n",
    include_str!("moderation_dialog.luau"),
    "\nend)();(function()\n",
    include_str!("collaboration_join.luau"),
    "\nend)();(function()\n",
    include_str!("version_summary.luau"),
    "\nend)();(function()\n",
    include_str!("studio_settings.luau"),
    "\nend)();(function()\n",
    include_str!("text_doc_editor.luau"),
    "\nend)();(function()\n",
    include_str!("modeling.luau"),
    "\nend)();(function()\n",
    include_str!("audio.luau"),
    "\n",
    include_str!("audio_discovery.luau"),
    "\n",
    include_str!("audio_edit.luau"),
    "\n",
    include_str!("audio_curve.luau"),
    "\n",
    include_str!("audio_dynamics.luau"),
    "\n",
    include_str!("audio_player.luau"),
    "\n",
    include_str!("audio_actions.luau"),
    "\n",
    include_str!("audio_equalizer.luau"),
    "\n",
    include_str!("super_template.luau"),
    "\n",
    include_str!("constraint_tool.luau"),
    "\n",
    include_str!("wind_control.luau"),
    "\n",
    include_str!("pivot.luau"),
    "\n",
    include_str!("gen3d_mesh.luau"),
    "\n",
    include_str!("gen3d_export.luau"),
    "\n",
    include_str!("gen3d_jobs.luau"),
    "\n",
    include_str!("gen3d.luau"),
    "\nend)();(function()\n",
    include_str!("animation.luau"),
    "\n",
    include_str!("animation_graph.luau"),
    "\n",
    include_str!("adaptive_animation.luau")
);
