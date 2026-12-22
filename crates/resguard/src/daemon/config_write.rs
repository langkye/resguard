//! 运行时修改的写回（总览 §4）：读配置文件 → 按原文改几个键 → 校验 → 原子写回。
//!
//! 用 `toml_edit` 而不是 `toml`：它按原文的排版改值，注释、空行、键的顺序都原样保留；
//! `toml` 的序列化会把整个文件重排，注释全丢。

use std::ffi::OsString;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};

#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

use toml_edit::{DocumentMut, Item};

use resguard_core::config::{self, ConfigError};

/// 新建配置文件时的权限（unix 的 mode 位）：本人可读写，其他人只读。已有的文件照它原来的权限。
/// Windows 没有 mode 位：临时文件继承目录的 ACL，第一步不做 ACL 复制。
#[cfg(unix)]
const NEW_FILE_MODE: u32 = 0o644;

/// 写回失败的原因。每一项都让调用方按「修改只在内存里生效」处理，原因原样进 error 事件。
#[derive(Debug, Clone, PartialEq)]
pub enum WriteError {
    /// 没有配置文件可写：启动时哪里都没有配置文件，环境里又没有 `HOME` 与 `XDG_CONFIG_HOME`（Task 33 定写回的目标）。
    Nowhere,
    /// 现有的文件读不了（没有这个文件不算，那就新建）。
    Read(String),
    /// 现有的文件不是合法的 TOML，改不了。
    Parse(String),
    /// 改完的文本过不了配置校验，所以没写：多半是磁盘上的文件已经被改坏，只是还没重载到。
    Invalid(ConfigError),
    /// 写不进去：没有权限、文件系统只读、路径被占着。
    Write(String),
}

impl fmt::Display for WriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WriteError::Nowhere => write!(
                f,
                "没有配置文件可写：环境里没有 HOME，也没有 XDG_CONFIG_HOME"
            ),
            WriteError::Read(reason) => write!(f, "读不了配置文件：{reason}"),
            WriteError::Parse(reason) => write!(f, "配置文件不是合法的 TOML：{reason}"),
            WriteError::Invalid(error) => write!(f, "写回去会是一份不合法的配置：{error}"),
            WriteError::Write(reason) => write!(f, "写不了配置文件：{reason}"),
        }
    }
}

/// 读 `path`，按 `edit` 改，写回去。没有这个文件就新建。
///
/// 返回 `Some(写进去的字节)`：文件变了。返回 `None`：改完与原文一字不差，没有写。
/// 改完的文本先过一遍配置校验，通不过就不落盘：写进文件的一定是一份能用的配置。
pub fn update(
    path: &Path,
    edit: impl FnOnce(&mut DocumentMut),
) -> Result<Option<Vec<u8>>, WriteError> {
    let text = read(path)?;
    let mut doc: DocumentMut = text
        .parse::<DocumentMut>()
        .map_err(|error| WriteError::Parse(error.to_string()))?;
    edit(&mut doc);
    let updated = doc.to_string();
    if updated == text {
        return Ok(None);
    }
    config::parse(&updated).map_err(WriteError::Invalid)?;
    let path = real_path(path);
    write_atomically(&path, updated.as_bytes())
        .map_err(|error| WriteError::Write(error.to_string()))?;
    Ok(Some(updated.into_bytes()))
}

/// 把 `[table]` 里的 `key` 换成 `item`；键或表不存在就建出来（表追加在文件末尾）。
///
/// 已有的键只换值：键和它前面的注释不动，行尾注释挪到新值上。写成行内表（`table = { … }`）的也在里面改。
/// 不能写成 `doc["a"]["b"] = …`：表不存在时它建出来的是行内表，已有的值也不留着行尾注释。
pub fn put(doc: &mut DocumentMut, table: &str, key: &str, mut item: Item) {
    if !doc.get(table).is_some_and(Item::is_table_like) {
        doc.insert(table, toml_edit::table());
    }
    let section = doc
        .get_mut(table)
        .and_then(Item::as_table_like_mut)
        .expect("上一步保证了它是表");
    let slot = section.entry(key).or_insert(Item::None);
    if let (Some(before), Some(after)) = (slot.as_value(), item.as_value_mut()) {
        *after.decor_mut() = before.decor().clone();
    }
    *slot = item;
}

/// 修改单条计划的开关，兼容数组表与内联数组；计划被外部删除时，缺少触发字段的候选会被落盘前校验拒绝。
pub fn put_schedule(doc: &mut DocumentMut, mut item: Item) {
    if let Some(section) = doc
        .get_mut("schedule")
        .and_then(Item::as_array_of_tables_mut)
        .and_then(|a| a.get_mut(0))
    {
        let slot = section.entry("enabled").or_insert(Item::None);
        if let (Some(before), Some(after)) = (slot.as_value(), item.as_value_mut()) {
            *after.decor_mut() = before.decor().clone();
        }
        *slot = item;
        return;
    }
    if let Some(section) = doc
        .get_mut("schedule")
        .and_then(Item::as_array_mut)
        .and_then(|a| a.get_mut(0))
        .and_then(toml_edit::Value::as_inline_table_mut)
    {
        let mut new = item.as_value().expect("开关是布尔值").clone();
        if let Some(before) = section.get("enabled") {
            *new.decor_mut() = before.decor().clone();
        }
        section.insert("enabled", new);
        return;
    }
    let mut section = toml_edit::Table::new();
    section.insert("enabled", item);
    let mut tables = toml_edit::ArrayOfTables::new();
    tables.push(section);
    doc.insert("schedule", Item::ArrayOfTables(tables));
}

/// f32 → 写进 TOML 的 f64。直接换算会把 33.3 写成 `33.29999923706055`；
/// 取 f32 最短的十进制写法再读回 f64，写出来就是 `33.3`，解析回 f32 还是原来的值。
pub fn f64_for_toml(value: f32) -> f64 {
    let shortest = if value == value.trunc() {
        format!("{value:.1}")
    } else {
        format!("{value}")
    };
    shortest.parse().unwrap_or(f64::from(value))
}

/// 没有这个文件按空文档处理：第一次运行时修改会把文件建出来。
fn read(path: &Path) -> Result<String, WriteError> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(WriteError::Read(error.to_string())),
    }
}

/// 配置文件是指向别处的符号链接时（dotfiles 一类工具常这么管），改它指向的那个文件，不把链接换成普通文件。
fn real_path(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// 临时文件的位置：同目录下的 `<文件名>.<pid>.tmp`。带着 pid，两个实例共用同一个配置文件时互不干扰。
pub fn temporary_path(path: &Path) -> PathBuf {
    let mut temporary = OsString::from(path.as_os_str());
    temporary.push(format!(".{}.tmp", std::process::id()));
    PathBuf::from(temporary)
}

/// 先写同目录下的临时文件，再改名盖掉原文件：读文件的人不会读到写了一半的配置。
/// `pub(super)`：运行时副本的生成走同一条原子写。
pub(super) fn write_atomically(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let temporary = temporary_path(path);
    let written =
        write_temporary(path, &temporary, bytes).and_then(|()| fs::rename(&temporary, path));
    if written.is_err() {
        // 没写成的临时文件不留着
        let _ = fs::remove_file(&temporary);
    }
    written
}

fn write_temporary(_path: &Path, temporary: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    // 权限照原文件来：改名替换之后，文件的权限是临时文件的，不照搬就被换成新建时的结果
    // （unix 的 mode 位；Windows 没有 mode 位，临时文件继承目录的 ACL）
    #[cfg(unix)]
    options.mode(
        fs::metadata(_path)
            .map(|metadata| metadata.permissions().mode() & 0o777)
            .unwrap_or(NEW_FILE_MODE),
    );
    let mut file = options.open(temporary)?;
    // 落到盘上再改名：刚写回的修改不因为断电变成一个空文件
    file.write_all(bytes)?;
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::fixture::q;
    use toml_edit::value;

    /// 一份带注释、带空行的配置。写回之后，除了改的那个值，别的一个字符都不能变。
    const CONFIG: &str = "# ResGuard 配置\n\n[control]\nenabled = true\ntarget_cpu = 30.0  # 整机目标\ndeadband = 5.0\n\n[api]\nhttp_enabled = true\n";

    /// 把 `text` 写进临时目录里的 `config.toml`。临时目录活着，文件就在。
    fn file(text: &str) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, text).unwrap();
        (dir, path)
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap()
    }

    #[test]
    fn a_changed_value_keeps_comments_spacing_and_order() {
        let (_dir, path) = file(&q(CONFIG));
        let written = update(&path, |doc| put(doc, "control", "target_cpu", value(45.0))).unwrap();
        let expected = q("# ResGuard 配置\n\n[control]\nenabled = true\ntarget_cpu = 45.0  # 整机目标\ndeadband = 5.0\n\n[api]\nhttp_enabled = true\n");
        assert_eq!(read(&path), expected, "行尾注释留在原位，别的一个字符不变");
        assert_eq!(
            written.as_deref(),
            Some(expected.as_bytes()),
            "返回的就是写进去的字节"
        );
    }

    #[test]
    fn schedule_switch_keeps_array_table_and_inline_array_comments() {
        for text in [
            "[[schedule]]\nevery = \"2h\"\nduration = \"15m\"\nenabled = true # switch\n",
            "schedule = [{ every = \"2h\", duration = \"15m\", enabled = true }] # plan\n",
        ] {
            // 夹具与期望都过 q（Windows 第一步两个维持开关关着，规格 §7），unix 原样
            let (_dir, path) = file(&q(text));
            update(&path, |doc| put_schedule(doc, value(false))).unwrap();
            assert_eq!(read(&path), q(&text.replace("true", "false")));
        }
    }

    #[test]
    fn a_schedule_removed_from_disk_is_not_recreated_by_its_switch() {
        let (_dir, path) = file(CONFIG);
        assert!(matches!(
            update(&path, |doc| put_schedule(doc, value(false))),
            Err(WriteError::Invalid(_))
        ));
        assert_eq!(read(&path), CONFIG);
    }

    #[test]
    fn nothing_to_change_means_no_write() {
        let (_dir, path) = file(CONFIG);
        assert_eq!(update(&path, |_| {}).unwrap(), None);
    }

    #[test]
    fn a_new_key_joins_its_table_and_a_missing_table_is_created_at_the_end() {
        let (_dir, path) = file(&q("[store]\nretention_days = 7\n"));
        update(&path, |doc| put(doc, "control", "target_cpu", value(45.0))).unwrap();
        assert_eq!(
            read(&path),
            q("[store]\nretention_days = 7\n\n[control]\ntarget_cpu = 45.0\n"),
            "缺的键接在表的末尾（unix 上 [control] 整表是缺的，追加在文件末尾）"
        );
        update(&path, |doc| put(doc, "control", "deadband", value(2.5))).unwrap();
        assert_eq!(
            read(&path),
            q("[store]\nretention_days = 7\n\n[control]\ntarget_cpu = 45.0\ndeadband = 2.5\n"),
            "缺的键接在表的末尾"
        );
    }

    /// 「缺的表」在 Windows 上由 `q` 预先补齐（两个维持表必须存在，规格 §7），
    /// 这里用 `[api]` 单独验证追加语义。
    #[test]
    fn a_missing_table_is_created_at_the_end() {
        let (_dir, path) = file(&q("[store]\nretention_days = 7\n"));
        update(&path, |doc| put(doc, "api", "http_enabled", value(false))).unwrap();
        #[cfg(unix)]
        let expected = "[store]\nretention_days = 7\n\n[api]\nhttp_enabled = false\n";
        #[cfg(windows)]
        let expected = "[store]\nretention_days = 7\n\n[control]\nenabled = false\n\n[memory]\nenabled = false\n\n[api]\nhttp_enabled = false\n";
        assert_eq!(read(&path), expected, "缺的表追加在文件末尾，前面空一行");
    }

    // 无配置文件时的写回只写改动键：Windows 上缺维持开关过不了校验；而本平台的守护进程
    // 必须带着合法配置才能启动（规格 §7/D2），该场景实际不可达——unix 专项
    #[cfg(unix)]
    #[test]
    fn a_missing_file_is_created_with_just_the_change() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        update(&path, |doc| {
            put(doc, "control", "enabled", value(false));
            put(doc, "api", "http_enabled", value(false));
        })
        .unwrap();
        assert_eq!(
            read(&path),
            "[control]\nenabled = false\n\n[api]\nhttp_enabled = false\n"
        );
        // 临时文件写完就改名走了：目录里只有配置文件自己
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    /// Windows 上从零建文件必须把两个维持开关都写上（规格 §7），其余语义同上条。
    #[cfg(windows)]
    #[test]
    fn a_missing_file_is_created_with_just_the_change_and_both_switches() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        update(&path, |doc| {
            put(doc, "control", "enabled", value(false));
            put(doc, "memory", "enabled", value(false));
            put(doc, "api", "http_enabled", value(false));
        })
        .unwrap();
        assert_eq!(
            read(&path),
            "[control]\nenabled = false\n\n[memory]\nenabled = false\n\n[api]\nhttp_enabled = false\n"
        );
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn an_inline_table_is_edited_in_place() {
        // 行内表没法用 `q` 平台化（没有表头）：两平台各给一份合法夹具（Windows 还差 [memory]，规格 §7）
        #[cfg(unix)]
        let (_dir, path) = file("control = { enabled = true, target_cpu = 30.0 }\n");
        #[cfg(windows)]
        let (_dir, path) =
            file("control = { enabled = false, target_cpu = 30.0 }\n\n[memory]\nenabled = false\n");
        update(&path, |doc| put(doc, "control", "target_cpu", value(45.0))).unwrap();
        assert_eq!(
            config::parse(&read(&path)).unwrap().control.target_cpu,
            45.0,
            "{}",
            read(&path)
        );
    }

    #[test]
    fn text_that_would_not_validate_is_never_written() {
        // 磁盘上的文件已经不合法了（死区 25 超出范围），只是还没重载到：改完的文本过不了校验，原文件一个字节不动
        let (_dir, path) = file(&q("[control]\ndeadband = 25.0\n"));
        let error =
            update(&path, |doc| put(doc, "control", "target_cpu", value(45.0))).unwrap_err();
        assert!(
            matches!(&error, WriteError::Invalid(e) if e.field == "control.deadband"),
            "{error}"
        );
        assert_eq!(read(&path), q("[control]\ndeadband = 25.0\n"));
    }

    #[test]
    fn a_file_that_cannot_be_read_or_parsed_is_reported_and_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        // 路径是个目录：读不了
        assert!(matches!(
            update(dir.path(), |_| {}),
            Err(WriteError::Read(_))
        ));
        let (_dir, path) = file("[control\ntarget_cpu = 30.0\n");
        assert!(matches!(update(&path, |_| {}), Err(WriteError::Parse(_))));
        assert_eq!(read(&path), "[control\ntarget_cpu = 30.0\n");
    }

    #[test]
    fn a_write_that_fails_is_reported_and_the_file_is_left_untouched() {
        let (_dir, path) = file(&q(CONFIG));
        // 临时文件的位置被一个目录占着：谁来写都写不进去，root 也一样
        std::fs::create_dir_all(temporary_path(&path)).unwrap();
        assert!(matches!(
            update(&path, |doc| put(doc, "control", "target_cpu", value(45.0))),
            Err(WriteError::Write(_))
        ));
        assert_eq!(read(&path), q(CONFIG));
    }

    // POSIX mode 位专项（Windows 没有 mode 位）
    #[cfg(unix)]
    #[test]
    fn the_file_keeps_its_permissions_across_the_replacement() {
        use std::os::unix::fs::PermissionsExt;
        let (_dir, path) = file(CONFIG);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        update(&path, |doc| put(doc, "control", "target_cpu", value(45.0))).unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600,
            "改名替换之后文件的权限是临时文件的，所以要照原文件来"
        );
    }

    // unix 符号链接专项（Windows 建符号链接要特权，第一步不做）
    #[cfg(unix)]
    #[test]
    fn a_symlinked_config_is_followed_to_the_real_file() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real.toml");
        std::fs::write(&real, "[control]\ntarget_cpu = 30.0\n").unwrap();
        let link = dir.path().join("config.toml");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        update(&link, |doc| put(doc, "control", "target_cpu", value(45.0))).unwrap();
        assert!(
            link.symlink_metadata().unwrap().file_type().is_symlink(),
            "链接还是链接"
        );
        assert_eq!(read(&real), "[control]\ntarget_cpu = 45.0\n");
    }

    #[test]
    fn fractional_values_are_written_the_short_way_round() {
        let (_dir, path) = file(&q("[control]\ntarget_cpu = 30.0\n"));
        update(&path, |doc| {
            put(doc, "control", "target_cpu", value(f64_for_toml(33.3)))
        })
        .unwrap();
        assert_eq!(
            read(&path),
            q("[control]\ntarget_cpu = 33.3\n"),
            "不是 33.29999923706055"
        );
    }
}
