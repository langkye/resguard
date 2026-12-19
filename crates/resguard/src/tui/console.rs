//! TUI 的终端：真终端与测试用的假终端共用的接口，外加按键翻译。

use std::io::{self, IsTerminal};
use std::time::Duration;

use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};

use super::model::{Key, Model};

/// 事件循环对终端的全部要求。
pub trait Console {
    /// 画一帧。
    fn draw(&mut self, model: &Model, now_ms: i64) -> io::Result<()>;
    /// 等一次按键，最多等 `timeout`。等到超时是 `None`。
    fn next_key(&mut self, timeout: Duration) -> io::Result<Option<Key>>;
}

/// 真终端：进入备用屏幕与原始模式，离开时恢复。
pub struct TermConsole {
    terminal: ratatui::DefaultTerminal,
}

impl TermConsole {
    /// stdout 不是终端（被重定向，或在管道里）时拒绝启动：这时进原始模式会把输出搞乱。
    pub fn new() -> io::Result<Self> {
        if !io::stdout().is_terminal() {
            return Err(io::Error::other(
                "stdout 不是终端：面板要画在终端里，不能重定向到文件或管道",
            ));
        }
        Ok(Self {
            terminal: ratatui::try_init()?,
        })
    }
}

impl Drop for TermConsole {
    /// 不论怎么离开（出错也一样），都把终端恢复原样。
    fn drop(&mut self) {
        let _ = ratatui::try_restore();
    }
}

impl Console for TermConsole {
    fn draw(&mut self, model: &Model, now_ms: i64) -> io::Result<()> {
        self.terminal
            .draw(|frame| super::view::draw(frame, model, now_ms))?;
        Ok(())
    }

    fn next_key(&mut self, timeout: Duration) -> io::Result<Option<Key>> {
        if crossterm::event::poll(timeout)? {
            Ok(key_of(crossterm::event::read()?))
        } else {
            Ok(None)
        }
    }
}

/// 终端事件 → 面板的按键。只认「按下」，不认松开；修饰键只接受 Shift（`+` 要靠它打出来）。
/// `q` 与 `Esc` 分开翻译（模式化后语义不同，D-02）；`Ctrl-C` 是强退。
pub fn key_of(event: Event) -> Option<Key> {
    let Event::Key(key) = event else {
        return None;
    };
    if key.kind != KeyEventKind::Press {
        return None;
    }
    // 原始模式下终端不再自己处理 Ctrl-C：任何时候都是无条件强退（A-05）
    if key.code == KeyCode::Char('c') && key.modifiers == KeyModifiers::CONTROL {
        return Some(Key::ForceQuit);
    }
    let unmodified = key.modifiers == KeyModifiers::NONE || key.modifiers == KeyModifiers::SHIFT;
    if !unmodified {
        return None;
    }
    match key.code {
        KeyCode::Char('q') => Some(Key::Quit),
        KeyCode::Esc => Some(Key::Escape),
        KeyCode::Char('s') => Some(Key::Toggle),
        KeyCode::Char('+') | KeyCode::Char('=') | KeyCode::Up => Some(Key::Up),
        KeyCode::Char('-') | KeyCode::Char('_') | KeyCode::Down => Some(Key::Down),
        KeyCode::Char(digit @ '1'..='5') => Some(Key::Digit(digit as u8 - b'0')),
        KeyCode::Tab => Some(Key::SwitchView),
        KeyCode::Char('m') => Some(Key::Memory),
        KeyCode::Left => Some(Key::MemoryDown),
        KeyCode::Right => Some(Key::MemoryUp),
        KeyCode::Char('h') => Some(Key::Http),
        KeyCode::Char('p') => Some(Key::Schedule),
        KeyCode::Char('e') => Some(Key::Edit),
        KeyCode::Char('w') => Some(Key::Save),
        KeyCode::Char('y') => Some(Key::Yes),
        KeyCode::Char('n') => Some(Key::No),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyEvent;

    fn press(code: KeyCode, modifiers: KeyModifiers) -> Event {
        Event::Key(KeyEvent::new(code, modifiers))
    }

    #[test]
    fn p_toggles_the_schedule() {
        assert_eq!(
            key_of(press(KeyCode::Char('p'), KeyModifiers::NONE)),
            Some(Key::Schedule)
        );
    }

    #[test]
    fn the_documented_keys_are_recognized() {
        assert_eq!(
            key_of(press(KeyCode::Char('s'), KeyModifiers::NONE)),
            Some(Key::Toggle)
        );
        assert_eq!(
            key_of(press(KeyCode::Char('+'), KeyModifiers::SHIFT)),
            Some(Key::Up),
            "Shift 与 = 打出来的是 +"
        );
        assert_eq!(
            key_of(press(KeyCode::Char('='), KeyModifiers::NONE)),
            Some(Key::Up)
        );
        assert_eq!(
            key_of(press(KeyCode::Up, KeyModifiers::NONE)),
            Some(Key::Up)
        );
        assert_eq!(
            key_of(press(KeyCode::Char('-'), KeyModifiers::NONE)),
            Some(Key::Down)
        );
        assert_eq!(
            key_of(press(KeyCode::Down, KeyModifiers::NONE)),
            Some(Key::Down)
        );
        assert_eq!(
            key_of(press(KeyCode::Char('5'), KeyModifiers::NONE)),
            Some(Key::Digit(5))
        );
        assert_eq!(
            key_of(press(KeyCode::Tab, KeyModifiers::NONE)),
            Some(Key::SwitchView)
        );
        assert_eq!(
            key_of(press(KeyCode::Char('m'), KeyModifiers::NONE)),
            Some(Key::Memory)
        );
        assert_eq!(
            key_of(press(KeyCode::Char('h'), KeyModifiers::NONE)),
            Some(Key::Http)
        );
        assert_eq!(
            key_of(press(KeyCode::Right, KeyModifiers::NONE)),
            Some(Key::MemoryUp)
        );
        assert_eq!(
            key_of(press(KeyCode::Left, KeyModifiers::NONE)),
            Some(Key::MemoryDown)
        );
        assert_eq!(
            key_of(press(KeyCode::Char('q'), KeyModifiers::NONE)),
            Some(Key::Quit)
        );
        assert_eq!(
            key_of(press(KeyCode::Esc, KeyModifiers::NONE)),
            Some(Key::Escape),
            "Esc 与 q 分开翻译：编辑模式下语义不同（D-02）"
        );
        assert_eq!(
            key_of(press(KeyCode::Char('c'), KeyModifiers::CONTROL)),
            Some(Key::ForceQuit),
            "原始模式下终端不再自己处理 Ctrl-C：无条件强退"
        );
        assert_eq!(
            key_of(press(KeyCode::Char('e'), KeyModifiers::NONE)),
            Some(Key::Edit),
            "e 进编辑（D-04）"
        );
        assert_eq!(
            key_of(press(KeyCode::Char('w'), KeyModifiers::NONE)),
            Some(Key::Save),
            "w 保存草稿（D-05）"
        );
        assert_eq!(
            key_of(press(KeyCode::Char('y'), KeyModifiers::NONE)),
            Some(Key::Yes)
        );
        assert_eq!(
            key_of(press(KeyCode::Char('n'), KeyModifiers::NONE)),
            Some(Key::No)
        );
    }

    #[test]
    fn everything_else_is_ignored() {
        let held = Event::Key(KeyEvent::new_with_kind(
            KeyCode::Char('s'),
            KeyModifiers::NONE,
            KeyEventKind::Repeat,
        ));
        let released = Event::Key(KeyEvent::new_with_kind(
            KeyCode::Char('s'),
            KeyModifiers::NONE,
            KeyEventKind::Release,
        ));
        for event in [
            press(KeyCode::Char('x'), KeyModifiers::NONE),
            press(KeyCode::Char('z'), KeyModifiers::NONE),
            press(KeyCode::Char('i'), KeyModifiers::NONE),
            press(KeyCode::Char('9'), KeyModifiers::NONE),
            press(KeyCode::Char('s'), KeyModifiers::CONTROL),
            press(KeyCode::Enter, KeyModifiers::NONE),
            held,
            released,
            Event::Resize(80, 24),
        ] {
            assert_eq!(key_of(event), None);
        }
    }
}
