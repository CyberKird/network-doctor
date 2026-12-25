//! When the connection was broken, for how long, and how much of the time
//! anyone was looking.

use std::{collections::BTreeMap, path::PathBuf};

use serde::{Deserialize, Serialize};

use super::classify::{badness, is_problem};
use crate::{
    log, store,
    types::{Millis, MonitorState, Outage, Report, Segment, SpeedPoint, SpeedSource, SpeedStats},
};

const DAY: Millis = 24 * 3_600_000;
const MAX_OUTAGES: usize = 2000;
const MAX_DAYS: usize = 400;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Data {
    /// Oldest first. Only the last can be open.
    outages: Vec<Outage>,
    /// Milliseconds watched at home, by day since 1970.
    days: BTreeMap<Millis, Millis>,
    /// The last check. An outage left open by a crash ends here.
    seen: Option<Millis>,
}

#[derive(Clone, Copy, Debug)]
pub struct Note {
    pub at: Millis,
    /// When the state began; earlier than `at` if it had to be confirmed first.
    pub since: Millis,
    pub state: MonitorState,
    pub segment: Option<Segment>,
    pub vpn: bool,
}

pub struct Tracker {
    path: PathBuf,
    data: Data,
}

impl Tracker {
    pub fn open(path: PathBuf) -> Self {
        let mut data: Data = store::load(&path).unwrap_or_default();
        if let Some(open) = data.outages.last_mut().filter(|o| o.end.is_none()) {
            open.end = Some(data.seen.unwrap_or(open.start).max(open.start));
        }
        Self { path, data }
    }

    /// `interval` is the time to the next check; a longer silence means the
    /// computer slept, and nobody knows what happened meanwhile. Returns
    /// whether an outage began, ended or got worse.
    pub fn note(&mut self, n: Note, interval: Millis) -> bool {
        let seen = self.data.seen.replace(n.at);
        let gap = seen.map_or(0, |s| (n.at - s).max(0));
        let watched = gap <= interval * 3 + 60_000;
        let mut changed = false;

        let open = self.data.outages.last_mut().filter(|o| o.end.is_none());
        if let Some(open) = open
            && (!watched || !is_problem(n.state))
        {
            // Away means the computer left, which says nothing about the line at home.
            let recovered = watched && n.state != MonitorState::Away;
            open.end = Some(if recovered { n.at } else { seen.unwrap_or(n.at) }.max(open.start));
            changed = true;
        }
        if watched && !n.vpn && !matches!(n.state, MonitorState::Away | MonitorState::Pending) {
            *self.data.days.entry(n.at.div_euclid(DAY)).or_default() += gap;
        }
        if !is_problem(n.state) {
            return changed;
        }
        match self.data.outages.last_mut().filter(|o| o.end.is_none()) {
            Some(open) => {
                if badness(n.state) > badness(open.state) {
                    (open.state, changed) = (n.state, true);
                }
                if open.segment.is_none() && n.segment.is_some() {
                    (open.segment, changed) = (n.segment, true);
                }
                open.vpn &= n.vpn;
            }
            None => {
                let start = if watched { n.since } else { n.at };
                self.data.outages.push(Outage {
                    start,
                    end: None,
                    state: n.state,
                    segment: n.segment,
                    vpn: n.vpn,
                });
                changed = true;
            }
        }
        changed
    }

    pub fn save(&mut self) {
        let excess = self.data.outages.len().saturating_sub(MAX_OUTAGES);
        self.data.outages.drain(..excess);
        while self.data.days.len() > MAX_DAYS {
            self.data.days.pop_first();
        }
        if let Err(e) = store::save(&self.path, &self.data) {
            log::line("outages", &e.to_string());
        }
    }

    /// Ends an open outage at the last check.
    pub fn close(&mut self) {
        if let Some(open) = self.data.outages.last_mut().filter(|o| o.end.is_none()) {
            open.end = Some(self.data.seen.unwrap_or(open.start).max(open.start));
        }
        self.data.seen = None;
    }

    /// The monitor was switched off or the app is closing.
    pub fn stop(&mut self) {
        self.close();
        self.save();
    }

    pub fn list(&self) -> &[Outage] {
        &self.data.outages
    }

    /// Adds what another tracker saw, before our own first record of it.
    pub fn merge(&mut self, mut other: Self) -> usize {
        // While both were running they saw the same ones; ours count.
        let until = |o: &Outage| o.end.unwrap_or(Millis::MAX);
        let ours = &self.data.outages;
        other.data.outages.retain(|o| !ours.iter().any(|m| m.start <= until(o) && o.start <= until(m)));
        let count = other.data.outages.len();
        for (day, time) in other.data.days {
            let mine = self.data.days.entry(day).or_default();
            *mine = (*mine).max(time);
        }
        let mine = std::mem::take(&mut self.data.outages);
        let open = mine.last().is_some_and(|o| o.end.is_none());
        self.data.outages = other.data.outages.into_iter().chain(mine).collect();
        // An open outage has to stay the last one.
        if !open {
            self.data.outages.sort_by_key(|o| o.start);
        }
        count
    }

    pub fn report(&self, from: Millis, to: Millis, speed: &[SpeedPoint]) -> Report {
        let outages: Vec<_> = self
            .data
            .outages
            .iter()
            .filter(|o| !o.vpn && o.start < to && o.end.is_none_or(|e| e > from))
            .copied()
            .collect();
        let outage_ms = outages.iter().map(|o| o.end.unwrap_or(to).min(to) - o.start.max(from)).sum();
        // Days are only counted whole; the first one may lie partly before `from`.
        let watched: Millis =
            self.data.days.range(from.div_euclid(DAY)..=to.div_euclid(DAY)).map(|(_, t)| t).sum();
        let measured_ms = watched.min(to - from).max(outage_ms);
        let stats = |source| {
            let mut v: Vec<_> = speed
                .iter()
                .filter(|p| p.source == source && (from..=to).contains(&p.at))
                .map(|p| p.download_mbps)
                .collect();
            v.sort_by(f32::total_cmp);
            Some(SpeedStats {
                tests: v.len() as u32,
                min: *v.first()?,
                median: v[v.len() / 2],
                max: *v.last()?,
            })
        };
        Report {
            from,
            to,
            uptime_pct: (measured_ms > 0)
                .then(|| 100.0 * (1.0 - outage_ms as f64 / measured_ms as f64) as f32),
            measured_ms,
            outage_ms,
            outages,
            speed_v4: stats(SpeedSource::MonitorV4),
            speed_v6: stats(SpeedSource::MonitorV6),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir;

    const EVERY: Millis = 30_000;
    const T0: Millis = 20_000 * DAY;

    fn note(i: Millis, state: MonitorState) -> Note {
        let at = T0 + i * EVERY;
        Note { at, since: at, state, segment: None, vpn: false }
    }

    fn feed(t: &mut Tracker, states: &[(Millis, MonitorState)]) {
        for (i, s) in states {
            t.note(note(*i, *s), EVERY);
        }
    }

    use MonitorState::{Away, Down, Loss, Ok};

    #[test]
    fn one_outage_keeps_its_worst_state_and_its_segment() {
        let dir = test_dir("outages");
        let mut t = Tracker::open(dir.join("o.json"));
        feed(&mut t, &[(0, Ok), (1, Loss)]);
        t.note(Note { segment: Some(Segment::FirstHop), ..note(2, Down) }, EVERY);
        feed(&mut t, &[(3, Loss), (4, Ok), (5, Ok)]);
        let expected = Outage {
            start: T0 + EVERY,
            end: Some(T0 + 4 * EVERY),
            state: Down,
            segment: Some(Segment::FirstHop),
            vpn: false,
        };
        assert_eq!(t.list(), [expected]);
        t.save();
        assert_eq!(Tracker::open(dir.join("o.json")).list(), [expected]);
    }

    #[test]
    fn sleep_leaving_home_and_a_crash_end_it_at_the_last_check() {
        let dir = test_dir("outages-gap");
        let end = Some(T0 + 2 * EVERY);
        for next in [(2000, Down), (3, Away)] {
            let mut t = Tracker::open(dir.join("none.json"));
            feed(&mut t, &[(0, Ok), (1, Down), (2, Down), next]);
            assert_eq!(t.list()[0].end, end, "{next:?}");
        }
        let mut t = Tracker::open(dir.join("crash.json"));
        feed(&mut t, &[(0, Ok), (1, Down), (2, Down)]);
        t.save();
        assert_eq!(Tracker::open(dir.join("crash.json")).list()[0].end, end);
    }

    #[test]
    fn an_outage_both_trackers_saw_counts_once() {
        let dir = test_dir("outages-merge");
        let mut t = Tracker::open(dir.join("o.json"));
        feed(&mut t, &[(10, Ok), (11, Down), (13, Ok)]);
        let mut old = Tracker::open(dir.join("old.json"));
        feed(&mut old, &[(0, Ok), (1, Loss), (2, Ok), (10, Ok), (11, Ok), (12, Down), (14, Ok)]);
        assert_eq!(t.merge(old), 1);
        assert_eq!(t.list().iter().map(|o| o.start).collect::<Vec<_>>(), [T0 + EVERY, T0 + 11 * EVERY]);
    }

    #[test]
    fn a_vpn_outage_proves_nothing_unless_it_shows_without_the_vpn_too() {
        let dir = test_dir("outages-vpn");
        let mut t = Tracker::open(dir.join("o.json"));
        t.note(note(0, Ok), EVERY);
        t.note(Note { vpn: true, ..note(1, Down) }, EVERY);
        assert!(t.report(T0, T0 + DAY, &[]).outages.is_empty());
        t.note(note(2, Down), EVERY);
        assert_eq!(t.report(T0, T0 + DAY, &[]).outages.len(), 1);
    }

    #[test]
    fn reports_uptime_over_the_watched_time_only() {
        let dir = test_dir("outages-report");
        let mut t = Tracker::open(dir.join("o.json"));
        for i in 0..100 {
            let state = if (50..60).contains(&i) { Down } else { Ok };
            t.note(note(i, state), EVERY);
        }
        let points: Vec<_> = [10.0, 30.0, 20.0]
            .into_iter()
            .map(|download_mbps| SpeedPoint {
                at: T0 + 1,
                source: SpeedSource::MonitorV4,
                download_mbps,
                upload_mbps: None,
            })
            .collect();
        let r = t.report(T0, T0 + DAY, &points);
        assert_eq!((r.measured_ms, r.outage_ms), (99 * EVERY, 10 * EVERY));
        assert!((r.uptime_pct.unwrap() - 89.9).abs() < 0.1);
        assert_eq!(r.speed_v4, Some(SpeedStats { tests: 3, min: 10.0, median: 20.0, max: 30.0 }));
        assert_eq!(r.speed_v6, None);
        assert_eq!(t.report(T0 - 9 * DAY, T0 - 8 * DAY, &[]).uptime_pct, None);
    }
}
