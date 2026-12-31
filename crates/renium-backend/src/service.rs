//! Replies of the Luau services in `backend.luau`: JSON values mirrored as owned types, then
//! sent as wire messages.
use renium_ipc::{
    AccountInfo, AssetItem, AssetKind, Batch, Collaborator, CollaboratorStatus, CompletionItem,
    Diagnostic, DiagnosticSeverity, Draft, Message, NotificationItem, Property, PublishFailure,
    StackFrame, Value,
};
use serde::Deserialize;

#[derive(Deserialize)]
pub enum Out {
    AvatarSettings(serde_json::Value),
    StudioSettings(serde_json::Value),
    SceneChanged,
    TourState(serde_json::Value),
    Modeling(serde_json::Value),
    ModerationDialog(serde_json::Value),
    AudioCurve(renium_ipc::AudioCurve),
    Player {
        id: u64,
        update: renium_ipc::PlayerUpdate,
    },
    Dynamics(renium_ipc::DynamicsData),
    DynamicsPeaks([f32; 3]),
    Equalizer(renium_ipc::EqualizerData),
    AudioSpectrum(Vec<f32>),
    FilterResponse {
        id: u64,
        points: Vec<[f32; 2]>,
    },
    AudioReferences(crate::audio_discovery::Sources),
    Audio {
        peak: f32,
        nodes: Vec<renium_ipc::AudioNode>,
    },
    CreatableClasses {
        classes: Vec<String>,
        settings: renium_ipc::ExplorerDefaults,
    },
    ExplorerDecoration(renium_ipc::ExplorerDecoration),
    ExplorerMenu {
        items: Vec<renium_ipc::ExplorerMenuItem>,
        flags: Vec<String>,
        scope: renium_ipc::ContextSelection,
    },
    ExplorerActivated,
    ExplorerActionsChanged,
    ExplorerServices(Vec<String>),
    GuiLayout {
        viewport: [f32; 2],
        objects: Vec<renium_ipc::GuiObject>,
    },
    GuiHits(Vec<u64>),
    OpenSlice(u64),
    GuiOcclusion(Vec<[u64; 2]>),
    GuiTextEdited(u64),
    EditorChanged(renium_ipc::EditorSource),
    ScriptGone(u64),
    ScriptName(u64, String),
    Tags(String),
    Styles(String),
    Materials(Box<renium_ipc::materials::MaterialCatalog>),
    MaterialPreviewed,
    Generation(renium_ipc::materials::Generation),
    PropertyChoices {
        source: String,
        names: Vec<String>,
        colors: Vec<u32>,
    },
    RibbonCatalog {
        actions: Vec<renium_ipc::RibbonAction>,
        settings: Vec<renium_ipc::RibbonSetting>,
        #[serde(default)]
        states: Vec<renium_ipc::RibbonState>,
    },
    Terrain(String),
    TerrainChanged,
    DeviceState(String),
    PlayerChoices(String),
    ControllerMappings(String),
    InputModel(String),
    AssetResult,
    ExportProgress(f32),
    ImportProgress(f64),
    AnimationExportRequested(bool),
    AssetVersionTypes(Vec<String>),
    AnimatedImageImporter {
        menu: bool,
        open: bool,
    },
    AutoReimport(u64),
    DevAssetExport(bool),
    SuperTemplateResult(bool),
    Gen3d(String),
    Footer(serde_json::Value),
    /// DialogManagerUIBridge state, published from the standalone session.
    DialogState(String),
    LegacyChatDeprecation(bool, String),
    /// CancellableDialog's MainPlugin state.
    CancellableDialog(serde_json::Value),
    AssetConfig(String),
    Color3Args(String),
    Localization(serde_json::Value),
    Mcp(serde_json::Value),
    UpdateStatus(String, bool),
    AssetImported(String),
    Committed,
    Animation(String),
    PluginManagement(String),
    RibbonLayout(String),
    Fault(String),
    WindowTitle(String),
    Accounts {
        active: Option<Account>,
        saved: Vec<Account>,
    },
    Notifications {
        unread_count: u32,
        items: Vec<Note>,
    },
    Toolbox {
        next: Option<String>,
        total: u64,
        items: Vec<Asset>,
    },
    Inserted {
        asset_id: u64,
        ids: Vec<u64>,
    },
    RawSource(u64, String, String, String),
    RawSourceStream(u64),
    /// A script's name and the length of its text, which its draft's follows.
    ScriptDiff(String, usize),
    RawSourceDone,
    ScriptRows(Vec<renium_ipc::ScriptRow>),
    ScriptSelection(u64, [u32; 4]),
    ScriptLocked(u64, bool),
    /// The place in another script where a name is declared.
    ScriptDeclaration(u64, u32, u32),
    BreakpointDetails(renium_ipc::BreakpointDetails),
    ScriptIndex {
        paths: Vec<(u64, String, String, u32)>,
        limit: usize,
        live: bool,
    },
    Completions(Vec<CompletionItem>),
    Diagnostics {
        id: u64,
        items: Vec<Diag>,
    },
    Breakpoint {
        id: u64,
        line: u32,
        enabled: bool,
    },
    Debug {
        paused: bool,
        script_id: Option<u64>,
        line: u32,
        stack: Vec<Frame>,
        #[serde(default)]
        exception: Option<String>,
    },
    /// Switch to this saved account: Studio's relaunch answers.
    Switch(u64),
    /// An HTTP status; `send` passes the body raw.
    Cloud(u16),
    CloudEvent(String),
    CloudBindings {
        connection: String,
        access: bool,
        history: bool,
    },
    SlicePixels(renium_ipc::SliceSource),
    ActionIcon {
        uri: String,
        size: [u32; 2],
    },
    SceneSnapshot,
    FlagSnapshot,
    CanEditFlags(bool),
    StudioTheme(String),
    FlagsSaved(bool),
    CollectionScript {
        id: u64,
        line: u32,
    },
    CloudState {
        universe_id: u64,
        place_id: u64,
        place_version: u32,
        creator_id: u64,
        creator_is_group: bool,
        team_create: bool,
        /// Its session ended by itself, and the place still stands there.
        lost: bool,
    },
    SavingVersion,
    SavedVersion(bool),
    Published {
        universe_id: u64,
        failure: PublishFailure,
        message: String,
    },
    UploadAsked(bool),
    Collaborators(Vec<Collab>),
    Drafts(Vec<Draft>),
    DraftsFound,
    /// M9: see `plugins.rs`.
    Plugin(crate::plugins::Out),
}

#[derive(Deserialize)]
pub struct Collab {
    user_id: u64,
    username: String,
    color: [u8; 3],
    status: CollaboratorStatus,
    idle: bool,
}

#[derive(Deserialize)]
pub struct Account {
    user_id: u64,
    username: String,
    display_name: String,
    avatar_url: String,
}

#[derive(Deserialize)]
pub struct Note {
    id: String,
    title: String,
    body: String,
    timestamp_ms: u64,
    read: bool,
    category: String,
}

#[derive(Deserialize)]
pub struct Asset {
    asset_id: u64,
    name: String,
    creator: String,
    creator_id: Option<renium_ipc::ToolboxCreator>,
    creator_verified: bool,
    description: Option<String>,
    genres: Option<String>,
    kind: AssetKind,
    price_robux: Option<u32>,
    vote_up: u32,
    vote_down: u32,
    thumbnail_url: String,
    updated: String,
    created: String,
}

#[derive(Deserialize)]
pub struct Diag {
    line: u32,
    col: u32,
    end_line: u32,
    end_col: u32,
    severity: DiagnosticSeverity,
    message: String,
}

#[derive(Deserialize)]
pub struct Frame {
    script_id: Option<u64>,
    name: String,
    line: u32,
}

/// Import trees, preview geometry and export reports may span several wire pages.
pub fn asset_result(request: u64, bytes: &[u8]) {
    let mut pages = bytes.chunks(renium_ipc::MAX_PAYLOAD - 256).peekable();
    while let Some(data) = pages.next() {
        crate::luau::reply(
            request,
            Message::AssetResult {
                data,
                last: pages.peek().is_none(),
            },
        );
    }
}

/// Send `out` as the wire reply to `request`.
pub fn send(request: u64, out: &Out) {
    let reply = |m| crate::luau::reply(request, m);
    match out {
        Out::AssetImported(result) => asset_result(request, result.as_bytes()),
        Out::ExportProgress(value) => reply(Message::ExportProgress(*value)),
        Out::ImportProgress(value) => reply(Message::ImportProgress(*value)),
        Out::AnimationExportRequested(show) => reply(Message::AnimationExportRequested(*show)),
        Out::AssetVersionTypes(types) => reply(Message::AssetVersionTypes(types.clone())),
        Out::AnimatedImageImporter { menu, open } => reply(Message::AnimatedImageImporter {
            menu: *menu,
            open: *open,
        }),
        Out::AutoReimport(id) => reply(Message::AutoReimport(*id)),
        Out::DevAssetExport(on) => reply(Message::DevAssetExport(*on)),
        Out::Gen3d(data) => reply(Message::Gen3d(data)),
        Out::Footer(data) => reply(Message::Footer(&data.to_string())),
        Out::SuperTemplateResult(ok) => reply(Message::SuperTemplateResult(*ok)),
        Out::DialogState(state) => {
            crate::luau::dialog_published(state);
            reply(Message::DialogState(state))
        }
        Out::LegacyChatDeprecation(custom, locale) => {
            reply(Message::LegacyChatDeprecation(*custom, locale))
        }
        Out::CancellableDialog(state) => {
            crate::luau::opening_progress(
                state["enabled"] == true,
                state["cancelButtonEnabled"] == false,
            );
            let state = state.to_string();
            crate::trace::line(format_args!("cancellable dialog: {state}"));
            reply(Message::CancellableDialog(&state))
        }
        Out::AssetConfig(job) => reply(Message::AssetConfig(job)),
        Out::Color3Args(values) => reply(Message::Color3Args(values)),
        Out::Localization(state) => reply(Message::Localization(&state.to_string())),
        Out::Mcp(state) => reply(Message::Mcp(&state.to_string())),
        Out::UpdateStatus(state, auto) => reply(Message::UpdateStatus(state, *auto)),
        Out::AudioReferences(sources) => sources.send(request),
        Out::AudioCurve(curve) => reply(Message::AudioCurve(curve.clone())),
        Out::Player { id, update } => reply(Message::Player {
            id: *id,
            update: update.clone(),
        }),
        Out::Dynamics(data) => reply(Message::Dynamics(data.clone())),
        Out::DynamicsPeaks(peaks) => reply(Message::DynamicsPeaks(*peaks)),
        Out::Equalizer(data) => reply(Message::Equalizer(data.clone())),
        Out::AudioSpectrum(data) => reply(Message::AudioSpectrum(data.clone())),
        Out::FilterResponse { id, points } => reply(Message::FilterResponse {
            id: *id,
            points: points.clone(),
        }),
        Out::Audio { peak, nodes } => reply(Message::AudioFrame {
            peak: *peak,
            nodes: nodes.as_slice().into(),
        }),
        Out::AvatarSettings(state) => reply(Message::AvatarSettingsState(&state.to_string())),
        Out::StudioSettings(state) => reply(Message::StudioSettingsState(&state.to_string())),
        Out::SceneChanged => reply(Message::SceneChanged),
        Out::TourState(state) => reply(Message::TourState(&state.to_string())),
        Out::PropertyChoices {
            source,
            names,
            colors,
        } => reply(Message::PropertyChoices {
            source: source.clone(),
            names: names.clone(),
            colors: colors.clone(),
        }),
        Out::GuiLayout { viewport, objects } => reply(Message::GuiLayout {
            viewport: *viewport,
            objects: objects.as_slice().into(),
        }),
        Out::GuiHits(ids) => reply(Message::GuiHits(ids.as_slice().into())),
        Out::OpenSlice(id) => reply(Message::OpenSlice(*id)),
        Out::GuiOcclusion(masks) => reply(Message::GuiOcclusion(masks.as_slice().into())),
        Out::GuiTextEdited(id) => reply(Message::GuiTextEdited(*id)),
        Out::EditorChanged(source) => reply(Message::EditorChanged(*source)),
        Out::ScriptGone(id) => reply(Message::ScriptGone(*id)),
        Out::ScriptDeclaration(id, line, col) => reply(Message::ScriptDeclaration {
            id: *id,
            line: *line,
            col: *col,
            link: "",
        }),
        Out::ScriptName(id, name) => {
            reply(Message::PropertiesChanged(Batch::Borrowed(&[Property {
                id: *id,
                name: "Name",
                value: Value::Text(name),
            }])))
        }
        Out::Tags(data) | Out::Styles(data) => {
            // A world view can include thousands of CFrames. Split before framing.
            let mut chunks = data.as_bytes().chunks(renium_ipc::MAX_PAYLOAD - 256);
            while let Some(bytes) = chunks.next() {
                let last = chunks.len() == 0;
                reply(if matches!(out, Out::Styles(_)) {
                    Message::Styles { bytes, last }
                } else {
                    Message::Tags { bytes, last }
                });
            }
        }
        Out::CreatableClasses { classes, settings } => {
            let names: Vec<_> = classes.iter().map(String::as_str).collect();
            reply(Message::CreatableClasses(names.as_slice().into()));
            reply(Message::ExplorerSettings(settings.clone()));
        }
        Out::ExplorerDecoration(value) => reply(Message::ExplorerDecoration(value.clone())),
        Out::ExplorerMenu {
            items,
            flags,
            scope,
        } => {
            if crate::trace::enabled() {
                let state: Vec<_> = items
                    .iter()
                    .map(|i| format!("{}={}", i.action, i.enabled))
                    .collect();
                crate::trace::line(format_args!("explorer menu: {}", state.join(" ")));
            }
            reply(Message::ExplorerMenu {
                items: items.as_slice().into(),
                flags: flags.clone(),
                scope: *scope,
            })
        }
        Out::ExplorerActivated => {
            crate::trace::line(format_args!("explorer action {request} done"));
            reply(Message::TransactionCommitted)
        }
        Out::ExplorerActionsChanged => {
            crate::trace::line(format_args!("explorer actions changed"));
            reply(Message::ExplorerActionsChanged)
        }
        Out::ExplorerServices(names) => reply(Message::ExplorerServices(names.clone())),
        Out::RibbonCatalog {
            actions,
            settings,
            states,
        } => reply(Message::RibbonCatalog {
            actions: actions.as_slice().into(),
            settings: settings.as_slice().into(),
            states: states.as_slice().into(),
        }),
        Out::Plugin(p) => crate::plugins::send(request, p),
        Out::Materials(catalog) => reply(Message::Materials(catalog.clone())),
        Out::MaterialPreviewed => reply(Message::MaterialPreviewed),
        Out::Generation(result) => reply(Message::Generation(result.clone())),
        Out::Modeling(state) => reply(Message::ModelingState(&state.to_string())),
        Out::ModerationDialog(state) => reply(Message::ModerationDialog(&state.to_string())),
        Out::Terrain(result) => reply(Message::TerrainResult(result)),
        Out::Committed | Out::TerrainChanged => reply(Message::TransactionCommitted),
        Out::DeviceState(data) => reply(Message::DeviceState(data)),
        Out::PlayerChoices(data) => reply(Message::PlayerChoices(data)),
        Out::ControllerMappings(data) => reply(Message::ControllerMappings(data)),
        Out::InputModel(data) => reply(Message::InputModel(data)),
        Out::ScriptLocked(id, locked) => reply(Message::ScriptLocked(*id, *locked)),
        Out::ScriptSelection(id, span) => reply(Message::ScriptSelection(*id, *span, [0; 2])),
        Out::ScriptRows(rows) => reply(Message::ScriptRows(rows.as_slice().into())),
        Out::ScriptIndex {
            paths: items,
            limit,
            live,
        } => {
            let paths: Vec<_> = items
                .iter()
                .map(|(id, path, class, name)| (*id, path.as_str(), class.as_str(), *name))
                .collect();
            let mut start = 0;
            let mut bytes = 0;
            for (i, (_, path, class, _)) in paths.iter().enumerate() {
                bytes += path.len() + class.len() + 32;
                if bytes > renium_ipc::MAX_PAYLOAD / 2 {
                    reply(Message::ScriptIndex {
                        paths: paths[start..i].into(),
                        limit: *limit,
                        live: *live,
                        last: false,
                    });
                    start = i;
                    bytes = path.len() + class.len() + 32;
                }
            }
            reply(Message::ScriptIndex {
                paths: paths[start..].into(),
                limit: *limit,
                live: *live,
                last: true,
            });
        }
        Out::Animation(json) => reply(Message::Animation { json }),
        Out::PluginManagement(json) => reply(Message::PluginManagement { json }),
        Out::RibbonLayout(json) => reply(Message::RibbonLayout { json }),
        &Out::CanEditFlags(allowed) => reply(Message::CanEditFlags {
            allowed,
            open: request != 0 && crate::luau::take_flag_preinit() && allowed,
        }),
        Out::StudioTheme(name) => reply(Message::StudioTheme(name)),
        &Out::FlagsSaved(b) => reply(Message::FlagsSaved(b)),
        &Out::CollectionScript { id, line } => reply(Message::CollectionScript { id, line }),
        Out::Fault(detail) => crate::luau::log::failed(request, detail),
        Out::WindowTitle(title) => {
            crate::luau::titled(title);
            reply(Message::WindowTitle(title.clone()));
        }
        Out::Accounts { active, saved } => {
            fn wire(a: &Account) -> AccountInfo<'_> {
                AccountInfo {
                    user_id: a.user_id,
                    username: &a.username,
                    display_name: &a.display_name,
                    avatar_url: &a.avatar_url,
                }
            }
            let saved: Vec<_> = saved.iter().map(wire).collect();
            reply(Message::AccountsState {
                active: active.as_ref().map(wire),
                saved: Batch::Borrowed(&saved),
            })
        }
        Out::Notifications {
            unread_count,
            items,
        } => {
            let items: Vec<_> = items
                .iter()
                .map(|n| NotificationItem {
                    id: &n.id,
                    title: &n.title,
                    body: &n.body,
                    timestamp_ms: n.timestamp_ms,
                    read: n.read,
                    category: &n.category,
                })
                .collect();
            reply(Message::Notifications {
                unread_count: *unread_count,
                items: Batch::Borrowed(&items),
            })
        }
        Out::Toolbox { next, total, items } => {
            let items: Vec<_> = items
                .iter()
                .map(|a| AssetItem {
                    asset_id: a.asset_id,
                    name: &a.name,
                    creator: &a.creator,
                    creator_id: a.creator_id,
                    creator_verified: a.creator_verified,
                    description: a.description.as_deref(),
                    genres: a.genres.as_deref(),
                    kind: a.kind,
                    price_robux: a.price_robux,
                    vote_up: a.vote_up,
                    vote_down: a.vote_down,
                    thumbnail_url: &a.thumbnail_url,
                    updated: &a.updated,
                    created: &a.created,
                })
                .collect();
            reply(Message::ToolboxResults {
                next: next.as_deref(),
                total: *total,
                items: Batch::Borrowed(&items),
            })
        }
        Out::Inserted { asset_id, ids } => reply(Message::AssetInserted {
            asset_id: *asset_id,
            ids: Batch::Borrowed(ids),
        }),
        Out::Completions(items) => reply(Message::Completions {
            items: items.clone(),
            exact: false,
        }),
        Out::Diagnostics { id, items } => {
            let items: Vec<_> = items
                .iter()
                .map(|d| Diagnostic {
                    line: d.line,
                    col: d.col,
                    end_line: d.end_line,
                    end_col: d.end_col,
                    severity: d.severity,
                    message: &d.message,
                })
                .collect();
            reply(Message::Diagnostics {
                id: *id,
                items: Batch::Borrowed(&items),
            })
        }
        Out::BreakpointDetails(point) => reply(Message::BreakpointDetails(point.clone())),
        Out::Breakpoint { id, line, enabled } => reply(Message::BreakpointChanged {
            id: *id,
            line: *line,
            enabled: *enabled,
        }),
        Out::Debug {
            paused,
            script_id,
            line,
            stack,
            exception,
        } => {
            let stack: Vec<_> = stack
                .iter()
                .map(|f| StackFrame {
                    script_id: f.script_id,
                    name: &f.name,
                    line: f.line,
                })
                .collect();
            let stands = *paused && !stack.is_empty();
            if stands {
                crate::luau::on_stands();
            }
            crate::luau::set_debug_stopped(stands);
            reply(Message::DebugStateChanged {
                paused: *paused,
                script_id: *script_id,
                line: *line,
                stack: Batch::Borrowed(&stack),
                exception: exception.as_deref(),
            })
        }
        Out::Switch(user_id) => crate::launch::account(
            request,
            format!("switchUserUserId={user_id}"),
            Some(*user_id),
        ),
        // `lua_send` answers with the body.
        Out::Cloud(_)
        | Out::SlicePixels(_)
        | Out::ActionIcon { .. }
        | Out::SceneSnapshot
        | Out::FlagSnapshot
        | Out::AssetResult
        | Out::RawSource(..)
        | Out::RawSourceStream(_)
        | Out::ScriptDiff(..)
        | Out::RawSourceDone => {
            unreachable!()
        }
        Out::CloudEvent(data) => reply(Message::CloudResponse {
            status: 200,
            body: data.as_bytes(),
        }),
        Out::CloudBindings {
            connection,
            access,
            history,
        } => crate::trace::line(format_args!(
            "cloud: ConnectionIndicator={connection} AssetAccess={access} PlaceVersionHistory={history}"
        )),
        &Out::CloudState {
            universe_id,
            place_id,
            place_version,
            creator_id,
            creator_is_group,
            team_create,
            lost,
        } => {
            crate::luau::PLACE_ID.store(place_id, std::sync::atomic::Ordering::Relaxed);
            crate::luau::ALONE.store(!team_create, std::sync::atomic::Ordering::Relaxed);
            crate::trace::line(format_args!(
                "cloud: state {universe_id} {place_id} v{place_version} team {team_create}"
            ));
            let state = Message::CloudState {
                universe_id,
                place_id,
                place_version,
                creator_id,
                creator_is_group,
                team_create,
            };
            if lost {
                // Studio writes a recovery copy now, which can be the only one with the last changes.
                crate::worker::after_test(move || {
                    crate::worker::once_saved(move || crate::luau::reply(request, state))
                });
            } else {
                reply(state)
            }
        }
        Out::SavingVersion => crate::luau::publishing(false),
        Out::SavedVersion(done) => crate::luau::publish_ended(*done),
        Out::Published {
            universe_id,
            failure,
            message,
        } => crate::luau::uploaded(request, *failure, *universe_id, message.clone()),
        Out::UploadAsked(publish) => {
            crate::luau::close_kept();
            reply(Message::UploadAsked(*publish))
        }
        Out::Collaborators(list) => {
            let list: Vec<_> = list
                .iter()
                .map(|c| Collaborator {
                    user_id: c.user_id,
                    username: &c.username,
                    color: c.color,
                    status: c.status,
                    idle: c.idle,
                })
                .collect();
            reply(Message::Collaborators(Batch::Borrowed(&list)))
        }
        Out::DraftsFound => reply(Message::DraftChanged(0, 0, None, "")),
        Out::Drafts(list) => reply(Message::Drafts(Batch::Borrowed(list))),
    }
}
