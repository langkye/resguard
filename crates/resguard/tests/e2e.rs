//! Linux 容器 e2e（规格 §8）：真守护进程跑 10 分钟，cpu 落在 25–35 的采样占比 ≥ 90%。
//! 验收数字一个不改。本文件补两样规格没说的东西：怎么数（纯函数，哪台机器上都测），
//! 和在什么样的机器上数（前提条件，总览 D-20）。
//!
//! 门控 unix：Linux 容器语义专项（规格 §8 门控清单）。
#![cfg(unix)]

#[cfg(target_os = "linux")]
mod support;

use resguard_api::proto::HistoryPointDto;

/// 规格 §8：目标 30%，带宽 25–35。
const BAND: (f32, f32) = (25.0, 35.0);

fn point(ts: i64, cpu_total: f32) -> HistoryPointDto {
    HistoryPointDto {
        ts,
        cpu_total,
        cpu_min: cpu_total,
        cpu_max: cpu_total,
        mem_used: 0,
        load_worker: 0.0,
        load_holder: 0.0,
    }
}

/// 区间内落在带宽里的采样占比。没有采样是 0——测不出东西不算通过。
fn in_band_share(points: &[HistoryPointDto]) -> f64 {
    if points.is_empty() {
        return 0.0;
    }
    let inside = points
        .iter()
        .filter(|point| (BAND.0..=BAND.1).contains(&point.cpu_total))
        .count();
    inside as f64 / points.len() as f64
}

/// `/proc/stat` 第一行的两次读数之间，非空闲时间占全部时间的比例。
/// 读数不全、或两次之间时间没走，都是 `None`。
fn busy_between(first: &str, second: &str) -> Option<f64> {
    let counters = |line: &str| -> Option<Vec<u64>> {
        let values: Vec<u64> = line
            .split_whitespace()
            .skip(1)
            .map(|field| field.parse::<u64>().ok())
            .collect::<Option<Vec<u64>>>()?;
        (values.len() >= 5).then_some(values)
    };
    let idle = |values: &[u64]| values[3] + values[4]; // idle + iowait
    let total = |values: &[u64]| values.iter().sum::<u64>();
    let (before, after) = (counters(first)?, counters(second)?);
    let total = total(&after).checked_sub(total(&before))?;
    let idle = idle(&after).checked_sub(idle(&before))?;
    (total > 0).then(|| 1.0 - idle as f64 / total as f64)
}

#[test]
fn only_samples_inside_25_to_35_count() {
    let points = [
        point(1, 25.0),
        point(2, 30.0),
        point(3, 35.0),
        point(4, 24.9),
        point(5, 35.1),
        point(6, 0.0),
    ];
    assert!((in_band_share(&points) - 0.5).abs() < 1e-9);
}

#[test]
fn no_samples_is_no_share() {
    assert_eq!(in_band_share(&[]), 0.0);
}

#[test]
fn busy_fraction_ignores_the_idle_time_between_two_readings() {
    let first = "cpu  100 0 100 800 0 0 0 0 0 0";
    let second = "cpu  120 0 110 970 0 0 0 0 0 0";
    let busy = busy_between(first, second).unwrap();
    assert!((busy - 0.15).abs() < 1e-9, "{busy}");
}

#[test]
fn a_reading_without_counters_is_not_a_measurement() {
    // 字段不够
    assert_eq!(busy_between("cpu 1 2", "cpu 1 2 3 4 5 6"), None);
    // 两次读数之间时间没走：除数为 0，不当成 0%
    assert_eq!(busy_between("cpu 1 1 1 1 1", "cpu 1 1 1 1 1"), None);
}

/// 真跑一遍。只要 Linux：守护进程拉起的 worker、`/proc/stat` 都只有那儿才有。
#[cfg(target_os = "linux")]
mod linux {
    use std::time::{Duration, Instant};

    use super::{busy_between, in_band_share};
    use crate::support::Daemon;

    /// 规格 §8：跑多久。
    const RUN_MS: i64 = 600_000;
    /// 规格 §8：带宽内的采样占比至少这么高。
    const MIN_SHARE: f64 = 0.90;
    /// 10 分钟里至少要有这么多采样：库写不进去时，不能靠几个点蒙混过去。
    const MIN_SAMPLES: usize = 500;
    /// 开跑前机器自己的忙碌比例不能高于这个数：目标减带宽是 25%，留 5% 余量。
    const QUIET_MAX_BUSY: f64 = 0.20;
    /// 量机器有多忙时，两次读 `/proc/stat` 隔多久。
    const QUIET_PROBE_SECS: u64 = 5;

    /// 只开 CPU 维持：目标 30%、死区 5%。不写 `max_workers`：默认值就是跟随可见核数（总览 D-20），目标在哪台机器上都够得着。
    fn config_text() -> String {
        "[control]\nenabled = true\ntarget_cpu = 30\ndeadband = 5\n[memory]\nenabled = false\n"
            .to_owned()
    }

    /// 机器现在有多忙：隔几秒读两次 `/proc/stat`。读不到是 `None`。
    fn machine_busy() -> Option<f64> {
        let read = || {
            std::fs::read_to_string("/proc/stat")
                .ok()?
                .lines()
                .next()
                .map(str::to_owned)
        };
        let first = read()?;
        std::thread::sleep(Duration::from_secs(QUIET_PROBE_SECS));
        busy_between(&first, &read()?)
    }

    #[test]
    #[ignore = "e2e 要跑满 10 分钟：cargo test --release -p resguard --test e2e -- --ignored --nocapture"]
    fn the_daemon_holds_the_machine_at_thirty_percent_for_ten_minutes() {
        let busy = machine_busy().expect("读得到 /proc/stat");
        assert!(
            busy < QUIET_MAX_BUSY,
            "机器太吵，量到的是环境不是控制器：开跑前 CPU 已经有 {:.1}%",
            busy * 100.0
        );

        let daemon = Daemon::start(&config_text());
        let started = Instant::now();
        while started.elapsed() < Duration::from_millis(RUN_MS as u64) {
            std::thread::sleep(Duration::from_secs(QUIET_PROBE_SECS));
            assert!(
                daemon.status().is_some(),
                "守护进程中途退出了。stderr：\n{}",
                daemon.stderr_text()
            );
        }

        let client = daemon.client().expect("连得上 socket");
        let status = client.status().expect("读得到状态");
        let to = status.snapshot.expect("收尾时应有采样").ts;
        // 不超过 10 分钟、落在原始保留窗内：读到的是每秒一个的原始采样
        let points = client
            .history(Some(to - RUN_MS + 1), Some(to))
            .expect("读得到 history");
        assert!(
            points.len() >= MIN_SAMPLES,
            "10 分钟里只有 {} 个采样，库没写进去？stderr：\n{}",
            points.len(),
            daemon.stderr_text()
        );
        let share = in_band_share(&points);
        assert!(
            share >= MIN_SHARE,
            "10 分钟内 cpu 落在 25–35 的采样占比是 {share:.3}，不到 0.90。收尾时的控制状态：{:?}。stderr：\n{}",
            status.control,
            daemon.stderr_text()
        );
    }
}
