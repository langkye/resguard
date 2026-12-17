use super::*;
use std::cell::RefCell;
use std::collections::VecDeque;

use resguard_api::proto::{ErrorBody, PlatformView, TargetBounds};

use super::super::model::{Draft, Mode, View, Window};

/// 照脚本应答的假守护进程：记下每一个请求。PUT 端点的脚本用完后按「接受并回显」应答。
#[derive(Default)]
struct FakeDaemon {
    status: StatusResponse,
    /// `PUT /api/control` 的应答，按次序给。
    control: RefCell<VecDeque<Result<ControlView, ClientError>>>,
    /// `PUT /api/memory` 的应答，按次序给。
    memory: RefCell<VecDeque<Result<MemoryView, ClientError>>>,
    /// `PUT /api/http` 的应答，按次序给。
    http: RefCell<VecDeque<Result<HttpView, ClientError>>>,
    /// `PUT /api/schedule` 的应答，按次序给。
    schedule: RefCell<VecDeque<Result<ScheduleView, ClientError>>>,
    /// 事件端点是不是回 503（存储降级中）。
    events_down: bool,
    requests: RefCell<Vec<String>>,
}

/// 一个 400 应答（守护进程点了字段名）。
fn rejects<T>(field: &str, message: &str) -> Result<T, ClientError> {
    Err(ClientError::Api(ErrorBody {
        code: "bad_request".into(),
        message: message.into(),
        field: field.into(),
    }))
}

impl FakeDaemon {
    /// 控制开着、目标 30%，步进边界 1–99（全范围）；内存开着、目标 40%；HTTP 开；计划启用。
    fn online() -> Self {
        Self {
            status: StatusResponse {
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
                    ..Default::default()
                },
                schedule: Some(ScheduleView {
                    enabled: true,
                    ..Default::default()
                }),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    fn requests(&self) -> Vec<String> {
        self.requests.borrow().clone()
    }

    fn puts(&self) -> Vec<String> {
        self.requests()
            .into_iter()
            .filter(|request| request.starts_with("PUT"))
            .collect()
    }

    /// 脚本用完后的兜底应答：接受补丁，把应用后的状态回显。
    fn echoed_control(&self, patch: &ControlPatch) -> ControlView {
        let current = self.status.control.clone();
        ControlView {
            enabled: patch.enabled.applied(Some(current.enabled)).unwrap(),
            target_cpu: patch.target_cpu.applied(Some(current.target_cpu)).unwrap(),
            ..current
        }
    }

    fn echoed_memory(&self, patch: &MemoryPatch) -> MemoryView {
        let current = self.status.memory.clone();
        MemoryView {
            enabled: patch.enabled.applied(Some(current.enabled)).unwrap(),
            target_percent: patch
                .target_percent
                .applied(Some(current.target_percent))
                .unwrap(),
            ..current
        }
    }

    fn echoed_http(&self, patch: &HttpPatch) -> HttpView {
        let current = self.status.http.clone();
        HttpView {
            enabled: patch.enabled.applied(Some(current.enabled)).unwrap(),
            ..current
        }
    }

    fn echoed_schedule(&self, patch: &SchedulePatch) -> ScheduleView {
        let current = self.status.schedule.clone().unwrap_or_default();
        ScheduleView {
            enabled: patch.enabled.applied(Some(current.enabled)).unwrap(),
            ..current
        }
    }
}

impl Api for FakeDaemon {
    fn status(&self) -> Result<StatusResponse, ClientError> {
        self.requests.borrow_mut().push("GET /api/status".into());
        Ok(self.status.clone())
    }

    fn events(&self, limit: Option<u32>) -> Result<Vec<EventDto>, ClientError> {
        self.requests.borrow_mut().push(format!(
            "GET /api/events?limit={}",
            limit.unwrap_or_default()
        ));
        if self.events_down {
            return Err(ClientError::Api(ErrorBody {
                code: "store_unavailable".into(),
                message: "历史与事件暂不可用".into(),
                field: String::new(),
            }));
        }
        Ok(vec![EventDto {
            ts: 1_000,
            kind: "info".into(),
            message: "ResGuard 已启动".into(),
        }])
    }

    fn history(
        &self,
        from_ms: Option<i64>,
        to_ms: Option<i64>,
    ) -> Result<Vec<HistoryPointDto>, ClientError> {
        self.requests.borrow_mut().push(format!(
            "GET /api/history?from={}&to={}",
            from_ms.unwrap_or_default(),
            to_ms.unwrap_or_default()
        ));
        Ok(vec![HistoryPointDto::default()])
    }

    fn control(&self, patch: &ControlPatch) -> Result<ControlView, ClientError> {
        self.requests.borrow_mut().push(format!(
            "PUT /api/control {}",
            serde_json::to_string(patch).unwrap()
        ));
        self.control
            .borrow_mut()
            .pop_front()
            .unwrap_or_else(|| Ok(self.echoed_control(patch)))
    }

    fn set_memory(&self, patch: &MemoryPatch) -> Result<MemoryView, ClientError> {
        self.requests.borrow_mut().push(format!(
            "PUT /api/memory {}",
            serde_json::to_string(patch).unwrap()
        ));
        self.memory
            .borrow_mut()
            .pop_front()
            .unwrap_or_else(|| Ok(self.echoed_memory(patch)))
    }

    fn set_schedule(&self, patch: &SchedulePatch) -> Result<ScheduleView, ClientError> {
        self.requests.borrow_mut().push(format!(
            "PUT /api/schedule {}",
            serde_json::to_string(patch).unwrap()
        ));
        self.schedule
            .borrow_mut()
            .pop_front()
            .unwrap_or_else(|| Ok(self.echoed_schedule(patch)))
    }

    fn set_http(&self, patch: &HttpPatch) -> Result<HttpView, ClientError> {
        self.requests.borrow_mut().push(format!(
            "PUT /api/http {}",
            serde_json::to_string(patch).unwrap()
        ));
        self.http
            .borrow_mut()
            .pop_front()
            .unwrap_or_else(|| Ok(self.echoed_http(patch)))
    }
}

/// 照脚本出键的假终端：记下画过的每一帧。脚本走完之后每次都给「退出」。
#[derive(Default)]
struct Scripted {
    keys: VecDeque<Key>,
    frames: Vec<Model>,
}

impl Console for Scripted {
    fn draw(&mut self, model: &Model, _now_ms: i64) -> io::Result<()> {
        self.frames.push(model.clone());
        Ok(())
    }

    fn next_key(&mut self, _timeout: Duration) -> io::Result<Option<Key>> {
        Ok(Some(self.keys.pop_front().unwrap_or(Key::Quit)))
    }
}

/// 起好会话、画一帧、逐个出键；每步之间只过 100 毫秒，免得撞上周期刷新。
fn play<'a>(daemon: &'a FakeDaemon, keys: &[Key]) -> (Session<'a>, Scripted) {
    const START_MS: i64 = 1_700_000_000_000;
    let mut session = Session::new(daemon);
    session.load(START_MS).unwrap();
    let mut console = Scripted {
        keys: keys.iter().copied().collect(),
        frames: Vec::new(),
    };
    console.draw(&session.model, START_MS).unwrap();
    for (step, key) in keys.iter().enumerate() {
        let now_ms = START_MS + step as i64 * 100;
        session.step(Some(*key), now_ms);
        console.draw(&session.model, now_ms).unwrap();
    }
    (session, console)
}

/// 编辑四组的草稿再保存：e、s、+、→（内存目标）、h、p、w。
const EDIT_EVERYTHING: [Key; 7] = [
    Key::Edit,
    Key::Toggle,
    Key::Up,
    Key::MemoryUp,
    Key::Http,
    Key::Schedule,
    Key::Save,
];

#[test]
fn saving_puts_the_groups_in_order_with_merged_patches() {
    let daemon = FakeDaemon::online();
    let (session, _) = play(&daemon, &EDIT_EVERYTHING);
    assert_eq!(
        daemon.puts(),
        [
            "PUT /api/control {\"enabled\":false,\"target_cpu\":31.0}",
            "PUT /api/memory {\"target_percent\":41.0}",
            "PUT /api/http {\"enabled\":false}",
            "PUT /api/schedule {\"enabled\":false}",
        ],
        "组内合并、固定顺序 control → memory → http → schedule"
    );
    assert_eq!(
        session.model.notice.as_ref().unwrap().text,
        "已保存 4 组修改"
    );
    assert_eq!(session.model.mode, Mode::Edit, "保存后留在编辑模式（D-08）");
    assert!(session.model.draft.is_clean(), "成功的组草稿清空");
    // 应答写回了状态：控制目标 31（兜底应答把补丁应用回显）
    assert_eq!(
        session.model.status.as_ref().unwrap().control.target_cpu,
        31.0
    );
}

#[test]
fn editing_alone_puts_nothing() {
    let daemon = FakeDaemon::online();
    let (_, _) = play(
        &daemon,
        &[
            Key::Edit,
            Key::Toggle,
            Key::Up,
            Key::MemoryUp,
            Key::Http,
            Key::Schedule,
        ],
    );
    assert!(daemon.puts().is_empty(), "不按 w 一个 PUT 都不发");
}

#[test]
fn a_rejected_group_keeps_its_draft_and_the_rest_still_save() {
    let daemon = FakeDaemon {
        control: RefCell::new(VecDeque::from([rejects(
            "control.target_cpu",
            "必须小于 min(target_cpu, 100 − target_cpu)，实际 5",
        )])),
        ..FakeDaemon::online()
    };
    let (session, _) = play(&daemon, &EDIT_EVERYTHING);
    assert_eq!(
        daemon.puts(),
        [
            "PUT /api/control {\"enabled\":false,\"target_cpu\":31.0}",
            "PUT /api/memory {\"target_percent\":41.0}",
            "PUT /api/http {\"enabled\":false}",
            "PUT /api/schedule {\"enabled\":false}",
        ],
        "400 之后余组照发（D-09）"
    );
    assert_eq!(
        session.model.notice.as_ref().unwrap().text,
        "保存完成：3 组成功，1 组被拒（见各组说明）；被拒的修改保留在草稿"
    );
    assert_eq!(
        session.model.draft,
        Draft {
            control_enabled: Some(false),
            target_cpu: Some(31.0),
            ..Draft::default()
        },
        "只有被拒组的草稿保留"
    );
    assert_eq!(
        session.model.save_notes.control.as_deref(),
        Some("保存被拒：control.target_cpu：必须小于 min(target_cpu, 100 − target_cpu)，实际 5")
    );
    // 再按一次 w：只重发被拒的那一组
    let mut session = session;
    session.step(Some(Key::Up), 1_700_000_000_900);
    session.step(Some(Key::Save), 1_700_000_001_000);
    assert_eq!(
        daemon.puts()[4..],
        ["PUT /api/control {\"enabled\":false,\"target_cpu\":32.0}"],
        "修正后只重发 control 组"
    );
}

#[test]
fn a_transport_error_aborts_the_remaining_groups() {
    let daemon = FakeDaemon {
        control: RefCell::new(VecDeque::from([Err(ClientError::Connect(
            "连不上守护进程".into(),
        ))])),
        ..FakeDaemon::online()
    };
    let (session, _) = play(&daemon, &EDIT_EVERYTHING);
    assert_eq!(
        daemon.puts(),
        ["PUT /api/control {\"enabled\":false,\"target_cpu\":31.0}"],
        "传输错误后余组一个不发（D-10）"
    );
    assert_eq!(
        session.model.notice.as_ref().unwrap().text,
        "保存中断：连不上守护进程；草稿保留"
    );
    assert_eq!(
        session.model.draft,
        Draft {
            control_enabled: Some(false),
            target_cpu: Some(31.0),
            memory_enabled: None,
            memory_target: Some(41.0),
            http_enabled: Some(false),
            schedule_enabled: Some(false),
        },
        "一个字段都不清"
    );
}

#[test]
fn a_later_status_refresh_does_not_wash_the_draft_away() {
    let daemon = FakeDaemon {
        control: RefCell::new(VecDeque::from([rejects("control.target_cpu", "出界")])),
        ..FakeDaemon::online()
    };
    let (mut session, _) = play(&daemon, &[Key::Edit, Key::Up, Key::Save]);
    session.step(None, 1_700_000_001_100);
    assert_eq!(
        session.model.draft.target_cpu,
        Some(31.0),
        "下一秒的 GET /api/status 不冲掉未保存的草稿"
    );
    assert_eq!(session.model.mode, Mode::Edit);
}

#[test]
fn the_readonly_keys_explain_themselves_without_sending() {
    let daemon = FakeDaemon::online();
    let (session, _) = play(&daemon, &[Key::Toggle, Key::Up, Key::Http]);
    assert!(daemon.puts().is_empty());
    assert_eq!(
        session.model.notice.as_ref().unwrap().text,
        "只读模式：按 e 进入编辑后修改"
    );
}

#[test]
fn the_full_journey_edits_switches_views_and_confirms_the_leave() {
    let daemon = FakeDaemon::online();
    let (session, console) = play(
        &daemon,
        &[Key::Edit, Key::Up, Key::SwitchView, Key::Escape, Key::Yes],
    );
    assert!(daemon.puts().is_empty(), "全程没保存");
    // e 之后落在设置视图，Tab 去了展示视图，Esc 带脏草稿进确认，y 丢弃回查看
    let views: Vec<(Mode, View)> = console
        .frames
        .iter()
        .map(|frame| (frame.mode, frame.view))
        .collect();
    assert_eq!(
        views,
        [
            (Mode::View, View::Dash),
            (Mode::Edit, View::Settings),
            (Mode::Edit, View::Settings),
            (Mode::Edit, View::Dash),
            (Mode::Edit, View::Dash),
            (Mode::View, View::Dash),
        ]
    );
    assert!(session.model.draft.is_clean());
    assert!(!session.model.should_quit, "Esc 的确认是回查看，不是退出");
}

#[test]
fn a_dirty_quit_confirms_first_and_can_be_cancelled() {
    let daemon = FakeDaemon::online();
    let (session, _) = play(&daemon, &[Key::Edit, Key::Up, Key::Quit, Key::No]);
    assert!(!session.model.should_quit, "n 取消：面板还在");
    assert_eq!(session.model.mode, Mode::Edit);
    assert_eq!(session.model.draft.target_cpu, Some(31.0));
    let (session, _) = play(&daemon, &[Key::Edit, Key::Up, Key::Quit, Key::Yes]);
    assert!(session.model.should_quit, "y 照办：退出");
    // Ctrl-C 不确认
    let (session, _) = play(&daemon, &[Key::Edit, Key::Up, Key::ForceQuit]);
    assert!(session.model.should_quit);
}

#[test]
fn the_first_frame_already_shows_the_state() {
    let daemon = FakeDaemon::online();
    let (_, console) = play(&daemon, &[]);
    let first = &console.frames[0];
    let status = first.status.as_ref().expect("第一帧就有状态");
    assert_eq!(
        (
            status.control.target_cpu,
            first.events.len(),
            first.history.len()
        ),
        (30.0, 1, 1)
    );
    assert_eq!(
        daemon.requests(),
        [
            "GET /api/status",
            "GET /api/events?limit=50",
            "GET /api/history?from=1699999100000&to=1700000000000"
        ]
    );
}

#[test]
fn a_failing_refresh_keeps_the_data_and_says_why() {
    let daemon = FakeDaemon {
        events_down: true,
        ..FakeDaemon::online()
    };
    let mut session = Session::new(&daemon);
    // 事件取不到不算连不上：状态在，面板照样开
    session.load(10_000).unwrap();
    assert_eq!(session.model.shown_control(), (true, 30.0));
    assert_eq!(
        session.model.notice.as_ref().unwrap().text,
        "取事件失败：历史与事件暂不可用"
    );
}

#[test]
fn history_is_requested_for_the_current_window() {
    let daemon = FakeDaemon::online();
    let mut session = Session::new(&daemon);
    session.refresh_history(1_700_000_000_000);
    session.refresh_history(1_700_000_000_100);
    assert_eq!(
        daemon.requests(),
        [
            "GET /api/history?from=1699999100000&to=1700000000000",
            "GET /api/history?from=1699999100100&to=1700000000100"
        ]
    );
}

#[test]
fn refreshes_happen_on_schedule() {
    let daemon = FakeDaemon::online();
    let mut session = Session::new(&daemon);
    session.load(10_000).unwrap();
    assert_eq!(daemon.requests().len(), 3);
    // 还没到点：什么都不取
    session.step(None, 10_500);
    assert_eq!(daemon.requests().len(), 3);
    assert_eq!(session.wait(10_500), Duration::from_millis(250));
    // 一秒到点：取状态与事件，不取历史
    session.step(None, 11_000);
    assert_eq!(
        daemon.requests()[3..],
        ["GET /api/status", "GET /api/events?limit=50"]
    );
    // 五秒到点：三个都取
    session.step(None, 15_000);
    assert_eq!(
        daemon.requests()[5..],
        [
            "GET /api/status",
            "GET /api/events?limit=50",
            "GET /api/history?from=-885000&to=15000"
        ]
    );
    // 下一次刷新在一秒之后，但最多只等 250 毫秒：窗口大小变了要尽快重画
    assert_eq!(session.wait(15_001), Duration::from_millis(250));
    assert_eq!(session.wait(15_900), Duration::from_millis(100));
}

#[test]
fn changing_the_window_refetches_history_right_away() {
    let daemon = FakeDaemon::online();
    let mut session = Session::new(&daemon);
    session.load(10_000).unwrap();
    session.step(Some(Key::Digit(1)), 10_200);
    assert_eq!(
        daemon.requests()[3..],
        ["GET /api/history?from=-289800&to=10200"]
    );
    assert_eq!(session.model.window, Window::Min5);
    // 已经在 5 分钟窗口上再按 `1`：什么都不发
    session.step(Some(Key::Digit(1)), 10_300);
    assert_eq!(daemon.requests().len(), 4);
}

#[test]
fn drive_stops_on_quit_and_passes_terminal_errors_through() {
    let daemon = FakeDaemon::online();
    let mut session = Session::new(&daemon);
    session.load(now_ms()).unwrap();
    let mut console = Scripted::default();
    drive(&mut console, &mut session).unwrap();
    assert!(session.model.should_quit);
    assert_eq!(console.frames.len(), 2, "进来时一帧，按下退出之后收尾一帧");

    struct Broken;
    impl Console for Broken {
        fn draw(&mut self, _model: &Model, _now_ms: i64) -> io::Result<()> {
            Err(io::Error::other("终端断了"))
        }

        fn next_key(&mut self, _timeout: Duration) -> io::Result<Option<Key>> {
            Ok(None)
        }
    }
    let mut session = Session::new(&daemon);
    session.load(now_ms()).unwrap();
    assert_eq!(
        drive(&mut Broken, &mut session).unwrap_err().to_string(),
        "终端断了"
    );
}

/// 测试里读「画面上的控制状态」：(是否启用, 目标)。
trait Shown {
    fn shown_control(&self) -> (bool, f32);
}

impl Shown for Model {
    fn shown_control(&self) -> (bool, f32) {
        let control = &self.status.as_ref().expect("已有状态").control;
        (control.enabled, control.target_cpu)
    }
}

/// Windows 第一步（规格 §7）：维持开关不可用——开关键就地提示，草稿不动，保存无请求。
#[test]
fn on_windows_step_one_the_maintenance_switches_only_show_a_notice() {
    let daemon = FakeDaemon {
        status: StatusResponse {
            platform: PlatformView {
                os: "windows".into(),
                maintenance: "unsupported".into(),
            },
            ..FakeDaemon::online().status
        },
        ..Default::default()
    };
    let (session, console) = play(&daemon, &[Key::Edit, Key::Toggle, Key::Memory, Key::Save]);
    assert!(
        daemon.puts().is_empty(),
        "不给不可用的开关发请求：{:?}",
        daemon.requests()
    );
    let cpu_note = console.frames[2].notice.as_ref().expect("CPU 开关要有提示");
    assert!(
        cpu_note.text.contains("Windows 第一步：负载维持不可用"),
        "{}",
        cpu_note.text
    );
    let memory_note = console.frames[3].notice.as_ref().expect("内存开关要有提示");
    assert!(
        memory_note.text.contains("Windows 第一步：内存维持不可用"),
        "{}",
        memory_note.text
    );
    // 草稿没动，保存时如实说「没有要保存的修改」
    assert!(
        session
            .model
            .notice
            .as_ref()
            .is_some_and(|note| note.text.contains("没有要保存的修改")),
        "{:?}",
        session.model.notice
    );
}

#[test]
fn on_a_capable_platform_the_switches_keep_working() {
    let daemon = FakeDaemon::online();
    let (_, _) = play(&daemon, &[Key::Edit, Key::Toggle, Key::Save]);
    assert!(
        daemon
            .puts()
            .iter()
            .any(|request| request.starts_with("PUT /api/control")
                && request.contains("\"enabled\":false")),
        "平台能力支持时行为与现状一致：{:?}",
        daemon.requests()
    );
}
