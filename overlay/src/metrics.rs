use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stats {
    pub count: usize,
    pub median: Duration,
    pub p95: Duration,
}

pub fn summarize(samples: &[Duration]) -> Option<Stats> {
    if samples.is_empty() {
        return None;
    }
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    Some(Stats {
        count: sorted.len(),
        median: nearest_rank(&sorted, 50),
        p95: nearest_rank(&sorted, 95),
    })
}

fn nearest_rank(sorted: &[Duration], percent: usize) -> Duration {
    let rank = (sorted.len() * percent).div_ceil(100);
    sorted[rank.saturating_sub(1)]
}

const NAMES: [&str; 4] = ["show-hover", "show-option", "switch", "hide"];
// Recent samples kept per kind; older ones are dropped.
const LIMIT: usize = 1000;
const REPORT_EVERY: usize = 20;

// Show kinds are named after the last required input: the hover event or the Option press.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    ShowHover,
    ShowOption,
    Switch,
    Hide,
}

struct Pending {
    kind: Kind,
    start: Instant,
    // App text revision that completes this change, unknown until the lookup is answered.
    revision: Option<u64>,
}

#[derive(Default)]
struct Series {
    samples: Vec<Duration>,
    total: usize,
    // Lookups superseded or left without text.
    cancelled: usize,
    // Texts replaced before any frame presented them.
    unpresented: usize,
}

// Latency from the arrival of the last required input to the moment the window is shown over
// a presented frame with the matching text revision, or natively hidden. Stores durations only.
#[derive(Default)]
pub struct Recorder {
    series: [Series; 4],
    show: Option<Pending>,
    hide: Option<Pending>,
}

impl Recorder {
    pub fn from_env() -> Option<Self> {
        (std::env::var_os("MTGA_OVERLAY_METRICS").is_some_and(|value| value == "1"))
            .then(Self::default)
    }

    // A lookup without a measured cause (language change) is not attributed.
    pub fn lookup(&mut self, cause: Option<(Kind, Instant)>) {
        let next = cause.map(|(kind, start)| Pending {
            kind,
            start,
            revision: None,
        });
        if let Some(old) = std::mem::replace(&mut self.show, next) {
            self.discard(old);
        }
    }

    pub fn shown(&mut self, revision: u64) {
        if let Some(pending) = &mut self.show {
            pending.revision = Some(revision);
        }
    }

    pub fn hidden(&mut self, start: Instant, revision: u64) {
        let next = Pending {
            kind: Kind::Hide,
            start,
            revision: Some(revision),
        };
        if let Some(old) = self.hide.replace(next) {
            self.discard(old);
        }
    }

    // The window became visible over a presented frame drawn for `revision`.
    pub fn revealed(&mut self, revision: u64, at: Instant) {
        let Some(pending) = self.show.take() else {
            return;
        };
        match pending.revision {
            Some(done) if done == revision => self.record(pending.kind, at - pending.start),
            Some(done) if done < revision => self.series[pending.kind as usize].unpresented += 1,
            _ => self.show = Some(pending),
        }
    }

    // The window is natively hidden while the app holds `revision`.
    pub fn concealed(&mut self, revision: u64, at: Instant) {
        if let Some(pending) = self.hide.take_if(|p| p.revision <= Some(revision)) {
            self.record(Kind::Hide, at - pending.start);
        }
    }

    pub fn report(&self) {
        for (index, series) in self.series.iter().enumerate() {
            if series.total + series.cancelled + series.unpresented > 0 {
                self.print(index);
            }
        }
    }

    fn discard(&mut self, old: Pending) {
        let series = &mut self.series[old.kind as usize];
        if old.revision.is_some() {
            series.unpresented += 1;
        } else {
            series.cancelled += 1;
        }
    }

    fn record(&mut self, kind: Kind, duration: Duration) {
        let series = &mut self.series[kind as usize];
        if series.samples.len() == LIMIT {
            series.samples.remove(0);
        }
        series.samples.push(duration);
        series.total += 1;
        if series.total.is_multiple_of(REPORT_EVERY) {
            self.print(kind as usize);
        }
    }

    fn print(&self, index: usize) {
        let series = &self.series[index];
        let ms = |d: Duration| d.as_secs_f64() * 1000.;
        let (median, p95) =
            summarize(&series.samples).map_or((0., 0.), |s| (ms(s.median), ms(s.p95)));
        eprintln!(
            "metrics {}: n={} total={} median={median:.1}ms p95={p95:.1}ms cancelled={} unpresented={}",
            NAMES[index],
            series.samples.len(),
            series.total,
            series.cancelled,
            series.unpresented
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn later(base: Instant, ms: u64) -> Instant {
        base + Duration::from_millis(ms)
    }

    fn series(recorder: &Recorder, kind: Kind) -> &Series {
        &recorder.series[kind as usize]
    }

    #[test]
    fn show_hover_records_from_hover_arrival() {
        let t = Instant::now();
        let mut recorder = Recorder::default();
        recorder.lookup(Some((Kind::ShowHover, t)));
        recorder.shown(1);
        recorder.revealed(1, later(t, 40));

        let hover = series(&recorder, Kind::ShowHover);
        assert_eq!(hover.samples, vec![Duration::from_millis(40)]);
        assert_eq!(hover.total, 1);
        assert_eq!((hover.cancelled, hover.unpresented), (0, 0));
    }

    #[test]
    fn show_option_records_from_option_arrival() {
        let t = Instant::now();
        let mut recorder = Recorder::default();
        recorder.lookup(Some((Kind::ShowOption, t)));
        recorder.shown(1);
        recorder.revealed(1, later(t, 25));

        let option = series(&recorder, Kind::ShowOption);
        assert_eq!(option.samples, vec![Duration::from_millis(25)]);
        assert_eq!(option.total, 1);
    }

    #[test]
    fn switch_records_after_previous_frame() {
        let t = Instant::now();
        let mut recorder = Recorder::default();
        recorder.lookup(Some((Kind::ShowHover, t)));
        recorder.shown(1);
        recorder.revealed(1, later(t, 30));
        recorder.lookup(Some((Kind::Switch, later(t, 100))));
        recorder.shown(2);
        recorder.revealed(2, later(t, 145));

        assert_eq!(
            series(&recorder, Kind::ShowHover).samples,
            vec![Duration::from_millis(30)]
        );
        let switch = series(&recorder, Kind::Switch);
        assert_eq!(switch.samples, vec![Duration::from_millis(45)]);
        assert_eq!(switch.total, 1);
    }

    #[test]
    fn hide_records_from_hide_arrival() {
        let t = Instant::now();
        let mut recorder = Recorder::default();
        recorder.hidden(later(t, 100), 2);
        recorder.concealed(2, later(t, 103));
        recorder.hidden(later(t, 200), 3);
        recorder.lookup(Some((Kind::ShowHover, later(t, 200))));
        recorder.shown(4);
        recorder.concealed(4, later(t, 204));

        let hide = series(&recorder, Kind::Hide);
        assert_eq!(
            hide.samples,
            vec![Duration::from_millis(3), Duration::from_millis(4)]
        );
        assert_eq!(hide.total, 2);
        // Hiding the window does not present the pending text.
        assert_eq!(series(&recorder, Kind::ShowHover).total, 0);
        assert!(recorder.show.is_some());
    }

    #[test]
    fn cancelled_lookup_before_text_arrives() {
        let t = Instant::now();
        let mut recorder = Recorder::default();
        recorder.lookup(Some((Kind::ShowHover, t)));
        recorder.lookup(Some((Kind::Switch, later(t, 10))));
        recorder.shown(2);
        recorder.revealed(2, later(t, 50));

        let hover = series(&recorder, Kind::ShowHover);
        assert_eq!(hover.cancelled, 1);
        assert_eq!(hover.total, 0);
        assert!(hover.samples.is_empty());
        assert_eq!(
            series(&recorder, Kind::Switch).samples,
            vec![Duration::from_millis(40)]
        );
    }

    #[test]
    fn unpresented_frame_advances_revision() {
        let t = Instant::now();
        let mut recorder = Recorder::default();
        recorder.lookup(Some((Kind::ShowHover, t)));
        recorder.shown(1);
        recorder.revealed(2, later(t, 10));

        let hover = series(&recorder, Kind::ShowHover);
        assert_eq!(hover.unpresented, 1);
        assert_eq!(hover.total, 0);
        assert!(hover.samples.is_empty());
        assert!(recorder.show.is_none());
    }

    #[test]
    fn replaced_text_before_frame_is_unpresented() {
        let t = Instant::now();
        let mut recorder = Recorder::default();
        recorder.lookup(Some((Kind::ShowHover, t)));
        recorder.shown(1);
        recorder.lookup(Some((Kind::Switch, later(t, 20))));

        let hover = series(&recorder, Kind::ShowHover);
        assert_eq!(hover.unpresented, 1);
        assert_eq!(hover.total, 0);
        assert!(hover.samples.is_empty());
    }
}
