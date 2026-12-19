//! TUI 的事件循环：按节奏取状态、历史与事件，把按键变成请求。
//! 只经 `Console` 与 `Api` 两个接口碰外面，所以能用假终端与假守护进程测。

use std::ffi::OsStr;
use std::io;
use std::process::ExitCode;
use std::time::Duration;

use crate::client::{Client, ClientError};
use resguard_api::proto::{
    ControlPatch, ControlView, EventDto, HistoryPointDto, HttpPatch, HttpView, MemoryPatch,
    MemoryView, Patch, SchedulePatch, ScheduleView, StatusResponse,
};
use resguard_core::time::now_ms;

use super::console::{Console, TermConsole};
use super::model::{Key, Model, Request};

/// 状态与事件多久取一次（毫秒）。
const STATUS_EVERY_MS: i64 = 1_000;
/// 历史多久取一次（毫秒）。
const HISTORY_EVERY_MS: i64 = 5_000;
/// 事件列表最多取多少条。
const EVENT_LIMIT: u32 = 50;
/// 等按键时最多等这么久（毫秒）。到点要回去重画：窗口大小变了、提示过期了。
const LONGEST_WAIT_MS: i64 = 250;

/// 事件循环对守护进程的全部要求。`Client` 实现了它；测试给一个照脚本应答的。
pub trait Api {
    fn status(&self) -> Result<StatusResponse, ClientError>;
    fn events(&self, limit: Option<u32>) -> Result<Vec<EventDto>, ClientError>;
    fn history(
        &self,
        from_ms: Option<i64>,
        to_ms: Option<i64>,
    ) -> Result<Vec<HistoryPointDto>, ClientError>;
    fn control(&self, patch: &ControlPatch) -> Result<ControlView, ClientError>;
    fn set_memory(&self, patch: &MemoryPatch) -> Result<MemoryView, ClientError>;
    fn set_http(&self, patch: &HttpPatch) -> Result<HttpView, ClientError>;
    fn set_schedule(&self, patch: &SchedulePatch) -> Result<ScheduleView, ClientError>;
}

impl Api for Client {
    fn status(&self) -> Result<StatusResponse, ClientError> {
        Client::status(self)
    }

    fn events(&self, limit: Option<u32>) -> Result<Vec<EventDto>, ClientError> {
        Client::events(self, limit)
    }

    fn history(
        &self,
        from_ms: Option<i64>,
        to_ms: Option<i64>,
    ) -> Result<Vec<HistoryPointDto>, ClientError> {
        Client::history(self, from_ms, to_ms)
    }

    fn control(&self, patch: &ControlPatch) -> Result<ControlView, ClientError> {
        Client::control(self, patch)
    }

    fn set_memory(&self, patch: &MemoryPatch) -> Result<MemoryView, ClientError> {
        Client::set_memory(self, patch)
    }

    fn set_http(&self, patch: &HttpPatch) -> Result<HttpView, ClientError> {
        Client::set_http(self, patch)
    }

    fn set_schedule(&self, patch: &SchedulePatch) -> Result<ScheduleView, ClientError> {
        Client::set_schedule(self, patch)
    }
}

/// 一次面板会话：连着的守护进程，加上面板上现在的样子。
pub struct Session<'a> {
    api: &'a dyn Api,
    pub model: Model,
    /// 上一次取到状态的时刻（Unix 毫秒）。
    refreshed_ms: i64,
    /// 上一次取到历史的时刻。
    history_ms: i64,
}

impl<'a> Session<'a> {
    pub fn new(api: &'a dyn Api) -> Self {
        Self {
            api,
            model: Model::new(),
            refreshed_ms: 0,
            history_ms: 0,
        }
    }

    /// 刚连上时取齐一次。取不到状态（守护进程刚好退出了）才算失败；
    /// 历史与事件取不到只是提示——存储降级的时候它们本来就拿不到，面板照样能看。
    pub fn load(&mut self, now_ms: i64) -> Result<(), ClientError> {
        self.refresh_status(now_ms)?;
        self.refresh_events(now_ms);
        self.refresh_history(now_ms);
        Ok(())
    }

    /// 走一步：先处理按键（按键引起的请求当场发出去），再看哪些数据到点该刷新了。
    pub fn step(&mut self, key: Option<Key>, now_ms: i64) {
        if let Some(key) = key {
            self.press(key, now_ms);
        }
        if now_ms - self.refreshed_ms >= STATUS_EVERY_MS {
            // 周期刷新取不到状态不算失败：提示留在面板上，下一秒再试
            let _ = self.refresh_status(now_ms);
            self.refresh_events(now_ms);
        }
        if now_ms - self.history_ms >= HISTORY_EVERY_MS {
            self.refresh_history(now_ms);
        }
    }

    /// 到下一次该刷新还有多久。最多等 `LONGEST_WAIT_MS`。
    pub fn wait(&self, now_ms: i64) -> Duration {
        let until_status = self.refreshed_ms + STATUS_EVERY_MS - now_ms;
        let until_history = self.history_ms + HISTORY_EVERY_MS - now_ms;
        Duration::from_millis(until_status.min(until_history).clamp(0, LONGEST_WAIT_MS) as u64)
    }

    fn press(&mut self, key: Key, now_ms: i64) {
        let (model, request) = std::mem::take(&mut self.model).on_key(key, now_ms);
        self.model = model;
        match request {
            // 换了时间窗：旧的历史已经清掉，马上取新的
            Some(Request::Reload) => self.refresh_history(now_ms),
            Some(request) => self.send(request, now_ms),
            None => {}
        }
    }

    /// 发一个请求：按请求类型分派到对应的端点。
    fn send(&mut self, request: Request, now_ms: i64) {
        match request {
            Request::SetEnabled(_) | Request::SetTarget(_) => self.send_control(request, now_ms),
            Request::SetMemoryEnabled(enabled) => self.send_memory(
                MemoryPatch {
                    enabled: Patch::Set(Some(enabled)),
                    target_percent: Patch::Keep,
                },
                now_ms,
            ),
            Request::SetMemoryTarget(target_percent) => self.send_memory(
                MemoryPatch {
                    enabled: Patch::Keep,
                    target_percent: Patch::Set(Some(target_percent)),
                },
                now_ms,
            ),
            Request::SetHttpEnabled(enabled) => {
                let patch = HttpPatch {
                    enabled: Patch::Set(Some(enabled)),
                };
                let model = std::mem::take(&mut self.model);
                self.model = match self.api.set_http(&patch) {
                    Ok(view) => model.apply_http(view),
                    Err(error) => model.failed("HTTP 请求", &error, now_ms),
                };
            }
            Request::SetScheduleEnabled(enabled) => {
                let patch = SchedulePatch {
                    enabled: Patch::Set(Some(enabled)),
                };
                let model = std::mem::take(&mut self.model);
                self.model = match self.api.set_schedule(&patch) {
                    Ok(view) => model.apply_schedule(view),
                    Err(error) => model.failed("计划请求", &error, now_ms),
                };
            }
            // 换时间窗的取历史已经在 press 里就地处理了
            Request::Reload => {}
        }
    }

    /// 发一个内存请求（开关与目标共用）。应答直接换掉状态里的那一段；
    /// 被拒绝就把原因写到提示行，数字不动。
    fn send_memory(&mut self, patch: MemoryPatch, now_ms: i64) {
        let model = std::mem::take(&mut self.model);
        self.model = match self.api.set_memory(&patch) {
            Ok(view) => model.apply_memory(view),
            Err(error) => model.failed("内存请求", &error, now_ms),
        };
    }

    /// 发一个控制请求。应答直接换掉状态里的那一段；被拒绝就把原因写到提示行，数字不动。
    fn send_control(&mut self, request: Request, now_ms: i64) {
        let patch = match request {
            Request::SetEnabled(enabled) => ControlPatch {
                enabled: Patch::Set(Some(enabled)),
                target_cpu: Patch::Keep,
            },
            Request::SetTarget(target_cpu) => ControlPatch {
                enabled: Patch::Keep,
                target_cpu: Patch::Set(Some(target_cpu)),
            },
            _ => return,
        };
        let model = std::mem::take(&mut self.model);
        self.model = match self.api.control(&patch) {
            Ok(view) => model.apply_control(view),
            Err(error) => model.failed("控制请求", &error, now_ms),
        };
    }

    fn refresh_status(&mut self, now_ms: i64) -> Result<(), ClientError> {
        match self.api.status() {
            Ok(status) => {
                self.model = std::mem::take(&mut self.model).with_status(status, now_ms);
                self.refreshed_ms = now_ms;
                Ok(())
            }
            // 取不到：旧数据留着，把原因告诉看的人；只有刚连上那次算失败
            Err(error) => {
                self.show_failure("取状态", &error, now_ms);
                Err(error)
            }
        }
    }

    fn refresh_events(&mut self, now_ms: i64) {
        match self.api.events(Some(EVENT_LIMIT)) {
            Ok(events) => self.model = std::mem::take(&mut self.model).with_events(events),
            Err(error) => self.show_failure("取事件", &error, now_ms),
        }
    }

    fn refresh_history(&mut self, now_ms: i64) {
        let (from, to) = self.model.range(now_ms);
        match self.api.history(Some(from), Some(to)) {
            Ok(history) => {
                self.model = std::mem::take(&mut self.model).with_history(history);
                self.history_ms = now_ms;
            }
            Err(error) => self.show_failure("取历史", &error, now_ms),
        }
    }

    fn show_failure(&mut self, what: &str, error: &ClientError, now_ms: i64) {
        self.model = std::mem::take(&mut self.model).failed(what, error, now_ms);
    }
}

/// 事件循环：画一帧，等一次按键，走一步。终端出错，或看的人按了退出，就结束。
pub fn drive(console: &mut dyn Console, session: &mut Session) -> io::Result<()> {
    loop {
        console.draw(&session.model, now_ms())?;
        if session.model.should_quit {
            return Ok(());
        }
        let key = console.next_key(session.wait(now_ms()))?;
        session.step(key, now_ms());
    }
}

/// `resguard tui`：连上守护进程，取齐第一屏，进终端面板；出来时终端恢复原样。
pub fn run(xdg_runtime_dir: Option<&OsStr>) -> ExitCode {
    // 先连、后进面板：连不上时，错误打在普通的屏幕上
    let client = match Client::connect(xdg_runtime_dir) {
        Ok(client) => client,
        Err(error) => return report(Err(error)),
    };
    let mut session = Session::new(&client);
    if let Err(error) = session.load(now_ms()) {
        return report(Err(error));
    }
    let mut console = match TermConsole::new() {
        Ok(console) => console,
        Err(error) => return report(Err(ClientError::Io(error.to_string()))),
    };
    // 先恢复终端，再把面板里出的事写到 stderr 上
    let outcome = drive(&mut console, &mut session);
    drop(console);
    report(outcome.map_err(|error| ClientError::Io(error.to_string())))
}

/// 正常退出是 0；出错把原因写到 stderr（`resguard: 原因`），退出码 1。
fn report(result: Result<(), ClientError>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("resguard: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::VecDeque;

    use resguard_api::proto::{ErrorBody, TargetBounds};

    use super::super::model::Window;

    /// 照脚本应答的假守护进程：记下每一个请求。
    #[derive(Default)]
    struct FakeDaemon {
        status: StatusResponse,
        /// `PUT /api/control` 的应答，按次序给。脚本用完还有请求，是测试写错了。
        control: RefCell<VecDeque<Result<ControlView, ClientError>>>,
        /// 事件端点是不是回 503（存储降级中）。
        events_down: bool,
        requests: RefCell<Vec<String>>,
    }

    impl FakeDaemon {
        /// 控制开着、目标 30%，步进边界 1–99（全范围）；内存开着、目标 40%。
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
                    ..Default::default()
                },
                ..Default::default()
            }
        }

        fn accepts(view: ControlView) -> Result<ControlView, ClientError> {
            Ok(view)
        }

        fn rejects(field: &str, message: &str) -> Result<ControlView, ClientError> {
            Err(ClientError::Api(ErrorBody {
                code: "bad_request".into(),
                message: message.into(),
                field: field.into(),
            }))
        }

        fn requests(&self) -> Vec<String> {
            self.requests.borrow().clone()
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
                .expect("控制请求没有安排应答")
        }

        fn set_memory(&self, patch: &MemoryPatch) -> Result<MemoryView, ClientError> {
            self.requests.borrow_mut().push(format!(
                "PUT /api/memory {}",
                serde_json::to_string(patch).unwrap()
            ));
            Ok(MemoryView {
                enabled: patch
                    .enabled
                    .applied(Some(self.status.memory.enabled))
                    .unwrap(),
                target_percent: patch
                    .target_percent
                    .applied(Some(self.status.memory.target_percent))
                    .unwrap(),
                // 边界由配置决定，应答原样带回夹具里的那份
                target_bounds: self.status.memory.target_bounds,
                ..Default::default()
            })
        }

        fn set_schedule(&self, patch: &SchedulePatch) -> Result<ScheduleView, ClientError> {
            self.schedule_answer(patch)
        }

        fn set_http(&self, patch: &HttpPatch) -> Result<HttpView, ClientError> {
            self.requests.borrow_mut().push(format!(
                "PUT /api/http {}",
                serde_json::to_string(patch).unwrap()
            ));
            Ok(HttpView {
                enabled: matches!(patch.enabled, Patch::Set(Some(true))),
                ..Default::default()
            })
        }
    }

    impl FakeDaemon {
        fn schedule_answer(&self, patch: &SchedulePatch) -> Result<ScheduleView, ClientError> {
            self.requests.borrow_mut().push(format!(
                "PUT /api/schedule {}",
                serde_json::to_string(patch).unwrap()
            ));
            Ok(ScheduleView {
                enabled: matches!(patch.enabled, Patch::Set(Some(true))),
                ..self.status.schedule.clone().unwrap_or_default()
            })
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

    #[test]
    fn pressing_p_sends_schedule_switch_and_applies_the_answer() {
        let daemon = FakeDaemon {
            status: StatusResponse {
                schedule: Some(resguard_api::proto::ScheduleView {
                    enabled: true,
                    ..Default::default()
                }),
                ..FakeDaemon::online().status
            },
            ..Default::default()
        };
        let (session, _) = play(&daemon, &[Key::Schedule]);
        assert!(daemon
            .requests()
            .contains(&"PUT /api/schedule {\"enabled\":false}".into()));
        assert!(!session.model.status.unwrap().schedule.unwrap().enabled);
    }

    #[test]
    fn pressing_m_and_h_puts_the_switch_patches() {
        let daemon = FakeDaemon::online();
        let (_, console) = play(&daemon, &[Key::Memory, Key::Http]);
        let puts: Vec<String> = daemon
            .requests()
            .into_iter()
            .filter(|request| request.starts_with("PUT"))
            .collect();
        assert_eq!(
            puts,
            [
                "PUT /api/memory {\"enabled\":false}",
                "PUT /api/http {\"enabled\":true}"
            ]
        );
        // 应答写回了状态：内存开关翻到 false（夹具里内存是开着的，m 发的是取反）
        let last = console.frames.last().unwrap();
        assert!(!last.status.as_ref().unwrap().memory.enabled);
    }

    #[test]
    fn right_and_left_put_the_memory_target_patch() {
        let daemon = FakeDaemon::online();
        let (_, console) = play(&daemon, &[Key::MemoryUp, Key::MemoryDown]);
        let puts: Vec<String> = daemon
            .requests()
            .into_iter()
            .filter(|request| request.starts_with("PUT"))
            .collect();
        assert_eq!(
            puts,
            [
                "PUT /api/memory {\"target_percent\":41.0}",
                "PUT /api/memory {\"target_percent\":40.0}"
            ]
        );
        // 应答写回了状态：目标先到 41 再回 40
        let shown: Vec<f32> = console
            .frames
            .iter()
            .map(|frame| frame.status.as_ref().unwrap().memory.target_percent)
            .collect();
        assert_eq!(shown, [40.0, 41.0, 40.0]);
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
    fn keys_put_the_request_and_the_answer_replaces_the_control_section() {
        let daemon = FakeDaemon {
            control: RefCell::new(VecDeque::from([
                FakeDaemon::accepts(ControlView {
                    enabled: false,
                    target_cpu: 30.0,
                    target_bounds: Some(TargetBounds { low: 1, high: 99 }),
                    overridden: true,
                    ..Default::default()
                }),
                FakeDaemon::accepts(ControlView {
                    enabled: false,
                    target_cpu: 31.0,
                    target_bounds: Some(TargetBounds { low: 1, high: 99 }),
                    overridden: true,
                    ..Default::default()
                }),
                FakeDaemon::accepts(ControlView {
                    enabled: false,
                    target_cpu: 32.0,
                    target_bounds: Some(TargetBounds { low: 1, high: 99 }),
                    overridden: true,
                    ..Default::default()
                }),
            ])),
            ..FakeDaemon::online()
        };
        let (_, console) = play(&daemon, &[Key::Toggle, Key::Up, Key::Up]);
        let puts: Vec<String> = daemon
            .requests()
            .into_iter()
            .filter(|request| request.starts_with("PUT"))
            .collect();
        assert_eq!(
            puts,
            [
                "PUT /api/control {\"enabled\":false}",
                "PUT /api/control {\"target_cpu\":31.0}",
                "PUT /api/control {\"target_cpu\":32.0}"
            ]
        );
        // 每次按键之后画的那一帧上，是守护进程应答里的值
        let shown: Vec<(bool, f32)> = console
            .frames
            .iter()
            .map(|frame| frame.shown_control())
            .collect();
        assert_eq!(
            shown,
            [(true, 30.0), (false, 30.0), (false, 31.0), (false, 32.0)]
        );
    }

    #[test]
    fn a_rejected_request_keeps_the_old_value_and_explains() {
        let daemon = FakeDaemon {
            control: RefCell::new(VecDeque::from([FakeDaemon::rejects(
                "control.deadband",
                "必须小于 min(target_cpu, 100 − target_cpu)，实际 5",
            )])),
            ..FakeDaemon::online()
        };
        let (session, console) = play(&daemon, &[Key::Up]);
        assert_eq!(console.frames.last().unwrap().shown_control(), (true, 30.0));
        assert_eq!(
            session.model.notice.as_ref().unwrap().text,
            "控制请求失败：control.deadband：必须小于 min(target_cpu, 100 − target_cpu)，实际 5"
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
}
