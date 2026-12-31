use renium_ipc::*;

fn frame(message: Message<'_>) -> Frame<'_> {
    Frame {
        request: 1,
        document: 2,
        revision: 3,
        message,
    }
}

fn hello(capabilities: u64) -> Hello {
    Hello {
        version: VERSION,
        capabilities,
        release_sha256: [42; 32],
    }
}

#[test]
fn handshake_requires_matching_release_version_and_features() {
    let local = hello(Hello::EDIT | Hello::DXGI);
    let mut peer = hello(Hello::EDIT | Hello::PLAY);
    assert_eq!(local.negotiate(&peer, Hello::EDIT), Ok(Hello::EDIT));
    assert_eq!(local.negotiate(&peer, Hello::DXGI), Err(Error::Capability));
    peer.release_sha256[31] ^= 1;
    assert_eq!(local.negotiate(&peer, 0), Err(Error::Release));
    peer.version += 1;
    assert_eq!(local.negotiate(&peer, 0), Err(Error::Version));
}

#[test]
fn fragmented_and_coalesced_frames_borrow_the_input() {
    let first = frame(Message::OpenDocument {
        path: "場所.rbxl"
    });
    let second = frame(Message::Shutdown);
    let mut buf = [0; 128];
    let len = encode(&first, &mut buf).unwrap().len();
    for end in 0..len {
        assert_eq!(decode(&buf[..end]), Ok(None));
    }
    let next = encode(&second, &mut buf[len..]).unwrap().len();
    let (decoded, consumed) = decode(&buf).unwrap().unwrap();
    assert_eq!(decoded, first);
    assert_eq!(consumed, len);
    let Message::OpenDocument { path } = decoded.message else {
        unreachable!()
    };
    assert!(buf[..len].as_ptr_range().contains(&path.as_ptr()));
    assert_eq!(decode(&buf[len..]), Ok(Some((second, next))));
}

#[test]
fn corrupt_lengths_tags_and_trailing_bytes_are_rejected() {
    assert_eq!(decode(&u32::MAX.to_le_bytes()), Err(Error::TooLarge));
    assert_eq!(decode(&[0; 4]), Err(Error::Malformed));
    assert_eq!(
        decode(&[5, 0, 0, 0, 1, 2, 3, 0xff, 0x0f]),
        Err(Error::Malformed)
    );
    assert_eq!(decode(&[5, 0, 0, 0, 1, 2, 3, 5, 0]), Err(Error::Malformed));
    let undo = frame(Message::Undo);
    assert_eq!(encode(&undo, &mut [0; 7]), Err(Error::BufferTooSmall));
    assert_eq!(
        encode(&undo, &mut [0; 8]).unwrap(),
        &[4, 0, 0, 0, 1, 2, 3, 5]
    );
    let path = "x".repeat(MAX_PAYLOAD);
    assert_eq!(
        encode(
            &frame(Message::OpenDocument { path: &path }),
            &mut vec![0; MAX_PAYLOAD + 32]
        ),
        Err(Error::TooLarge)
    );
}

#[test]
fn tags_and_payloads_round_trip() {
    use Message::*;
    let property = || Property {
        id: u64::MAX,
        name: "Position",
        value: Value::Vector3([1.0, -2.0, 3.0]),
    };
    let part = || Instance {
        id: 2,
        parent: 1,
        index: 0,
        class: "Part",
        name: "道路",
        has_children: true,
    };
    let edits = [
        Edit::Set(property()),
        Edit::Move {
            id: 2,
            parent: 3,
            index: 4,
        },
    ];
    let parts = [part()];
    let properties = [property()];
    let messages = [
        Hello(hello(7)),
        OpenDocument { path: "a" },
        QueryChildren {
            parent: 1,
            cursor: 9,
        },
        QueryProperties { id: 2, cursor: 0 },
        ApplyTransaction {
            label: "Move",
            edits: edits.as_slice().into(),
        },
        Undo,
        Redo,
        SetCamera {
            timestamp_ns: 9_876_543_210,
            transform: [0.25; 12],
            vertical_fov: 70.0,
            focus_position: [3., 4., 5.],
        },
        RequestFrame {
            width: 1920,
            height: 1080,
            scale: 1.25,
        },
        SaveDocument { save_as: true },
        StartPlay(PlayMode::Server { clients: 4 }),
        StopPlay,
        Shutdown,
        DocumentOpened { root: 1 },
        InstancesAdded(parts.as_slice().into()),
        InstancesRemoved(vec![1, 128, u64::MAX].into()),
        PropertiesChanged(properties.as_slice().into()),
        TransactionCommitted,
        TransactionRejected { reason: "stale" },
        FrameReady {
            sequence: 10,
            surface: Surface {
                generation: 2,
                receiver_handle: Some(1 << 42),
                adapter_luid: u64::MAX,
                width: 300,
                height: 200,
                dxgi_format: 87,
                acquire_key: 1,
                release_key: 2,
            },
        },
        PlayStateChanged(PlayState::Running(PlayMode::Solo)),
        PlayMouseLock {
            locked: true,
            by_rmb: true,
        },
        BackendFault {
            code: 404,
            detail: "missing",
        },
        Children {
            next: Some(7),
            items: parts.as_slice().into(),
        },
        Properties {
            next: None,
            items: properties.as_slice().into(),
        },
        DocumentSaved { path: "a.rbxl" },
    ];
    let mut buffers = messages.each_ref().map(|_| [0; 256]);
    for (tag, (message, buf)) in messages.into_iter().zip(&mut buffers).enumerate() {
        let expected = frame(message);
        let wire = encode(&expected, buf).unwrap();
        assert_eq!(wire[7] as usize, tag);
        assert_eq!(decode(wire), Ok(Some((expected, wire.len()))));
    }
}

#[test]
fn m5_m7_messages_round_trip() {
    let acc = AccountInfo {
        user_id: 123,
        username: "u",
        display_name: "U",
        avatar_url: "https://t",
    };
    let saved = [acc.clone()];
    let notes = [NotificationItem {
        id: "n1",
        title: "Hi",
        body: "Body",
        timestamp_ms: 99,
        read: false,
        category: "System",
    }];
    let assets = [AssetItem {
        asset_id: 777,
        name: "Spawn",
        creator: "dev",
        creator_id: Some(ToolboxCreator::Group(32)),
        creator_verified: true,
        description: Some("Spawn point"),
        genres: Some("All,Adventure"),
        kind: AssetKind::Model,
        price_robux: None,
        vote_up: 10,
        vote_down: 1,
        thumbnail_url: "https://i",
        updated: "Sep 8, 2025",
        created: "Feb 6, 2025",
    }];
    let items = vec![CompletionItem {
        label: "print".into(),
        detail: "(...any) -> ()".into(),
        insert_text: "print".into(),
        kind: CompletionKind::Function,
        from: Some(3),
        doc: "Prints.".into(),
        link: String::new(),
        sample: String::new(),
        overloads: 2,
        wrong: true,
        deprecated: true,
    }];
    let diags = [Diagnostic {
        line: 1,
        col: 2,
        end_line: 1,
        end_col: 5,
        severity: DiagnosticSeverity::Error,
        message: "err",
    }];
    let stack = [StackFrame {
        script_id: Some(9),
        name: "main",
        line: 4,
    }];
    let msgs = [
        Message::InspectGroup([2, 3].as_slice().into()),
        Message::HiddenProperties(vec!["Capabilities".into(), "CanQuery".into()]),
        Message::HiddenProperties(Vec::new()),
        Message::QueryAccounts,
        Message::AccountsState {
            active: Some(acc),
            saved: saved.as_slice().into(),
        },
        Message::SwitchAccount { user_id: 123 },
        Message::AddAccount,
        Message::SignOut,
        Message::QueryNotifications,
        Message::Notifications {
            unread_count: 1,
            items: notes.as_slice().into(),
        },
        Message::MarkNotificationRead { id: "n1" },
        Message::SearchToolbox {
            tab: ToolboxTab::Inventory,
            kind: AssetKind::Model,
            sort: ToolboxSort::Relevance,
            query: "spawn",
            inventory: Some(ToolboxInventory {
                creators: vec![ToolboxCreator::User(32), ToolboxCreator::Group(32)],
                creator_target_id: None,
                order: ToolboxSort::DateModified,
                unverified: true,
                exclude_groups: false,
            }),
            cursor: None,
            limit: 30,
        },
        Message::ToolboxResults {
            next: Some("c2"),
            total: 42,
            items: assets.as_slice().into(),
        },
        Message::InsertAsset {
            asset_id: 777,
            parent: Some(1),
        },
        Message::AssetInserted {
            asset_id: 777,
            ids: [42u64].as_slice().into(),
        },
        Message::ReadScript { id: 9 },
        Message::ScriptSource {
            id: 9,
            source: "print(1)",
        },
        Message::WriteScript {
            id: 9,
            source: "print(2)",
        },
        Message::AskScript {
            ask: ScriptAsk::Complete,
            id: 9,
            line: 1,
            col: 5,
            before: "prin",
        },
        Message::Completions { items, exact: true },
        Message::ScriptHover(None),
        Message::ScriptSignatures(None),
        Message::ScriptDeclaration {
            id: 9,
            line: 1,
            col: 7,
            link: "",
        },
        Message::CloseScript(9),
        Message::AnalyzeScript {
            id: 9,
            source: "local x =",
        },
        Message::Diagnostics {
            id: 9,
            items: diags.as_slice().into(),
        },
        Message::RunCommand { code: "print(1)" },
        Message::OutputMessage {
            level: OutputLevel::Print,
            timestamp_ms: 1000,
            text: "1",
            role: Some(PlayRole::Client),
        },
        Message::SetBreakpoint {
            id: 9,
            line: 4,
            enabled: true,
        },
        Message::BreakpointChanged {
            id: 9,
            line: 4,
            enabled: true,
        },
        Message::DebugCommand(DebugAction::StepOver),
        Message::DebugStateChanged {
            paused: true,
            script_id: Some(9),
            line: 4,
            stack: stack.as_slice().into(),
            exception: Some("boom"),
        },
    ];
    let mut buf = [0u8; 512];
    for msg in msgs {
        let expected = frame(msg);
        let wire = encode(&expected, &mut buf).unwrap();
        assert_eq!(decode(wire), Ok(Some((expected, wire.len()))));
    }
}

#[test]
fn m8_m10_messages_round_trip() {
    let plugins = [PluginInfo {
        id: "p1",
        name: "Renium",
        source: PluginSource::Local,
        asset_id: 0,
        version: 1,
        enabled: true,
        loaded: true,
    }];
    let cmds = [PluginCommand {
        uri: "plugin://p1/btn",
        plugin_id: "p1",
        model: "Edit",
        ribbon: true,
        text: "Run",
        tooltip: "Run tool",
        icon: "",
        shortcut: "",
        enabled: true,
        checkable: true,
        checked: false,
    }];
    let widgets = [PluginWidget {
        id: "w1",
        plugin_id: "p1",
        title: "Status",
        kind: WidgetKind::Dock,
        open: true,
        min_size: [200, 120],
    }];
    let menu_items = [PluginMenuItem {
        text: "Action",
        shortcut: "Ctrl+A",
        enabled: true,
        checked: Some(true),
        separator: false,
        submenu: None,
    }];
    let collabs = [Collaborator {
        user_id: 42,
        username: "dev",
        color: [10, 20, 30],
        status: CollaboratorStatus::Editing3D,
        idle: false,
    }];
    let drafts = [Draft {
        id: 7,
        status: DraftStatus::Ok,
    }];
    let msgs = [
        Message::PlayPeer {
            role: PlayRole::Server,
            process: 11,
            rx: 22,
            tx: 33,
        },
        Message::QueryPlugins,
        Message::Plugins(plugins.as_slice().into()),
        Message::SetPluginEnabled {
            id: "p1",
            enabled: false,
        },
        Message::ReloadPlugin { id: "p1" },
        Message::InstallPlugin {
            path: Some("a.lua"),
            asset_id: 0,
        },
        Message::UninstallPlugin { id: "p1" },
        Message::PluginCommandsChanged {
            removed: ["old"].as_slice().into(),
            upserted: cmds.as_slice().into(),
            tools: Some(
                vec![PluginTool {
                    plugin_id: "p1".into(),
                    id: "Tools".into(),
                    label: "Tools".into(),
                    toolbar: "Tabs/Custom_Build".into(),
                    controls: vec![cmds[0].uri.into()],
                    custom_controls: Some(Box::default()),
                }]
                .into(),
            ),
        },
        Message::ActivatePluginCommand {
            uri: "plugin://p1/btn",
        },
        Message::PluginWidgetsChanged {
            removed: [].as_slice().into(),
            upserted: widgets.as_slice().into(),
        },
        Message::SetPluginWidgetOpen {
            id: "w1",
            open: true,
        },
        Message::RequestPluginFrame {
            id: "w1",
            width: 320,
            height: 240,
            scale: 1.25,
        },
        Message::PluginFrameReady {
            id: "w1",
            sequence: 1,
            surface: Surface {
                generation: 1,
                receiver_handle: Some(9),
                adapter_luid: 1,
                width: 320,
                height: 240,
                dxgi_format: 28,
                acquire_key: 1,
                release_key: 0,
            },
        },
        Message::PluginInput {
            target: InputTarget::Widget("w1"),
            event: PluginInputEvent::Text("hi"),
        },
        Message::PluginMouse(Some("user_tool.lua")),
        Message::PluginMouse(None),
        Message::PluginWidgetChanged("edit_user_tool.lua_Panel"),
        Message::DeactivatePlugin("user_tool.lua"),
        Message::PluginMenuShown {
            menu: 5,
            items: menu_items.as_slice().into(),
        },
        Message::ChoosePluginMenuItem {
            menu: 5,
            index: Some(0),
        },
        Message::RelaunchRequested {
            args: "-accountswitching true -userid 1",
        },
        Message::CloudRequest {
            method: HttpMethod::Get,
            url: "https://apis.roblox.com/v1/test",
            content_type: "application/json",
            body: b"{}",
        },
        Message::CloudResponse {
            status: 200,
            body: b"ok",
        },
        Message::OpenCloudPlace {
            universe_id: 1,
            place_id: 2,
        },
        Message::CloudState {
            universe_id: 1,
            place_id: 2,
            place_version: 3,
            creator_id: 4,
            creator_is_group: false,
            team_create: true,
        },
        Message::PublishPlace {
            universe_id: 1,
            place_id: 2,
            publish: true,
        },
        Message::PublishFinished {
            success: true,
            universe_id: 1,
            failure: PublishFailure::None,
            message: "",
        },
        Message::UploadAsset {
            kind: AssetKind::Decal,
            name: "Logo",
            path: "a.png",
            group_id: None,
        },
        Message::InsertCloudAsset {
            kind: AssetKind::Mesh,
            asset_id: 99,
        },
        Message::SetTeamCreate { enabled: true },
        Message::PutBack {
            path: "changes.rbxm",
        },
        Message::QueryCollaborators,
        Message::Collaborators(collabs.as_slice().into()),
        Message::QueryDrafts,
        Message::Drafts(drafts.as_slice().into()),
        Message::DraftCommand {
            action: DraftAction::Commit,
            ids: [7u64].as_slice().into(),
        },
    ];
    let mut buf = [0u8; 512];
    for msg in msgs {
        let expected = frame(msg);
        let wire = encode(&expected, &mut buf).unwrap();
        assert_eq!(decode(wire), Ok(Some((expected, wire.len()))));
    }
}

/// Compiles only while frames are covariant, so a long-lived frame can stand in for a
/// short-lived one.
#[allow(dead_code)]
fn frames_are_covariant<'short>(frame: Frame<'static>) -> Frame<'short> {
    frame
}

/// Recordings hold each message by its number, so a new one goes to the end of the list.
#[test]
fn recorded_frames_can_still_be_read() {
    let recorded = [0, 1, 1, 0x70, 0x86, 1, 0, 0, 0, 1, 0];
    let message = decode_body(&recorded).unwrap().message;
    assert!(matches!(message, Message::InstanceMetadata { id: 134, .. }));
    // The last one there was on 25 December 2026: any put before it since would have moved it.
    let last = [0, 0, 0, 0x81, 3, 0, 0, 0, 0, 0];
    let message = decode_body(&last).unwrap().message;
    assert_eq!(message, Message::CommitScripts([""; 5]));
}
