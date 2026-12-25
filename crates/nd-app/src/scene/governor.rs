//! Picks how much the 3D view may cost, from what frames really cost on this machine.
//!
//! The 2D interface always keeps the refresh rate of the monitor. Only the 3D gives way: first
//! resolution and shadows, then its own frame rate, and at the end it becomes a flat drawing.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    Flat,
    Low,
    Medium,
    High,
}

/// What the person chose in Settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Preference {
    #[default]
    Auto,
    High,
    Economy,
    Flat,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quality {
    /// Internal resolution relative to the pixels on screen.
    pub scale: f32,
    pub samples: u32,
    pub shadow_size: u32,
    pub shadow_taps: u32,
    /// Light that travels along the table with each packet.
    pub packet_lights: usize,
    /// The slowest frame rate the 3D may drop to on a fast monitor.
    pub min_fps: f32,
    /// Roughly how much work this is compared to `High`.
    work: f32,
}

impl Tier {
    pub fn quality(self) -> Quality {
        match self {
            Tier::High => Quality {
                scale: 1.0,
                samples: 4,
                shadow_size: 2048,
                shadow_taps: 16,
                packet_lights: 8,
                min_fps: f32::INFINITY,
                work: 1.0,
            },
            Tier::Medium => Quality {
                scale: 0.8,
                samples: 4,
                shadow_size: 1024,
                shadow_taps: 8,
                packet_lights: 4,
                min_fps: 72.0,
                work: 0.5,
            },
            Tier::Low | Tier::Flat => Quality {
                scale: 0.62,
                samples: 2,
                shadow_size: 512,
                shadow_taps: 4,
                packet_lights: 0,
                min_fps: 50.0,
                work: 0.2,
            },
        }
    }

    fn lower(self) -> Tier {
        match self {
            Tier::High => Tier::Medium,
            Tier::Medium => Tier::Low,
            Tier::Low | Tier::Flat => Tier::Flat,
        }
    }

    fn higher(self) -> Option<Tier> {
        match self {
            Tier::Medium => Some(Tier::High),
            Tier::Low => Some(Tier::Medium),
            // Without 3D there is nothing to measure, so flat is final until the next start.
            Tier::High | Tier::Flat => None,
        }
    }
}

/// What the machine looks like before anything was drawn.
#[derive(Clone, Copy, Debug, Default)]
pub struct Machine {
    pub software_gpu: bool,
    pub remote_session: bool,
    pub dedicated_memory: u64,
    pub saving_power: bool,
}

impl Machine {
    fn ceiling(&self) -> Tier {
        if self.software_gpu || self.remote_session {
            Tier::Flat
        } else if self.saving_power {
            Tier::Medium
        } else {
            Tier::High
        }
    }

    fn first_guess(&self) -> Tier {
        const DISCRETE: u64 = 1536 << 20;
        let guess = if self.dedicated_memory >= DISCRETE {
            Tier::High
        } else {
            Tier::Medium
        };
        guess.min(self.ceiling())
    }
}

/// One frame in which the 3D was drawn, in milliseconds.
#[derive(Clone, Copy, Debug)]
pub struct Sample {
    pub interval: f32,
    pub refresh: f32,
    /// The larger of the GPU time and the CPU time of the 3D.
    pub cost: f32,
}

const WINDOW: usize = 40;
/// Above this share of a refresh the 3D starts to push the interface out of its frame.
const TOO_MUCH: f32 = 0.45;
/// The next tier must be expected to fit well under the limit, so tiers do not flip.
const COMFORTABLE: f32 = 0.22;
const FIRST_HOLD: f32 = 4.0;
const LONGEST_HOLD: f32 = 240.0;

pub struct Governor {
    preference: Preference,
    machine: Machine,
    tier: Tier,
    samples: Vec<Sample>,
    /// Seconds of drawing at this tier.
    steady: f32,
    hold: f32,
    raised: bool,
}

impl Governor {
    pub fn new(preference: Preference, machine: Machine, remembered: Option<Tier>) -> Self {
        let tier = remembered
            .unwrap_or(Tier::High)
            .min(machine.first_guess())
            .max(
                // A flat view that was remembered gets one new chance per start.
                Tier::Low.min(machine.ceiling()),
            );
        let mut this = Self {
            preference,
            machine,
            tier,
            samples: Vec::with_capacity(WINDOW),
            steady: 0.0,
            hold: FIRST_HOLD,
            raised: false,
        };
        this.set_preference(preference);
        this
    }

    pub fn tier(&self) -> Tier {
        self.tier
    }

    pub fn set_preference(&mut self, preference: Preference) {
        self.preference = preference;
        match preference {
            Preference::Auto => self.tier = self.tier.min(self.machine.ceiling()),
            Preference::High => self.tier = Tier::High,
            Preference::Economy => self.tier = Tier::Low,
            Preference::Flat => self.tier = Tier::Flat,
        }
        if preference == Preference::Auto && self.tier == Tier::Flat {
            self.tier = self.machine.first_guess();
        }
        self.restart_window();
    }

    /// Whether the tier changed.
    pub fn set_saving_power(&mut self, saving: bool) -> bool {
        self.machine.saving_power = saving;
        if self.preference != Preference::Auto || self.tier <= self.machine.ceiling() {
            return false;
        }
        self.tier = self.machine.ceiling();
        self.restart_window();
        true
    }

    /// The 3D could not be drawn at all.
    pub fn fail(&mut self) {
        self.tier = Tier::Flat;
        self.machine.software_gpu = true;
    }

    /// Draw the 3D on every n-th refresh.
    pub fn divisor(&self, refresh: f32) -> u32 {
        let fps = 1000.0 / refresh.max(1.0);
        // Without a graphics chip every frame of the window is work for the processor, and an even
        // 30 looks better than an uneven 60.
        let drawn_by_cpu = self.machine.software_gpu && self.tier == Tier::Flat;
        let wanted = if drawn_by_cpu {
            30.0
        } else {
            self.tier.quality().min_fps
        };
        if wanted.is_finite() {
            ((fps / wanted) as u32).max(1)
        } else {
            1
        }
    }

    /// Returns the new tier when it changed.
    pub fn record(&mut self, sample: Sample) -> Option<Tier> {
        if self.preference != Preference::Auto || self.tier == Tier::Flat {
            return None;
        }
        // The first frame after a pause has no meaningful interval.
        if sample.interval > 250.0 {
            return None;
        }
        self.samples.push(sample);
        self.steady += sample.interval / 1000.0;
        if self.samples.len() < WINDOW {
            return None;
        }
        let refresh = sample.refresh.max(1.0);
        let share = percentile(&self.samples, 0.9, |s| s.cost) / refresh;
        let late = self
            .samples
            .iter()
            .filter(|s| s.interval > s.refresh * 1.6)
            .count() as f32
            / self.samples.len() as f32;
        self.samples.clear();

        // Late frames count only when the 3D has a part in them: with a busy PC and a cheap
        // scene, a lower tier would look worse and fix nothing.
        if share > TOO_MUCH || (late > 0.12 && share > TOO_MUCH * 0.5) {
            if self.raised {
                self.hold = (self.hold * 4.0).min(LONGEST_HOLD);
            }
            self.tier = self.tier.lower();
            self.restart_window();
            return Some(self.tier);
        }
        let next = self
            .tier
            .higher()
            .filter(|&next| next <= self.machine.ceiling())?;
        let expected = share * next.quality().work / self.tier.quality().work;
        if self.steady >= self.hold && late < 0.05 && expected < COMFORTABLE {
            self.tier = next;
            self.restart_window();
            self.raised = true;
            return Some(next);
        }
        None
    }

    fn restart_window(&mut self) {
        self.samples.clear();
        self.steady = 0.0;
        self.raised = false;
    }
}

fn percentile(samples: &[Sample], at: f32, value: impl Fn(&Sample) -> f32) -> f32 {
    let mut values: Vec<f32> = samples.iter().map(value).collect();
    values.sort_by(f32::total_cmp);
    values[((values.len() - 1) as f32 * at) as usize]
}

#[cfg(test)]
mod tests {
    use super::*;

    const GAMING: Machine = Machine {
        software_gpu: false,
        remote_session: false,
        dedicated_memory: 8 << 30,
        saving_power: false,
    };
    const LAPTOP: Machine = Machine {
        dedicated_memory: 128 << 20,
        ..GAMING
    };

    /// Runs `seconds` of frames on a machine where `High` costs `full` ms.
    fn run(governor: &mut Governor, seconds: f32, refresh: f32, full: f32) -> Vec<Tier> {
        let mut changes = Vec::new();
        let mut time = 0.0;
        while time < seconds {
            let cost = full * governor.tier().quality().work;
            let interval = if cost > refresh {
                refresh * 2.0
            } else {
                refresh
            };
            time += interval / 1000.0;
            changes.extend(governor.record(Sample {
                interval,
                refresh,
                cost,
            }));
        }
        changes
    }

    #[test]
    fn a_fast_gpu_stays_on_the_highest_tier() {
        let mut governor = Governor::new(Preference::Auto, GAMING, None);
        assert_eq!(governor.tier(), Tier::High);
        assert!(run(&mut governor, 60.0, 4.17, 0.6).is_empty());
    }

    #[test]
    fn integrated_graphics_start_in_the_middle_and_climb_only_with_room() {
        let mut governor = Governor::new(Preference::Auto, LAPTOP, None);
        assert_eq!(governor.tier(), Tier::Medium);
        assert_eq!(run(&mut governor, 30.0, 16.7, 2.0), [Tier::High]);
        let mut governor = Governor::new(Preference::Auto, LAPTOP, None);
        assert!(run(&mut governor, 60.0, 16.7, 9.0).is_empty());
        assert_eq!(governor.tier(), Tier::Medium);
    }

    #[test]
    fn a_slow_gpu_ends_flat_within_seconds_and_stays_there() {
        let mut governor = Governor::new(Preference::Auto, LAPTOP, None);
        assert_eq!(
            run(&mut governor, 6.0, 16.7, 120.0),
            [Tier::Low, Tier::Flat]
        );
        assert!(run(&mut governor, 600.0, 16.7, 120.0).is_empty());
    }

    #[test]
    fn tiers_do_not_flip_when_the_cost_sits_near_a_limit() {
        for full in [2.0, 4.0, 6.0, 7.5, 8.0, 9.0, 12.0, 15.0, 20.0, 40.0] {
            let mut governor = Governor::new(Preference::Auto, LAPTOP, None);
            let changes = run(&mut governor, 600.0, 16.7, full);
            assert!(changes.len() <= 2, "{full} ms flipped: {changes:?}");
        }
    }

    #[test]
    fn a_failed_climb_waits_longer_before_the_next_one() {
        let mut governor = Governor::new(Preference::Auto, LAPTOP, None);
        let mut climbs = 0;
        // Cheap in the middle, far too expensive on top.
        for _ in 0..120_000 {
            let cost = if governor.tier() == Tier::High {
                14.0
            } else {
                0.5
            };
            let sample = Sample {
                interval: 16.7,
                refresh: 16.7,
                cost,
            };
            climbs += u32::from(governor.record(sample) == Some(Tier::High));
        }
        assert!(climbs <= 12, "climbed {climbs} times in 33 minutes");
    }

    #[test]
    fn a_busy_pc_with_a_cheap_scene_keeps_its_tier() {
        let mut governor = Governor::new(Preference::Auto, GAMING, None);
        for frame in 0..4000 {
            let interval = if frame % 3 == 0 { 21.0 } else { 6.9 };
            assert_eq!(
                governor.record(Sample {
                    interval,
                    refresh: 6.9,
                    cost: 0.4
                }),
                None
            );
        }
    }

    #[test]
    fn software_and_remote_sessions_are_flat_unless_asked_otherwise() {
        for machine in [
            Machine {
                software_gpu: true,
                ..GAMING
            },
            Machine {
                remote_session: true,
                ..GAMING
            },
        ] {
            let mut governor = Governor::new(Preference::Auto, machine, Some(Tier::High));
            assert_eq!(governor.tier(), Tier::Flat);
            governor.set_preference(Preference::High);
            assert_eq!(governor.tier(), Tier::High);
            governor.set_preference(Preference::Auto);
            assert_eq!(governor.tier(), Tier::Flat);
        }
    }

    #[test]
    fn a_chosen_tier_never_changes_on_its_own() {
        let mut governor = Governor::new(Preference::High, LAPTOP, None);
        assert!(run(&mut governor, 30.0, 16.7, 200.0).is_empty());
        assert_eq!(governor.tier(), Tier::High);
    }

    #[test]
    fn lower_tiers_skip_refreshes_only_on_fast_monitors() {
        let governor = Governor::new(Preference::Economy, GAMING, None);
        assert_eq!(governor.divisor(1000.0 / 60.0), 1);
        assert_eq!(governor.divisor(1000.0 / 144.0), 2);
        assert_eq!(governor.divisor(1000.0 / 240.0), 4);
        assert_eq!(
            Governor::new(Preference::High, GAMING, None).divisor(4.17),
            1
        );
        let software = Governor::new(
            Preference::Auto,
            Machine {
                software_gpu: true,
                ..GAMING
            },
            None,
        );
        assert_eq!(software.divisor(1000.0 / 60.0), 2);
    }
}
