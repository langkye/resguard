//! Linux 容器 e2e（规格 §8）：真守护进程跑 10 分钟，cpu 落在 25–35 的采样占比 ≥ 90%。
//! 验收数字一个不改。本文件补两样规格没说的东西：怎么数（纯函数，哪台机器上都测），
//! 和在什么样的机器上数（前提条件，总览 D-20）。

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
