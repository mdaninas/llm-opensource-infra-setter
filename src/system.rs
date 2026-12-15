//! Statistik server: CPU, RAM, disk, dan GPU (via `nvidia-smi` bila ada).

use crate::Shared;
use serde_json::{Value, json};
use std::time::Duration;

async fn gpu_stats() -> Vec<Value> {
    let fields = "index,name,utilization.gpu,memory.used,memory.total,temperature.gpu,power.draw";
    let fut = tokio::process::Command::new("nvidia-smi")
        .kill_on_drop(true)
        .arg(format!("--query-gpu={fields}"))
        .arg("--format=csv,noheader,nounits")
        .output();
    let Ok(Ok(out)) = tokio::time::timeout(Duration::from_secs(5), fut).await else {
        return vec![];
    };
    if !out.status.success() {
        return vec![];
    }
    let n = |s: &str| s.trim().parse::<f64>().ok();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| {
            let p: Vec<&str> = line.split(',').map(str::trim).collect();
            (p.len() >= 7).then(|| {
                json!({
                    "index": n(p[0]), "name": p[1], "util": n(p[2]),
                    "mem_used_mb": n(p[3]), "mem_total_mb": n(p[4]),
                    "temp_c": n(p[5]), "power_w": n(p[6]),
                })
            })
        })
        .collect()
}

pub async fn snapshot(st: &Shared) -> Value {
    {
        st.sys.lock().unwrap().refresh_cpu_usage();
    }
    tokio::time::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL.max(Duration::from_millis(200))).await;
    let (cpu, cpu_count, mem_used, mem_total) = {
        let mut s = st.sys.lock().unwrap();
        s.refresh_cpu_usage();
        s.refresh_memory();
        (
            s.global_cpu_usage(),
            s.cpus().len(),
            s.used_memory(),
            s.total_memory(),
        )
    };
    let (mut disk_used, mut disk_total) = (0u64, 0u64);
    if let Ok(disks) = sysinfo::Disks::new_with_refreshed_list() {
        // pakai disk yang menampung DATA_DIR (atau "/")
        let data = std::fs::canonicalize(&st.cfg.data_dir).unwrap_or_else(|_| "/".into());
        if let Some(d) = disks
            .iter()
            .filter(|d| {
                data.starts_with(d.mount_point())
                    || std::fs::canonicalize(d.mount_point()).is_ok_and(|p| data.starts_with(p))
            })
            .max_by_key(|d| d.mount_point().as_os_str().len())
        {
            disk_total = d.total_space();
            disk_used = d.total_space().saturating_sub(d.available_space());
        }
    }
    let load = sysinfo::System::load_average().ok();
    let gb = |b: u64| (b as f64 / 1e9 * 100.0).round() / 100.0;
    let pct = |u: u64, t: u64| {
        if t > 0 {
            (u as f64 / t as f64 * 1000.0).round() / 10.0
        } else {
            0.0
        }
    };
    json!({
        "cpu_percent": (cpu as f64 * 10.0).round() / 10.0,
        "cpu_count": cpu_count,
        "load_avg": load.map(|l| vec![l.one, l.five, l.fifteen]),
        "mem_used_gb": gb(mem_used), "mem_total_gb": gb(mem_total), "mem_percent": pct(mem_used, mem_total),
        "disk_used_gb": gb(disk_used), "disk_total_gb": gb(disk_total), "disk_percent": pct(disk_used, disk_total),
        "uptime_s": sysinfo::System::uptime().ok(),
        "gpus": gpu_stats().await,
    })
}
