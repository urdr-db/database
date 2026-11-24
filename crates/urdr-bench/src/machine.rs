//! The machine a benchmark ran on, saved with each result so that a
//! change of machine is not mistaken for a change in speed. Hosted CI
//! runners differ from night to night: on 23 Nov 2026 one took 136 s
//! for the dictionary load against 85 s the nights before and after,
//! with prefix lookups about 40% faster, though the code they measured
//! had not changed.

use serde_json::{Value, json};

/// What is known about the machine running the benchmark.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Machine {
    /// The processor's model name, such as `AMD EPYC 7763 64-Core
    /// Processor`; `None` where it cannot be read (only Linux's
    /// `/proc/cpuinfo` is read).
    pub cpu: Option<String>,
    /// Logical processors the benchmark may use.
    pub cores: usize,
    /// Total memory in MB, where it can be read (Linux only).
    pub memory_mb: Option<u64>,
}

impl Machine {
    /// The machine this process runs on.
    #[must_use]
    pub fn current() -> Self {
        let cpuinfo = std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
        let meminfo = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
        Self {
            cpu: cpu_model(&cpuinfo),
            cores: std::thread::available_parallelism().map_or(1, std::num::NonZero::get),
            memory_mb: memory_mb(&meminfo),
        }
    }

    /// As JSON, for the result files: `{"cpu": …, "cores": …, "memory_mb": …}`.
    #[must_use]
    pub fn to_json(&self) -> Value {
        json!({
            "cpu": self.cpu,
            "cores": self.cores,
            "memory_mb": self.memory_mb,
        })
    }

    /// One line for reports: `AMD EPYC 7763 64-Core Processor, 4 cores, 15990 MB`.
    #[must_use]
    pub fn describe(&self) -> String {
        let mut s = self
            .cpu
            .clone()
            .unwrap_or_else(|| "unknown processor".to_owned());
        s.push_str(&format!(", {} cores", self.cores));
        if let Some(mb) = self.memory_mb {
            s.push_str(&format!(", {mb} MB"));
        }
        s
    }
}

/// The first `model name` (x86) or `Model` (ARM boards) in `/proc/cpuinfo`.
fn cpu_model(cpuinfo: &str) -> Option<String> {
    cpuinfo.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        let k = k.trim();
        let v = v.trim();
        ((k == "model name" || k == "Model") && !v.is_empty()).then(|| v.to_owned())
    })
}

/// `MemTotal` from `/proc/meminfo`, in MB.
fn memory_mb(meminfo: &str) -> Option<u64> {
    let line = meminfo.lines().find(|l| l.starts_with("MemTotal:"))?;
    let kb: u64 = line
        .trim_start_matches("MemTotal:")
        .trim()
        .trim_end_matches("kB")
        .trim()
        .parse()
        .ok()?;
    Some(kb / 1024)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_model_and_memory() {
        let cpuinfo = "processor\t: 0\nvendor_id\t: AuthenticAMD\nmodel name\t: AMD EPYC 7763 64-Core Processor\nprocessor\t: 1\nmodel name\t: AMD EPYC 7763 64-Core Processor\n";
        assert_eq!(
            cpu_model(cpuinfo).as_deref(),
            Some("AMD EPYC 7763 64-Core Processor")
        );
        assert_eq!(cpu_model("processor\t: 0\n"), None);
        assert_eq!(
            memory_mb("MemTotal:       16374272 kB\nMemFree: 1 kB\n"),
            Some(15990)
        );
        assert_eq!(memory_mb(""), None);
    }

    #[test]
    fn describes_an_unknown_machine() {
        let m = Machine {
            cpu: None,
            cores: 4,
            memory_mb: None,
        };
        assert_eq!(m.describe(), "unknown processor, 4 cores");
        assert_eq!(m.to_json()["cpu"], Value::Null);
    }
}
