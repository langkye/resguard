use super::*;
use crate::client::ClientError;
use resguard_api::proto::{
    ControlPatch, ControlView, ErrorBody, HistoryPointDto, HttpPatch, HttpView, MemoryPatch,
    MemoryView, Patch, SchedulePatch, ScheduleView, StatusResponse, TargetBounds,
};

const NOW_MS: i64 = 1_700_000_000_000;

/// 守护进程说：控制开着，目标 `target_cpu`%，步进边界 1–99（全范围夹具）。
fn at(target_cpu: f32) -> Model {
    at_with(target_cpu, TargetBounds { low: 1, high: 99 })
}

/// 守护进程说：控制开着，目标 `target_cpu`%，步进边界 `bounds`。
fn at_with(target_cpu: f32, bounds: TargetBounds) -> Model {
    Model::new().with_status(
        StatusResponse {
            control: ControlView {
                enabled: true,
                target_cpu,
                target_bounds: Some(bounds),
                ..Default::default()
            },
            ..Default::default()
        },
        NOW_MS,
    )
}

fn control(model: &Model) -> &ControlView {
    &model.status.as_ref().expect("已有状态").control
}

/// 压一次键，拿模型。
fn press(model: Model, key: Key) -> Model {
    model.on_key(key, NOW_MS).0
}

/// 已在编辑模式的 `at(target_cpu)`。
fn editing(target_cpu: f32) -> Model {
    press(at(target_cpu), Key::Edit)
}

/// 已在编辑模式、四组俱全的夹具：控制 30、内存 40、HTTP 开、计划启用。
fn editing_full() -> Model {
    let status = StatusResponse {
        control: ControlView {
            enabled: true,
            target_cpu: 30.0,
            target_bounds: Some(TargetBounds { low: 1, high: 99 }),
            ..Default::default()
        },
        memory: MemoryView {
            enabled: true,
            target_percent: 40.0,
            target_bounds: Some(TargetBounds { low: 1, high: 99 }),
            ..Default::default()
        },
        http: HttpView {
            enabled: true,
            listen: "127.0.0.1:7788".into(),
            ..Default::default()
        },
        schedule: Some(ScheduleView {
            enabled: true,
            ..Default::default()
        }),
        ..Default::default()
    };
    press(Model::new().with_status(status, NOW_MS), Key::Edit)
}

fn api_error(field: &str, message: &str) -> ClientError {
    ClientError::Api(ErrorBody {
        code: "bad_request".into(),
        message: message.into(),
        field: field.into(),
    })
}

#[test]
fn view_mode_is_read_only_and_says_so() {
    for key in [
        Key::Toggle,
        Key::Up,
        Key::Down,
        Key::Memory,
        Key::MemoryUp,
        Key::MemoryDown,
        Key::Http,
    ] {
        let (next, request) = at(30.0).on_key(key, NOW_MS);
        assert_eq!(request, None, "查看模式不发请求：{key:?}");
        assert_eq!(
            next.notice.as_ref().unwrap().text,
            "只读模式：按 e 进入编辑后修改"
        );
        assert!(next.draft.is_clean(), "查看模式不落草稿：{key:?}");
    }
}

#[test]
fn e_enters_edit_and_lands_on_the_settings_view() {
    let next = press(at(30.0), Key::Edit);
    assert_eq!((next.mode, next.view), (Mode::Edit, View::Settings));
    // 已经在设置视图上：不重复切
    let next = press(press(at(30.0), Key::SwitchView), Key::Edit);
    assert_eq!((next.mode, next.view), (Mode::Edit, View::Settings));
    // 编辑模式里再按 e：无操作
    let again = press(editing(30.0), Key::Edit);
    assert_eq!(again.mode, Mode::Edit);
}

#[test]
fn edit_keys_change_the_draft_not_the_daemon() {
    let next = press(editing(30.0), Key::Toggle);
    assert_eq!(next.draft.control_enabled, Some(false));
    assert!(control(&next).enabled, "生效值不动");
    assert_eq!(
        next.notice.as_ref().unwrap().text,
        "CPU 维持 运行中 → 已暂停（未保存）"
    );

    let next = press(editing(30.0), Key::Up);
    assert_eq!(next.draft.target_cpu, Some(31.0));
    assert_eq!(control(&next).target_cpu, 30.0, "生效值不动");
    assert_eq!(
        next.notice.as_ref().unwrap().text,
        "CPU 目标 30.0 → 31.0（未保存）"
    );

    let next = press(editing_full(), Key::Memory);
    assert_eq!(next.draft.memory_enabled, Some(false));
    assert_eq!(
        next.notice.as_ref().unwrap().text,
        "内存维持 开启 → 关闭（未保存）"
    );
    let next = press(editing_full(), Key::Http);
    assert_eq!(next.draft.http_enabled, Some(false));
    assert_eq!(
        next.notice.as_ref().unwrap().text,
        "HTTP 服务 开启 → 关闭（未保存）"
    );
    let next = press(editing_full(), Key::Schedule);
    assert_eq!(next.draft.schedule_enabled, Some(false));
    assert_eq!(
        next.notice.as_ref().unwrap().text,
        "运行计划 启用 → 停用（未保存）"
    );
}

#[test]
fn draft_stepping_walks_from_the_draft_value_and_reverting_clears_the_field() {
    let mut model = editing(30.0);
    model = press(model, Key::Up);
    assert_eq!(model.draft.target_cpu, Some(31.0));
    model = press(model, Key::Up);
    assert_eq!(model.draft.target_cpu, Some(32.0), "从草稿值继续走");
    model = press(model, Key::Down);
    assert_eq!(model.draft.target_cpu, Some(31.0));
    model = press(model, Key::Down);
    assert_eq!(model.draft.target_cpu, None, "改回生效值：字段清掉");
    assert!(model.draft.is_clean());
    assert_eq!(
        model.notice.as_ref().unwrap().text,
        "CPU 目标已改回 30.0（与生效值一致）"
    );
    // 开关同理：按两下回到生效值
    let mut model = press(editing(30.0), Key::Toggle);
    assert_eq!(model.draft.control_enabled, Some(false));
    model = press(model, Key::Toggle);
    assert_eq!(model.draft.control_enabled, None);
}

#[test]
fn draft_stepping_stops_at_the_daemons_effective_bounds() {
    // 死区 5 加缺省软上限 90 在守护进程一侧并成 6–90
    let bounds = TargetBounds { low: 6, high: 90 };
    let model = press(press(at_with(89.0, bounds), Key::Edit), Key::Up);
    assert_eq!(model.draft.target_cpu, Some(90.0));
    let model = press(model, Key::Up);
    assert_eq!(model.draft.target_cpu, Some(90.0), "出界没有动作，草稿不动");
    assert!(model.notice.is_none(), "出界那一步不提示");
    let model = press(press(at_with(6.0, bounds), Key::Edit), Key::Down);
    assert_eq!(model.draft.target_cpu, None, "6 往下出界：一步都不落");
    // 分数目标第一步归整
    let model = press(press(at_with(30.5, bounds), Key::Edit), Key::Up);
    assert_eq!(model.draft.target_cpu, Some(31.0));
    let model = press(press(at_with(30.5, bounds), Key::Edit), Key::Down);
    assert_eq!(model.draft.target_cpu, Some(30.0));
}

#[test]
fn without_bounds_the_stepping_is_inert() {
    // 旧守护进程的应答缺 target_bounds：两头都按不动，没有本地兜底公式
    let model = Model::new().with_status(
        StatusResponse {
            control: ControlView {
                enabled: true,
                target_cpu: 30.0,
                ..Default::default()
            },
            memory: MemoryView {
                enabled: true,
                target_percent: 40.0,
                ..Default::default()
            },
            ..Default::default()
        },
        NOW_MS,
    );
    let model = press(model, Key::Edit);
    assert_eq!(press(model.clone(), Key::Up).draft, Draft::default());
    assert_eq!(
        press(model, Key::MemoryUp).draft,
        Draft::default(),
        "内存步进同样不可用"
    );
}

#[test]
fn the_draft_survives_status_refreshes_and_tab_switching() {
    let mut model = editing_full();
    model = press(model, Key::Up);
    model = press(model, Key::MemoryUp);
    let refreshed = model
        .clone()
        .with_status(model.status.clone().expect("夹具已有状态"), NOW_MS + 1_000);
    assert_eq!(
        (refreshed.draft.target_cpu, refreshed.draft.memory_target),
        (Some(31.0), Some(41.0)),
        "周期刷新不碰草稿"
    );
    assert_eq!(refreshed.mode, Mode::Edit);
    let tabbed = press(refreshed, Key::SwitchView);
    assert_eq!((tabbed.view, tabbed.mode), (View::Dash, Mode::Edit));
    assert_eq!(
        (tabbed.draft.target_cpu, tabbed.draft.memory_target),
        (Some(31.0), Some(41.0)),
        "切视图不丢草稿"
    );
    // 展示视图上继续步进，改的还是草稿
    let tabbed = press(tabbed, Key::Up);
    assert_eq!(tabbed.draft.target_cpu, Some(32.0));
}

#[test]
fn w_merges_each_group_into_one_patch_in_a_fixed_order() {
    let mut model = editing_full();
    model = press(model, Key::Toggle); // control.enabled → false
    model = press(model, Key::Up); // control.target_cpu → 31
    model = press(model, Key::MemoryUp); // memory.target → 41
    model = press(model, Key::Http); // http.enabled → false
    model = press(model, Key::Schedule); // schedule.enabled → false
    let (next, request) = model.on_key(Key::Save, NOW_MS);
    assert_eq!(
        request,
        Some(Request::SaveDraft(SavePlan {
            control: Some(ControlPatch {
                enabled: Patch::Set(Some(false)),
                target_cpu: Patch::Set(Some(31.0)),
            }),
            memory: Some(MemoryPatch {
                enabled: Patch::Keep,
                target_percent: Patch::Set(Some(41.0)),
            }),
            http: Some(HttpPatch {
                enabled: Patch::Set(Some(false)),
            }),
            schedule: Some(SchedulePatch {
                enabled: Patch::Set(Some(false)),
            }),
        })),
        "组内合并成一个补丁，四组齐发"
    );
    assert_eq!(next.mode, Mode::Edit, "按下 w 时还不知道结果，模式不动");
    // 只改一组：清单里只有那一组
    let model = press(editing_full(), Key::Up);
    let (_, request) = model.on_key(Key::Save, NOW_MS);
    let Request::SaveDraft(plan) = request.unwrap() else {
        panic!("应有保存清单");
    };
    assert!(plan.memory.is_none() && plan.http.is_none() && plan.schedule.is_none());
}

#[test]
fn w_on_a_clean_draft_only_notices() {
    let (next, request) = editing(30.0).on_key(Key::Save, NOW_MS);
    assert_eq!(request, None);
    assert_eq!(next.notice.as_ref().unwrap().text, "没有要保存的修改");
    // 查看模式的 w：无操作
    let (next, request) = at(30.0).on_key(Key::Save, NOW_MS);
    assert_eq!((request, next.notice), (None, None));
}

#[test]
fn w_drops_fields_that_drifted_to_the_effective_value() {
    // 外部把目标改成了草稿里的 31：保存时这个字段不再带走
    let model = press(editing(30.0), Key::Up);
    let drifted = model.with_status(
        StatusResponse {
            control: ControlView {
                enabled: true,
                target_cpu: 31.0,
                target_bounds: Some(TargetBounds { low: 1, high: 99 }),
                ..Default::default()
            },
            ..Default::default()
        },
        NOW_MS + 1_000,
    );
    let (next, request) = drifted.on_key(Key::Save, NOW_MS + 2_000);
    assert_eq!(request, None, "与生效值一致：当没改处理");
    // 草稿顺势清空，提示说明没有可保存的
    assert!(next.draft.is_clean());
    assert_eq!(next.notice.as_ref().unwrap().text, "没有要保存的修改");
}

#[test]
fn esc_and_q_guard_a_dirty_draft_through_a_confirm_state() {
    // 干净的编辑态：Esc 直接回查看，q 直接退出
    let next = press(editing(30.0), Key::Escape);
    assert_eq!((next.mode, next.confirm), (Mode::View, None));
    assert!(press(editing(30.0), Key::Quit).should_quit);

    // 脏草稿：先确认
    let dirty = press(editing(30.0), Key::Up);
    let confirming = press(dirty.clone(), Key::Escape);
    assert_eq!(
        confirming.confirm,
        Some(Confirm::DiscardDraft),
        "Esc 带脏草稿进确认"
    );
    assert_eq!(
        confirming.confirm.unwrap().text(),
        "有未保存的修改：回到查看将丢弃草稿。y 确认，n 继续编辑"
    );
    let quitting = press(dirty.clone(), Key::Quit);
    assert_eq!(quitting.confirm, Some(Confirm::QuitUnsaved));
    assert_eq!(
        quitting.confirm.unwrap().text(),
        "有未保存的修改：退出将丢弃草稿。y 确认退出，n 继续编辑"
    );

    // y 与 Esc 都照办
    let done = press(press(dirty.clone(), Key::Escape), Key::Yes);
    assert_eq!(
        (done.mode, done.confirm, done.draft.is_clean()),
        (Mode::View, None, true)
    );
    let done = press(press(dirty.clone(), Key::Escape), Key::Escape);
    assert_eq!(done.mode, Mode::View);
    let gone = press(press(dirty.clone(), Key::Quit), Key::Yes);
    assert!(gone.should_quit);
    let gone = press(press(dirty.clone(), Key::Quit), Key::Escape);
    assert!(gone.should_quit);

    // n 取消：回到编辑，草稿还在
    let kept = press(press(dirty.clone(), Key::Escape), Key::No);
    assert_eq!(
        (kept.mode, kept.confirm, kept.draft.target_cpu),
        (Mode::Edit, None, Some(31.0))
    );
    let kept = press(press(dirty, Key::Quit), Key::No);
    assert!(kept.mode == Mode::Edit && !kept.should_quit);
}

#[test]
fn the_confirm_state_swallows_every_other_key() {
    let confirming = press(press(editing(30.0), Key::Up), Key::Escape);
    for key in [
        Key::Toggle,
        Key::Up,
        Key::Down,
        Key::Digit(1),
        Key::SwitchView,
        Key::Memory,
        Key::MemoryUp,
        Key::MemoryDown,
        Key::Http,
        Key::Schedule,
        Key::Edit,
        Key::Save,
    ] {
        let (next, request) = confirming.clone().on_key(key, NOW_MS);
        assert_eq!(request, None, "确认态不发请求：{key:?}");
        assert_eq!(
            (next.confirm, next.mode, next.draft),
            (Some(Confirm::DiscardDraft), Mode::Edit, confirming.draft),
            "确认态吞掉 {key:?}"
        );
    }
}

#[test]
fn ctrl_c_quits_immediately_even_with_a_dirty_draft_or_a_confirm_pending() {
    let dirty = press(editing(30.0), Key::Up);
    assert!(press(dirty.clone(), Key::ForceQuit).should_quit);
    assert_eq!(dirty.confirm, None, "强退不经过确认");
    let confirming = press(dirty, Key::Escape);
    assert!(
        press(confirming, Key::ForceQuit).should_quit,
        "确认态里也强退"
    );
    // 查看模式照旧
    assert!(press(at(30.0), Key::ForceQuit).should_quit);
}

#[test]
fn quitting_from_view_mode_needs_no_confirm() {
    for key in [Key::Quit, Key::Escape, Key::ForceQuit] {
        let (next, _) = at(30.0).on_key(key, NOW_MS);
        assert!(next.should_quit, "查看模式的 {key:?} 立即退出");
        assert_eq!(next.confirm, None);
    }
}

#[test]
fn digits_and_tab_stay_immediate_in_edit_mode() {
    let (next, request) = editing_full().on_key(Key::Digit(1), NOW_MS);
    assert_eq!(
        (next.window, request),
        (Window::Min5, Some(Request::Reload)),
        "时间窗在编辑模式照旧即时"
    );
    let (next, _) = editing_full().on_key(Key::SwitchView, NOW_MS);
    assert_eq!(next.view, View::Dash);
}

#[test]
fn schedule_key_explains_missing_plan_and_never_touches_the_draft() {
    let (missing, request) = editing(30.0).on_key(Key::Schedule, NOW_MS);
    assert!(request.is_none());
    assert!(missing
        .notice
        .as_ref()
        .unwrap()
        .text
        .contains("未配置运行计划"));
    assert!(missing.draft.schedule_enabled.is_none(), "没配置就不落草稿");
    // 查看模式下还是同一句提示
    let (next, _) = at(30.0).on_key(Key::Schedule, NOW_MS);
    assert!(next
        .notice
        .as_ref()
        .unwrap()
        .text
        .contains("未配置运行计划"));
}

#[test]
fn keys_before_the_first_status_only_produce_a_notice() {
    for key in [Key::Toggle, Key::Up, Key::Memory, Key::MemoryUp, Key::Http] {
        let (next, request) = press(Model::new(), Key::Edit).on_key(key, NOW_MS);
        assert_eq!(request, None);
        assert_eq!(
            next.notice.as_ref().unwrap().text,
            "还没有拿到守护进程的状态，稍等一下再按键。"
        );
    }
}

#[test]
fn tab_switches_views_and_keeps_everything_else() {
    let model = at(30.0).with_window(Window::Hour6);
    let (next, request) = model.on_key(Key::SwitchView, NOW_MS);
    assert!(matches!(next.view, View::Settings));
    assert!(request.is_none());
    assert_eq!(next.window, Window::Hour6, "时间窗不丢");
    assert_eq!(control(&next).target_cpu, 30.0, "状态原样保留");
    assert_eq!(next.mode, Mode::View, "Tab 不改模式");
    let (next, _) = next.on_key(Key::SwitchView, NOW_MS);
    assert!(matches!(next.view, View::Dash));
}

#[test]
fn right_and_left_nudge_the_memory_draft_and_stop_at_the_ends() {
    let at_memory = |target_percent: f32| {
        press(
            Model::new().with_status(
                StatusResponse {
                    memory: MemoryView {
                        enabled: true,
                        target_percent,
                        target_bounds: Some(TargetBounds { low: 1, high: 99 }),
                        ..Default::default()
                    },
                    ..Default::default()
                },
                NOW_MS,
            ),
            Key::Edit,
        )
    };
    let next = press(at_memory(40.0), Key::MemoryUp);
    assert_eq!(next.draft.memory_target, Some(41.0));
    assert_eq!(
        next.notice.as_ref().unwrap().text,
        "内存目标 40.0 → 41.0（未保存）"
    );
    assert_eq!(
        press(at_memory(40.0), Key::MemoryDown).draft.memory_target,
        Some(39.0)
    );
    assert_eq!(
        press(at_memory(99.0), Key::MemoryUp).draft.memory_target,
        None,
        "上限"
    );
    assert_eq!(
        press(at_memory(1.0), Key::MemoryDown).draft.memory_target,
        None,
        "下限"
    );
}

#[test]
fn a_successful_group_save_applies_the_answer_and_clears_that_group_only() {
    let mut model = editing_full();
    model = press(model, Key::Up); // control.target → 31
    model = press(model, Key::MemoryUp); // memory.target → 41
    let next = model.group_saved(
        Group::Control,
        GroupAnswer::Control(ControlView {
            enabled: true,
            target_cpu: 31.0,
            target_bounds: Some(TargetBounds { low: 1, high: 99 }),
            ..Default::default()
        }),
    );
    assert_eq!(control(&next).target_cpu, 31.0, "应答换掉了对应段");
    assert_eq!(next.draft.target_cpu, None, "该组草稿清掉");
    assert_eq!(next.draft.memory_target, Some(41.0), "别的组原样保留");
    // 应答 overridden：组里留一句 D-11 的说明
    let next = next.group_saved(
        Group::Memory,
        GroupAnswer::Memory(MemoryView {
            enabled: true,
            target_percent: 41.0,
            overridden: true,
            ..Default::default()
        }),
    );
    assert_eq!(
        next.save_notes.memory.as_deref(),
        Some("已生效，但未写回配置文件（重启后回到文件值）")
    );
    assert_eq!(next.save_notes.control, None, "正常保存不留说明");
    // 编辑这组会把说明清掉
    let next = press(next, Key::Memory);
    assert_eq!(next.save_notes.memory, None);
}

#[test]
fn a_rejected_group_keeps_its_draft_and_records_the_reason() {
    let model = press(editing(30.0), Key::Up);
    let next = model.group_rejected(
        Group::Control,
        &api_error(
            "control.target_cpu",
            "必须小于 min(target_cpu, 100 − target_cpu)，实际 5",
        ),
    );
    assert_eq!(next.draft.target_cpu, Some(31.0), "被拒的草稿保留");
    assert_eq!(
        next.save_notes.control.as_deref(),
        Some("保存被拒：control.target_cpu：必须小于 min(target_cpu, 100 − target_cpu)，实际 5")
    );
    // 改这组的草稿会清掉说明
    let next = press(next, Key::Up);
    assert_eq!(next.save_notes.control, None);
    // 离开编辑模式（丢弃草稿）也一并清掉
    let left = press(press(press(editing(30.0), Key::Up), Key::Escape), Key::Yes);
    assert_eq!(left.save_notes, SaveNotes::default());
}

#[test]
fn save_summaries_name_the_outcome() {
    let ok = editing(30.0).save_summarized(2, 0, None, false, NOW_MS);
    assert_eq!(ok.notice.unwrap().text, "已保存 2 组修改");
    let ok = editing(30.0).save_summarized(1, 0, None, true, NOW_MS);
    assert_eq!(ok.notice.unwrap().text, "已保存 1 组修改；有修改未写回");
    let partial = editing(30.0).save_summarized(2, 1, None, false, NOW_MS);
    assert_eq!(
        partial.notice.unwrap().text,
        "保存完成：2 组成功，1 组被拒（见各组说明）；被拒的修改保留在草稿"
    );
    let partial = editing(30.0).save_summarized(2, 1, None, true, NOW_MS);
    assert_eq!(
        partial.notice.unwrap().text,
        "保存完成：2 组成功，1 组被拒（见各组说明）；被拒的修改保留在草稿；有修改未写回"
    );
    let error = ClientError::Connect("连不上守护进程".into());
    let aborted = editing(30.0).save_summarized(1, 0, Some(&error), false, NOW_MS);
    assert_eq!(
        aborted.notice.unwrap().text,
        "保存中断：连不上守护进程；草稿保留"
    );
    // 总结写在提示行：有 8 秒保留期，但不改模式
    assert_eq!(aborted.mode, Mode::Edit);
}

#[test]
fn the_answers_replace_their_own_sections() {
    let model = at(30.0);
    let model = model.apply_memory(MemoryView {
        enabled: false,
        ..Default::default()
    });
    assert!(!model.status.as_ref().unwrap().memory.enabled);
    assert_eq!(control(&model).target_cpu, 30.0, "control 段不动");
    let model = model.apply_http(HttpView {
        enabled: true,
        ..Default::default()
    });
    assert!(model.status.as_ref().unwrap().http.enabled);
    assert!(!model.status.as_ref().unwrap().memory.enabled);
}

#[test]
fn the_answer_replaces_the_control_section_and_clears_the_notice() {
    let view = ControlView {
        enabled: false,
        target_cpu: 31.0,
        overridden: true,
        ..Default::default()
    };
    let next = at(30.0).noted("上一句提示", NOW_MS).apply_control(view);
    assert_eq!(
        (
            control(&next).enabled,
            control(&next).target_cpu,
            control(&next).overridden
        ),
        (false, 31.0, true)
    );
    assert_eq!(next.notice, None);
    // 连状态都还没拿到：应答无处可放，原样返回
    assert_eq!(
        Model::new().apply_control(ControlView::default()).status,
        None
    );
}

#[test]
fn a_failed_refresh_keeps_the_data_and_explains_why() {
    let error = api_error(
        "control.deadband",
        "必须小于 min(target_cpu, 100 − target_cpu)，实际 5",
    );
    let next = at(30.0).failed("取状态", &error, NOW_MS);
    assert_eq!(control(&next).target_cpu, 30.0, "数据不动");
    assert_eq!(
        next.notice.as_ref().unwrap().text,
        "取状态失败：control.deadband：必须小于 min(target_cpu, 100 − target_cpu)，实际 5"
    );
    // 状态一秒来一次，提示不会被它冲掉；留满 8 秒才撤
    let still = next
        .clone()
        .with_status(StatusResponse::default(), NOW_MS + 1_000);
    assert_eq!(still.notice, next.notice);
    assert_eq!(
        next.with_status(StatusResponse::default(), NOW_MS + NOTICE_MS)
            .notice,
        None
    );
}

#[test]
fn digits_switch_the_window_and_drop_the_old_history() {
    let with_history = at(30.0).with_history(vec![HistoryPointDto::default()]);
    let (next, request) = with_history.on_key(Key::Digit(1), NOW_MS);
    assert_eq!(
        (next.window, next.history.len(), request),
        (Window::Min5, 0, Some(Request::Reload))
    );
    // 默认窗口是 15 分钟；已经是这个窗口时再按 `2`，什么都不发
    assert_eq!(at(30.0).window, Window::Min15);
    assert_eq!(at(30.0).on_key(Key::Digit(2), NOW_MS).1, None);
}

#[test]
fn windows_match_their_keys_and_spans() {
    assert_eq!(
        [1_u8, 2, 3, 4, 5].map(Window::from_key),
        [
            Some(Window::Min5),
            Some(Window::Min15),
            Some(Window::Hour1),
            Some(Window::Hour6),
            Some(Window::Day24)
        ]
    );
    assert_eq!((Window::from_key(0), Window::from_key(6)), (None, None));
    assert_eq!(
        Window::ALL.map(Window::ms),
        [300_000, 900_000, 3_600_000, 21_600_000, 86_400_000]
    );
    assert_eq!(
        Window::ALL.map(Window::label),
        ["5 分钟", "15 分钟", "1 小时", "6 小时", "24 小时"]
    );
    assert_eq!(
        at(30.0).range(1_700_000_000_000),
        (1_699_999_100_000, 1_700_000_000_000)
    );
}

#[test]
fn quit_is_only_a_flag() {
    assert!(!at(30.0).should_quit);
    assert!(at(30.0).on_key(Key::Quit, NOW_MS).0.should_quit);
    assert!(at(30.0).quit().should_quit);
}
