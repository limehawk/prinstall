//! Structured stderr report for `prinstall add`.
//!
//! Discovery → Resolution → Install → Summary as plain lines.

use std::fmt::Write;
use std::time::Duration;

use crate::output;

#[derive(Default)]
pub struct DiscoveryPhase {
    pub snmp_model: Option<String>,
    pub ipp_model: Option<String>,
    pub ipp_cid: Option<String>,
    pub device_id: Option<String>,
    pub ip: String,
}

pub struct TierResult {
    pub name: String,
    pub status: TierStatus,
    pub detail: String,
    pub signer: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum TierStatus {
    Failed,
    Skipped,
    Matched,
    Verified,
    Disabled,
}

#[derive(Default)]
pub struct ResolutionPhase {
    pub tiers: Vec<TierResult>,
    pub winner_idx: Option<usize>,
}

impl ResolutionPhase {
    pub fn add_tier(&mut self, name: &str, status: TierStatus, detail: &str) {
        if matches!(status, TierStatus::Matched | TierStatus::Verified)
            && self.winner_idx.is_none()
        {
            self.winner_idx = Some(self.tiers.len());
        }
        self.tiers.push(TierResult {
            name: name.to_string(),
            status,
            detail: detail.to_string(),
            signer: None,
        });
    }

    pub fn set_last_signer(&mut self, signer: &str) {
        if let Some(last) = self.tiers.last_mut() {
            last.signer = Some(signer.to_string());
        }
    }
}

pub struct StepResult {
    pub label: String,
    pub value: String,
    pub ok: bool,
}

#[derive(Default)]
pub struct InstallPhase {
    pub steps: Vec<StepResult>,
}

impl InstallPhase {
    pub fn add_step(&mut self, label: &str, value: &str, ok: bool) {
        self.steps.push(StepResult {
            label: label.to_string(),
            value: value.to_string(),
            ok,
        });
    }
}

pub struct InstallReport {
    pub discovery: DiscoveryPhase,
    pub resolution: ResolutionPhase,
    pub install: InstallPhase,
    pub elapsed: Duration,
    pub source_annotation: Option<String>,
    pub success: bool,
    pub error: Option<String>,
    pub command: Option<String>,
}

impl InstallReport {
    pub fn new(ip: &str) -> Self {
        Self {
            discovery: DiscoveryPhase {
                ip: ip.to_string(),
                ..Default::default()
            },
            resolution: ResolutionPhase::default(),
            install: InstallPhase::default(),
            elapsed: Duration::ZERO,
            source_annotation: None,
            success: false,
            error: None,
            command: None,
        }
    }

    pub fn render(&self) {
        let mut buf = String::with_capacity(1024);
        self.render_to_string(&mut buf);
        eprint!("{buf}");
    }

    pub fn render_to_string(&self, buf: &mut String) {
        let cmd = self.command.clone().unwrap_or_else(|| {
            if self.discovery.ip.is_empty() {
                "prinstall add".to_string()
            } else {
                format!("prinstall add {}", self.discovery.ip)
            }
        });
        let _ = writeln!(buf, "\n{cmd}  v{}", env!("CARGO_PKG_VERSION"));

        let model = self
            .discovery
            .snmp_model
            .as_deref()
            .or(self.discovery.ipp_model.as_deref());
        if let Some(model) = model {
            let _ = writeln!(buf, "  model: {}", output::accent(model));
        }
        if let Some(ref cid) = self.discovery.ipp_cid {
            let _ = writeln!(buf, "  cid: {cid}");
        }
        if let Some(ref dev_id) = self.discovery.device_id {
            let _ = writeln!(buf, "  device-id: {}", abbreviate_device_id(dev_id));
        }

        if !self.resolution.tiers.is_empty() {
            let _ = writeln!(buf, "\nDriver resolution");
            for tier in &self.resolution.tiers {
                let mark = match tier.status {
                    TierStatus::Verified | TierStatus::Matched => output::ok("*"),
                    TierStatus::Failed | TierStatus::Skipped => output::err_text("!"),
                    TierStatus::Disabled => output::dim("-"),
                };
                let _ = writeln!(buf, "  {mark} {}  {}", tier.name, tier.detail);
                if let Some(signer) = tier.signer.as_deref() {
                    let _ = writeln!(buf, "      verified · {signer}");
                }
            }
        }

        if !self.install.steps.is_empty() {
            let _ = writeln!(buf, "\nInstall");
            for step in &self.install.steps {
                let mark = if step.ok {
                    output::ok("*")
                } else {
                    output::err_text("!")
                };
                let _ = writeln!(buf, "  {mark} {}  {}", step.label, step.value);
            }
        }

        let elapsed = format_duration(self.elapsed);
        let is_ipp = self
            .source_annotation
            .as_deref()
            .is_some_and(|s| s.to_ascii_lowercase().contains("ipp class driver"));

        let _ = writeln!(buf);
        if is_ipp && self.success {
            let _ = writeln!(
                buf,
                "{}  Installed via IPP Class Driver (generic fallback)",
                output::warn("?")
            );
        } else if self.success {
            let _ = writeln!(buf, "{}  Printer installed successfully", output::ok("*"));
        } else {
            let err = self.error.as_deref().unwrap_or("all tiers exhausted");
            let _ = writeln!(buf, "{}  Install failed — {err}", output::err_text("!"));
            let _ = writeln!(
                buf,
                "  Try: prinstall drivers {}",
                self.discovery.ip
            );
        }
        if let Some(src) = self.source_annotation.as_deref() {
            let _ = writeln!(buf, "  source: {src}");
        }
        let when = if self.success {
            "Completed"
        } else {
            "Failed"
        };
        let _ = writeln!(buf, "  {when} in {elapsed}\n");
    }
}

fn format_duration(d: Duration) -> String {
    let secs = d.as_secs_f64();
    if secs < 60.0 {
        format!("{:.1}s", secs)
    } else {
        let mins = secs as u64 / 60;
        let remaining = secs - (mins as f64 * 60.0);
        format!("{}m {:.0}s", mins, remaining)
    }
}

fn abbreviate_device_id(dev_id: &str) -> String {
    let mut mfg = None;
    let mut mdl = None;
    for part in dev_id.split(';') {
        let part = part.trim();
        if let Some(v) = part
            .strip_prefix("MFG:")
            .or_else(|| part.strip_prefix("MANUFACTURER:"))
        {
            mfg = Some(v.trim());
        }
        if let Some(v) = part
            .strip_prefix("MDL:")
            .or_else(|| part.strip_prefix("MODEL:"))
        {
            mdl = Some(v.trim());
        }
    }
    match (mfg, mdl) {
        (Some(m), Some(d)) => format!("{m} {d}"),
        (Some(m), None) => m.to_string(),
        _ => dev_id.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_report() -> InstallReport {
        let mut report = InstallReport::new("10.10.20.16");
        report.discovery.snmp_model = Some("HP PageWide Pro 477dw MFP".into());
        report.discovery.ipp_model = Some("HP PageWide Pro 477dw MFP".into());
        report.discovery.ipp_cid = Some("HP PageWide Pro".into());
        report.discovery.device_id =
            Some("MFG:HP;MDL:PageWide Pro 477dw;CID:HP PageWide Pro".into());
        report
            .resolution
            .add_tier("Local store", TierStatus::Failed, "no match");
        report.resolution.add_tier(
            "Manufacturer",
            TierStatus::Verified,
            "HP Universal Printing PCL 6",
        );
        report.resolution.set_last_signer("Microsoft WHCP");
        report.install.add_step("Port", "IP_10.10.20.16", true);
        report
            .install
            .add_step("Driver", "HP Universal Printing PCL 6", true);
        report
            .install
            .add_step("Queue", "HP PageWide Pro 477dw MFP", true);
        report.elapsed = Duration::from_secs_f64(10.5);
        report.source_annotation = Some("Manufacturer · verified".into());
        report.success = true;
        report
    }

    #[test]
    fn format_duration_short() {
        assert_eq!(format_duration(Duration::from_secs_f64(3.24)), "3.2s");
    }

    #[test]
    fn format_duration_long() {
        assert_eq!(format_duration(Duration::from_secs(125)), "2m 5s");
    }

    #[test]
    fn abbreviate_device_id_parses_mfg_mdl() {
        assert_eq!(
            abbreviate_device_id("MFG:Brother;MDL:HL-L8260CDW;CID:Brother Laser Type1;"),
            "Brother HL-L8260CDW"
        );
    }

    #[test]
    fn renders_sections() {
        let mut buf = String::new();
        sample_report().render_to_string(&mut buf);
        assert!(buf.contains("Driver resolution"));
        assert!(buf.contains("Install"));
        assert!(buf.contains("installed successfully"));
        assert!(buf.contains("Microsoft WHCP"));
        assert!(buf.contains("Completed in"));
    }

    #[test]
    fn failure_summary() {
        let mut report = InstallReport::new("10.10.20.99");
        report.success = false;
        report.error = Some("all tiers exhausted".into());
        let mut buf = String::new();
        report.render_to_string(&mut buf);
        assert!(buf.contains("tiers exhausted"));
        assert!(buf.contains("Failed"));
        assert!(buf.contains("prinstall drivers"));
    }

    #[test]
    fn fallback_summary() {
        let mut report = InstallReport::new("10.0.0.3");
        report.source_annotation = Some("IPP Class Driver (generic fallback)".into());
        report.success = true;
        let mut buf = String::new();
        report.render_to_string(&mut buf);
        assert!(buf.contains("generic fallback"));
    }

    #[test]
    fn tier_winner_tracking() {
        let mut res = ResolutionPhase::default();
        res.add_tier("Local", TierStatus::Failed, "no match");
        res.add_tier("SDI", TierStatus::Matched, "found it");
        assert_eq!(res.winner_idx, Some(1));
    }

    #[test]
    fn verified_tier_is_recognized_as_winner() {
        let mut res = ResolutionPhase::default();
        res.add_tier("Local", TierStatus::Failed, "no match");
        res.add_tier("SDI Origin", TierStatus::Verified, "HP UPD [verified]");
        assert_eq!(res.winner_idx, Some(1));
    }
}
