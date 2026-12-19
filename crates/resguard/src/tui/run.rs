//! TUI 的事件循环：按节奏取状态、历史与事件，把按键变成请求。
//! 只经 `Console` 与 `Api` 两个接口碰外面，所以能用假终端与假守护进程测。
//! 模式化后配置键只改草稿；真正发 PUT 的只有 `w` 的保存（设计 D-07–D-11）。

use std::ffi::OsStr;
use std::io;
use std::process::ExitCode;
use std::time::Duration;

use crate::client::{Client, ClientError};
use resguard_api::proto::{
    ControlPatch, ControlView, EventDto, HistoryPointDto, HttpPatch, HttpView, MemoryPatch,
    MemoryView, SchedulePatch, ScheduleView, StatusResponse,
};
use resguard_core::time::now_ms;

use super::console::{Console, TermConsole};
use super::model::{Group, GroupAnswer, Key, Model, Request, SavePlan};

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

    /// 走一步：先处理按键（保存当场发出去），再看哪些数据到点该刷新了。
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
            Some(Request::SaveDraft(plan)) => self.save(plan),
            None => {}
        }
    }

    /// 保存草稿（D-07–D-11）：按 control → memory → http → schedule 的固定顺序发，
    /// 组内合并成一个 PUT，只发有改动的组（清单在 `SavePlan` 里已经排好）。
    /// 400 继续发完余组（D-09）；传输类错误立即中止（D-10）；结束后把总结写到提示行，
    /// 面板留在编辑模式（D-08）。
    fn save(&mut self, plan: SavePlan) {
        let mut saved = 0_usize;
        let mut rejected = 0_usize;
        let mut unwritten = false;
        let mut aborted: Option<ClientError> = None;
        if let Some(patch) = plan.control {
            match self.api.control(&patch) {
                Ok(view) => {
                    unwritten |= view.overridden;
                    self.model = std::mem::take(&mut self.model)
                        .group_saved(Group::Control, GroupAnswer::Control(view));
                    saved += 1;
                }
                Err(ClientError::Api(body)) => {
                    let error = ClientError::Api(body);
                    self.model =
                        std::mem::take(&mut self.model).group_rejected(Group::Control, &error);
                    rejected += 1;
                }
                Err(error) => aborted = Some(error),
            }
        }
        if aborted.is_none() {
            if let Some(patch) = plan.memory {
                match self.api.set_memory(&patch) {
                    Ok(view) => {
                        unwritten |= view.overridden;
                        self.model = std::mem::take(&mut self.model)
                            .group_saved(Group::Memory, GroupAnswer::Memory(view));
                        saved += 1;
                    }
                    Err(ClientError::Api(body)) => {
                        let error = ClientError::Api(body);
                        self.model =
                            std::mem::take(&mut self.model).group_rejected(Group::Memory, &error);
                        rejected += 1;
                    }
                    Err(error) => aborted = Some(error),
                }
            }
        }
        if aborted.is_none() {
            if let Some(patch) = plan.http {
                match self.api.set_http(&patch) {
                    Ok(view) => {
                        unwritten |= view.overridden;
                        self.model = std::mem::take(&mut self.model)
                            .group_saved(Group::Http, GroupAnswer::Http(view));
                        saved += 1;
                    }
                    Err(ClientError::Api(body)) => {
                        let error = ClientError::Api(body);
                        self.model =
                            std::mem::take(&mut self.model).group_rejected(Group::Http, &error);
                        rejected += 1;
                    }
                    Err(error) => aborted = Some(error),
                }
            }
        }
        if aborted.is_none() {
            if let Some(patch) = plan.schedule {
                match self.api.set_schedule(&patch) {
                    Ok(view) => {
                        unwritten |= view.overridden;
                        self.model = std::mem::take(&mut self.model)
                            .group_saved(Group::Schedule, GroupAnswer::Schedule(view));
                        saved += 1;
                    }
                    Err(ClientError::Api(body)) => {
                        let error = ClientError::Api(body);
                        self.model =
                            std::mem::take(&mut self.model).group_rejected(Group::Schedule, &error);
                        rejected += 1;
                    }
                    Err(error) => aborted = Some(error),
                }
            }
        }
        // 四个 PUT 是串行 IO，可能花掉好几秒；总结的保留期从收尾时刻起算，
        // 免得按下 w 到画出结果之间隔太久，总结一画出来就已过期。
        self.model = std::mem::take(&mut self.model).save_summarized(
            saved,
            rejected,
            aborted.as_ref(),
            unwritten,
            now_ms(),
        );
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
#[path = "run_tests.rs"]
mod tests;
