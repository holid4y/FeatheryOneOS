//! The PC numbers: CPU from the `/proc/stat` delta, memory from `/proc/meminfo`, GPU and
//! temperatures from sysfs. The GPU is the boot one (`boot_vga` equal to 1), the same criterion
//! `featheryone-root` uses for the boot GPU; the CPU temperature comes from the `k10temp` hwmon.

use std::fs;
use std::path::{Path, PathBuf};

use crate::state::Pc;

const GIB: f64 = 1024.0 * 1024.0;
const CPU_SENSOR: &str = "k10temp";

/// Where each reading lives; `None` when the machine has no such sensor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PcPaths {
    proc_root: PathBuf,
    gpu_device: Option<PathBuf>,
    gpu_temp: Option<PathBuf>,
    cpu_temp: Option<PathBuf>,
}

impl PcPaths {
    pub fn system() -> Self {
        Self::discover(
            Path::new("/proc"),
            Path::new("/sys/bus/pci/devices"),
            Path::new("/sys/class/hwmon"),
        )
    }

    pub fn discover(proc_root: &Path, pci_devices: &Path, hwmon: &Path) -> Self {
        let gpu_device = boot_gpu(pci_devices);
        let gpu_temp = gpu_device.as_deref().and_then(first_hwmon_temp);
        Self {
            proc_root: proc_root.into(),
            gpu_device,
            gpu_temp,
            cpu_temp: sensor_temp(hwmon, CPU_SENSOR),
        }
    }
}

/// The boot PCI device: the first by name order with `boot_vga` equal to 1.
fn boot_gpu(pci_devices: &Path) -> Option<PathBuf> {
    let mut devices: Vec<PathBuf> = fs::read_dir(pci_devices)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    devices.sort();
    devices.into_iter().find(|device| {
        fs::read_to_string(device.join("boot_vga")).is_ok_and(|text| text.trim() == "1")
    })
}

fn first_hwmon_temp(device: &Path) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = fs::read_dir(device.join("hwmon"))
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    dirs.sort();
    dirs.into_iter()
        .map(|dir| dir.join("temp1_input"))
        .find(|file| file.is_file())
}

fn sensor_temp(hwmon: &Path, name: &str) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = fs::read_dir(hwmon)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    dirs.sort();
    dirs.into_iter()
        .find(|dir| fs::read_to_string(dir.join("name")).is_ok_and(|n| n.trim() == name))
        .map(|dir| dir.join("temp1_input"))
        .filter(|file| file.is_file())
}

/// (total, idle) from the aggregate `cpu` line. `guest` is already inside `user`, so it is left
/// out.
pub fn parse_cpu_line(stat: &str) -> Option<(u64, u64)> {
    let line = stat.lines().next()?;
    let mut fields = line.split_whitespace();
    if fields.next()? != "cpu" {
        return None;
    }
    let values: Vec<u64> = fields
        .take(8)
        .map(|f| f.parse().ok())
        .collect::<Option<_>>()?;
    if values.len() < 5 {
        return None;
    }
    // user nice system idle iowait irq softirq steal
    let idle = values[3] + values.get(4).copied().unwrap_or(0);
    Some((values.iter().sum(), idle))
}

/// The usage percentage between two readings; `None` if the counter did not advance.
pub fn cpu_percent(before: (u64, u64), after: (u64, u64)) -> Option<f64> {
    let total = after.0.checked_sub(before.0)?;
    let idle = after.1.checked_sub(before.1)?;
    if total == 0 {
        return None;
    }
    let busy = total.saturating_sub(idle) as f64 / total as f64 * 100.0;
    Some(round1(busy))
}

/// (used, total) in GiB, with one decimal. Used is the total minus `MemAvailable`.
pub fn parse_meminfo(text: &str) -> Option<(f64, f64)> {
    let kib = |key: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix(key)?.strip_prefix(':'))
            .and_then(|rest| rest.split_whitespace().next()?.parse::<u64>().ok())
    };
    let total = kib("MemTotal")?;
    let available = kib("MemAvailable")?;
    Some((
        round1(total.saturating_sub(available) as f64 / GIB),
        round1(total as f64 / GIB),
    ))
}

pub fn parse_uptime(text: &str) -> Option<u64> {
    let seconds: f64 = text.split_whitespace().next()?.parse().ok()?;
    (seconds >= 0.0).then_some(seconds as u64)
}

fn round1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

/// Millidegrees from sysfs to whole degrees.
fn millidegrees(file: &Path) -> Option<i32> {
    let raw: i64 = fs::read_to_string(file).ok()?.trim().parse().ok()?;
    Some((raw as f64 / 1000.0).round() as i32)
}

/// Reads the numbers. Keeps the previous CPU reading: the first `sample` cannot know the
/// percentage yet.
pub struct PcSampler {
    paths: PcPaths,
    last_cpu: Option<(u64, u64)>,
}

impl PcSampler {
    pub fn new(paths: PcPaths) -> Self {
        Self {
            paths,
            last_cpu: None,
        }
    }

    pub fn sample(&mut self) -> Pc {
        let read = |name: &str| fs::read_to_string(self.paths.proc_root.join(name)).ok();
        let now = read("stat").as_deref().and_then(parse_cpu_line);
        let cpu = self
            .last_cpu
            .zip(now)
            .and_then(|(before, after)| cpu_percent(before, after));
        if now.is_some() {
            self.last_cpu = now;
        }
        let memory = read("meminfo").as_deref().and_then(parse_meminfo);
        Pc {
            cpu,
            ram_used: memory.map(|m| m.0),
            ram_total: memory.map(|m| m.1),
            gpu: self
                .paths
                .gpu_device
                .as_ref()
                .and_then(|d| fs::read_to_string(d.join("gpu_busy_percent")).ok())
                .and_then(|text| text.trim().parse().ok()),
            gpu_temp: self.paths.gpu_temp.as_deref().and_then(millidegrees),
            cpu_temp: self.paths.cpu_temp.as_deref().and_then(millidegrees),
            uptime: read("uptime").as_deref().and_then(parse_uptime),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAT: &str = "cpu  4705 150 1120 16250 520 30 45 10 0 0\ncpu0 1 2 3 4 5 6 7 8 9 10\n";

    #[test]
    fn cpu_line_sums_the_eight_fields_and_counts_iowait_as_idle() {
        assert_eq!(
            parse_cpu_line(STAT),
            Some((4705 + 150 + 1120 + 16250 + 520 + 30 + 45 + 10, 16250 + 520))
        );
        assert_eq!(parse_cpu_line("intr 1 2 3"), None);
        assert_eq!(parse_cpu_line("cpu  1 2"), None);
        assert_eq!(parse_cpu_line("cpu  a b c d e"), None);
        assert_eq!(parse_cpu_line(""), None);
    }

    #[test]
    fn cpu_percent_is_busy_over_total_in_the_interval() {
        // 100 ticks in the interval, 75 of them idle.
        assert_eq!(cpu_percent((1000, 800), (1100, 875)), Some(25.0));
        assert_eq!(cpu_percent((1000, 800), (1100, 800)), Some(100.0));
        assert_eq!(cpu_percent((1000, 800), (1000, 800)), None);
        assert_eq!(
            cpu_percent((1000, 800), (900, 800)),
            None,
            "counter went backwards"
        );
    }

    #[test]
    fn meminfo_gives_gib_used_and_total() {
        let text = "MemTotal:       16252928 kB\nMemFree:  100 kB\nMemAvailable:    9830400 kB\n";
        // 16252928 kB = 15.5 GiB; used = 6422528 kB = 6.1 GiB.
        assert_eq!(parse_meminfo(text), Some((6.1, 15.5)));
        assert_eq!(parse_meminfo("MemTotal: 10 kB\n"), None);
        assert_eq!(
            parse_meminfo("MemTotalx: 10 kB\nMemAvailable: 5 kB\n"),
            None
        );
    }

    #[test]
    fn uptime_is_whole_seconds() {
        assert_eq!(parse_uptime("3600.52 12345.67\n"), Some(3600));
        assert_eq!(parse_uptime("nothing"), None);
        assert_eq!(parse_uptime(""), None);
    }

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// A fake tree: two GPUs (only the second is the boot one), the GPU hwmon, `k10temp` and
    /// another sensor, plus `/proc`.
    fn tree() -> (tempfile::TempDir, PcPaths) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(&root.join("pci/0000:03:00.0/boot_vga"), "0\n");
        write(&root.join("pci/0000:03:00.0/gpu_busy_percent"), "99\n");
        write(&root.join("pci/0000:0f:00.0/boot_vga"), "1\n");
        write(&root.join("pci/0000:0f:00.0/gpu_busy_percent"), "17\n");
        write(
            &root.join("pci/0000:0f:00.0/hwmon/hwmon3/temp1_input"),
            "52000\n",
        );
        write(&root.join("pci/0000:10:00.0/vendor"), "x\n");
        write(&root.join("hwmon/hwmon0/name"), "nvme\n");
        write(&root.join("hwmon/hwmon0/temp1_input"), "30000\n");
        write(&root.join("hwmon/hwmon2/name"), "k10temp\n");
        write(&root.join("hwmon/hwmon2/temp1_input"), "66750\n");
        write(&root.join("proc/stat"), STAT);
        write(
            &root.join("proc/meminfo"),
            "MemTotal: 16252928 kB\nMemAvailable: 9830400 kB\n",
        );
        write(&root.join("proc/uptime"), "3600.12 100.00\n");
        let paths = PcPaths::discover(&root.join("proc"), &root.join("pci"), &root.join("hwmon"));
        (dir, paths)
    }

    #[test]
    fn discovery_picks_the_boot_gpu_and_the_k10temp_sensor() {
        let (dir, paths) = tree();
        assert_eq!(paths.gpu_device, Some(dir.path().join("pci/0000:0f:00.0")));
        assert_eq!(
            paths.gpu_temp,
            Some(dir.path().join("pci/0000:0f:00.0/hwmon/hwmon3/temp1_input"))
        );
        assert_eq!(
            paths.cpu_temp,
            Some(dir.path().join("hwmon/hwmon2/temp1_input"))
        );
    }

    #[test]
    fn discovery_on_a_machine_without_sensors_leaves_them_empty() {
        let dir = tempfile::tempdir().unwrap();
        let paths = PcPaths::discover(
            dir.path(),
            &dir.path().join("pci"),
            &dir.path().join("hwmon"),
        );
        assert_eq!(paths.gpu_device, None);
        assert_eq!(paths.gpu_temp, None);
        assert_eq!(paths.cpu_temp, None);
        let pc = PcSampler::new(paths).sample();
        assert_eq!(pc, Pc::default());
    }

    #[test]
    fn first_sample_has_no_cpu_and_the_second_has_the_delta() {
        let (dir, paths) = tree();
        let mut sampler = PcSampler::new(paths);
        let first = sampler.sample();
        assert_eq!(first.cpu, None);
        assert_eq!(first.ram_used, Some(6.1));
        assert_eq!(first.ram_total, Some(15.5));
        assert_eq!(first.gpu, Some(17));
        assert_eq!(first.gpu_temp, Some(52));
        assert_eq!(first.cpu_temp, Some(67));
        assert_eq!(first.uptime, Some(3600));
        // 200 more ticks, 150 of them idle: 25%.
        write(
            &dir.path().join("proc/stat"),
            "cpu  4755 150 1120 16400 520 30 45 10 0 0\n",
        );
        assert_eq!(sampler.sample().cpu, Some(25.0));
    }

    #[test]
    fn unreadable_sources_become_null_one_by_one() {
        let (dir, paths) = tree();
        fs::remove_file(dir.path().join("pci/0000:0f:00.0/gpu_busy_percent")).unwrap();
        write(&dir.path().join("proc/meminfo"), "garbage\n");
        let pc = PcSampler::new(paths).sample();
        assert_eq!(pc.gpu, None);
        assert_eq!((pc.ram_used, pc.ram_total), (None, None));
        assert_eq!(pc.gpu_temp, Some(52));
        assert_eq!(pc.uptime, Some(3600));
    }
}
