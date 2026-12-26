use crate::metrics::{SessionSnapshot, SessionState};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VerdictLevel {
    #[default]
    Idle,
    Suitable,
    Marginal,
    Unsuitable,
}

#[derive(Debug, Clone)]
pub struct Conclusion {
    pub level: VerdictLevel,
    pub headline: String,
    pub detail: String,
    pub recommendations: Vec<String>,
}

impl Conclusion {
    pub fn idle() -> Self {
        Self {
            level: VerdictLevel::Idle,
            headline: "Ready to analyze your system for real-time audio performance.".into(),
            detail: "Click Start (Ctrl+M) to begin monitoring kernel ISR/DPC execution times, hard pagefaults, and interrupt-to-user-process scheduling latency.".into(),
            recommendations: Vec::new(),
        }
    }

    pub fn evaluate(snap: &SessionSnapshot) -> Self {
        if snap.state == SessionState::Ready && snap.elapsed_secs <= 0.0 {
            return Self::idle();
        }

        let severe_latency = snap.highest_latency_us >= 2000.0;
        let severe_dpc = snap.highest_dpc_us >= 2000.0;
        let severe_isr = snap.highest_isr_us >= 1000.0;

        let warn_latency = snap.highest_latency_us >= 1000.0;
        let warn_dpc = snap.highest_dpc_us >= 1000.0;
        let warn_isr = snap.highest_isr_us >= 500.0;
        let warn_hpf = snap.highest_hpf_us >= 5000.0;

        let mut recommendations = Vec::new();
        if snap.cpu_speed.throttling_suspected {
            recommendations.push(
                "CPU throttling detected: check Windows Power Plan (High/Ultimate Performance) and BIOS C-states / thermal limits.".into(),
            );
        }
        if (severe_dpc || warn_dpc) && !snap.highest_dpc_driver.is_empty() {
            recommendations.push(format!(
                "Highest DPC spike ({:.3} ms) was reported by {}. Try updating or rolling back this driver.",
                snap.highest_dpc_us / 1000.0,
                snap.highest_dpc_driver
            ));
        }
        if (severe_isr || warn_isr) && !snap.highest_isr_driver.is_empty() {
            recommendations.push(format!(
                "Highest ISR spike ({:.3} ms) was reported by {}. Check IRQ/MSI-X settings or driver updates.",
                snap.highest_isr_us / 1000.0,
                snap.highest_isr_driver
            ));
        }
        if warn_hpf {
            let culprit = if !snap.highest_hpf_process.is_empty() {
                &snap.highest_hpf_process
            } else {
                &snap.hardest_hit_process
            };
            if !culprit.is_empty() {
                recommendations.push(format!(
                    "High hard pagefault resolution time ({:.3} ms) incurred by {}; heaviest faulting process overall: {}.",
                    snap.highest_hpf_us / 1000.0,
                    culprit,
                    if snap.hardest_hit_process.is_empty() {
                        culprit.as_str()
                    } else {
                        snap.hardest_hit_process.as_str()
                    }
                ));
            }
        }

        if severe_latency || severe_dpc || severe_isr {
            if recommendations.is_empty() {
                recommendations.push(
                    "Check for BIOS updates, disable CPU power-saving throttling, and update GPU/network/audio drivers.".into(),
                );
            }
            Self {
                level: VerdictLevel::Unsuitable,
                headline: "Your system appears to be having trouble handling real-time audio and other tasks.".into(),
                detail: "You are likely to experience buffer underruns appearing as drop outs, clicks or pops. One or more DPC/ISR routines or scheduling delays exceeded safe real-time thresholds.".into(),
                recommendations,
            }
        } else if warn_latency || warn_dpc || warn_isr || warn_hpf || snap.cpu_speed.throttling_suspected {
            Self {
                level: VerdictLevel::Marginal,
                headline: "Your system shows moderate latency spikes during real-time analysis.".into(),
                detail: "Audio processing may work at larger buffer sizes, but tight real-time buffers could encounter occasional glitches under heavy load.".into(),
                recommendations,
            }
        } else {
            Self {
                level: VerdictLevel::Suitable,
                headline: "Your system appears to be suitable for handling real-time audio and other tasks without dropouts.".into(),
                detail: "All measured interrupt-to-process latencies, ISR/DPC execution times, and hard pagefault metrics stayed within healthy real-time thresholds.".into(),
                recommendations,
            }
        }
    }
}
