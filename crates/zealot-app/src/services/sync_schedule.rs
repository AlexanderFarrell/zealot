//! When a replica pushes and pulls (Z-E17-013 R12). Pure: the daemon's loop
//! feeds it the time and what is pending, and runs what it says.
//!
//! - **Push** once local work has been quiet for 30 seconds, and no later
//!   than 2 minutes after it was first seen pending. A save folds into its
//!   open revision only while that is unpushed, so pushing late keeps a
//!   writing session to a few revisions.
//! - **Pull** with every push; every 5 seconds while anything changed
//!   recently in either direction; every 60 seconds after about 2 minutes of
//!   quiet. A "pull now" request (the hub's nudge, Z-E17-020) pulls at once.
//! - **Back off** after a failure from 5 seconds, doubling up to 5 minutes.
//!   A success resets it; so does a local edit, unless the hub refused the
//!   key, which a new edit won't fix.

/// Milliseconds.
pub const QUIET: i64 = 30_000;
pub const PUSH_CAP: i64 = 120_000;
pub const ACTIVE_PULL: i64 = 5_000;
pub const IDLE_PULL: i64 = 60_000;
/// How long after the last change pulls stay frequent.
pub const ACTIVE_WINDOW: i64 = 120_000;
pub const BACKOFF_MIN: i64 = 5_000;
pub const BACKOFF_MAX: i64 = 300_000;

/// What is waiting to push, as the loop sees it on each tick.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Pending {
    pub change_sets: i64,
    /// The latest pending save, epoch ms.
    pub last_edit: Option<i64>,
}

/// One sync to run now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Run {
    /// Push pending work first (a pull always follows).
    pub push: bool,
}

/// How a run went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// `moved`: something was pushed or pulled.
    Ok { moved: bool },
    /// The hub couldn't be reached or failed.
    Failed,
    /// The hub refused the key.
    Unauthorized,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Backoff {
    delay: i64,
    until: i64,
    auth: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Schedule {
    /// The last time anything changed: a local edit, a push, a pull that
    /// brought something.
    last_change: Option<i64>,
    /// The latest local save seen.
    seen_edit: Option<i64>,
    /// When pending work was first seen, for the push cap.
    pending_since: Option<i64>,
    /// The last push attempt, and the latest save it carried. Work it left
    /// pending (a user with no key) waits for a new edit or the cap.
    last_push: Option<(i64, Option<i64>)>,
    next_pull: i64,
    backoff: Option<Backoff>,
    pull_requested: bool,
    /// Push whatever is pending on the next tick (resuming sync).
    push_requested: bool,
}

impl Schedule {
    /// A schedule that pulls at once.
    pub fn new() -> Self {
        Self::default()
    }

    /// Ask for a pull on the next tick (the hub's nudge, a person's "sync now").
    pub fn request_pull(&mut self) {
        self.pull_requested = true;
    }

    /// Sync was resumed: drop any backoff and push and pull on the next
    /// tick (Z-E17-024).
    pub fn resume(&mut self) {
        self.backoff = None;
        self.pull_requested = true;
        self.push_requested = true;
    }

    /// Seconds of backoff in force, if any.
    pub fn backoff_secs(&self) -> Option<u64> {
        self.backoff.map(|b| (b.delay / 1000) as u64)
    }

    /// Whether the last failure was the hub refusing the key.
    pub fn auth_failed(&self) -> bool {
        self.backoff.is_some_and(|b| b.auth)
    }

    /// When the next sync is due at the latest (epoch ms), with nothing new.
    pub fn next_at(&self, pending: Pending) -> i64 {
        if let Some(b) = self.backoff {
            return b.until;
        }
        match self.push_due_at(pending) {
            Some(push) => push.min(self.next_pull),
            None => self.next_pull,
        }
    }

    fn push_due_at(&self, pending: Pending) -> Option<i64> {
        if pending.change_sets == 0 {
            return None;
        }
        let since = self.pending_since?;
        let quiet = pending.last_edit.map(|e| e + QUIET).unwrap_or(since);
        let due = quiet.min(since + PUSH_CAP);
        match self.last_push {
            // Already pushed what's pending and it stayed (held): only the
            // cap brings another try.
            Some((at, carried)) if carried >= pending.last_edit => Some(at + PUSH_CAP),
            _ => Some(due),
        }
    }

    /// Called on every tick: what to run now, if anything.
    pub fn tick(&mut self, now: i64, pending: Pending) -> Option<Run> {
        if pending.last_edit > self.seen_edit {
            self.seen_edit = pending.last_edit;
            self.last_change = Some(now);
            self.next_pull = self.next_pull.min(now + ACTIVE_PULL);
            if let Some(b) = &mut self.backoff
                && !b.auth
            {
                b.delay = BACKOFF_MIN;
                b.until = b.until.min(now + BACKOFF_MIN);
            }
        }
        if pending.change_sets == 0 {
            self.pending_since = None;
        } else if self.pending_since.is_none() {
            self.pending_since = Some(now);
        }
        if let Some(b) = self.backoff {
            if now < b.until {
                return None;
            }
            let push = self.push_due_at(pending).is_some_and(|at| now >= at);
            return Some(Run { push });
        }
        let push = (self.push_requested && pending.change_sets > 0)
            || self.push_due_at(pending).is_some_and(|at| now >= at);
        if push || now >= self.next_pull || self.pull_requested {
            return Some(Run { push });
        }
        None
    }

    /// Called after each run with how it went.
    pub fn record(&mut self, now: i64, run: Run, pending: Pending, outcome: Outcome) {
        self.pull_requested = false;
        self.push_requested = false;
        if run.push {
            self.last_push = Some((now, pending.last_edit));
        }
        match outcome {
            Outcome::Ok { moved } => {
                self.backoff = None;
                if moved {
                    self.last_change = Some(now);
                }
                let active = self.last_change.is_some_and(|c| now - c < ACTIVE_WINDOW);
                self.next_pull = now + if active { ACTIVE_PULL } else { IDLE_PULL };
            }
            Outcome::Failed | Outcome::Unauthorized => {
                let delay = self
                    .backoff
                    .map(|b| (b.delay * 2).min(BACKOFF_MAX))
                    .unwrap_or(BACKOFF_MIN);
                self.backoff = Some(Backoff {
                    delay,
                    until: now + delay,
                    auth: outcome == Outcome::Unauthorized,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: i64 = 1000;

    /// Drives a schedule second by second against a fake replica: saves
    /// fold into one pending change set until it is pushed.
    struct Sim {
        schedule: Schedule,
        now: i64,
        pending: Pending,
        pushes: Vec<i64>,
        pulls: Vec<i64>,
        online: bool,
        auth_ok: bool,
        requests: usize,
    }

    impl Sim {
        fn new() -> Self {
            Self {
                schedule: Schedule::new(),
                now: 1_000_000,
                pending: Pending::default(),
                pushes: Vec::new(),
                pulls: Vec::new(),
                online: true,
                auth_ok: true,
                requests: 0,
            }
        }

        fn save(&mut self) {
            self.pending = Pending {
                change_sets: 1,
                last_edit: Some(self.now),
            };
        }

        fn step(&mut self) {
            if let Some(run) = self.schedule.tick(self.now, self.pending) {
                self.requests += 1;
                let outcome = if !self.online {
                    Outcome::Failed
                } else if !self.auth_ok {
                    Outcome::Unauthorized
                } else {
                    let moved = run.push && self.pending.change_sets > 0;
                    if moved {
                        self.pushes.push(self.now);
                    }
                    self.pulls.push(self.now);
                    Outcome::Ok { moved }
                };
                self.schedule.record(self.now, run, self.pending, outcome);
                if outcome == (Outcome::Ok { moved: true }) {
                    self.pending = Pending::default();
                }
            }
            self.now += S;
        }

        fn run_for(&mut self, secs: i64) {
            for _ in 0..secs {
                self.step();
            }
        }

        fn saving_for(&mut self, secs: i64, every: i64) {
            for i in 0..secs {
                if i % every == 0 {
                    self.save();
                }
                self.step();
            }
        }
    }

    #[test]
    fn a_minute_of_steady_saves_gives_at_most_two_pushes() {
        let mut sim = Sim::new();
        sim.run_for(10);
        sim.saving_for(60, 2);
        sim.run_for(60);
        assert!(!sim.pushes.is_empty(), "the work reaches the hub");
        assert!(sim.pushes.len() <= 2, "pushes at {:?}", sim.pushes);
    }

    #[test]
    fn a_pause_of_30_seconds_pushes() {
        let mut sim = Sim::new();
        sim.run_for(3);
        sim.save();
        let saved = sim.now;
        sim.run_for(40);
        assert_eq!(sim.pushes.len(), 1);
        let after = sim.pushes[0] - saved;
        assert!(
            (QUIET..QUIET + 2 * S).contains(&after),
            "pushed {after} ms after the save"
        );
    }

    #[test]
    fn a_long_session_pushes_by_the_cap() {
        let mut sim = Sim::new();
        sim.run_for(3);
        let start = sim.now;
        sim.saving_for(300, 5);
        assert!(sim.pushes.len() >= 2, "pushes at {:?}", sim.pushes);
        assert!(sim.pushes[0] - start <= PUSH_CAP + 2 * S);
        for pair in sim.pushes.windows(2) {
            assert!(pair[1] - pair[0] <= PUSH_CAP + 6 * S);
        }
    }

    #[test]
    fn quiet_means_one_pull_a_minute() {
        let mut sim = Sim::new();
        sim.run_for(10 * 60);
        assert!(
            sim.pulls.len() <= 11,
            "{} pulls in 10 quiet minutes",
            sim.pulls.len()
        );
        assert!(sim.pulls.len() >= 10);
    }

    #[test]
    fn pulls_are_frequent_while_active_then_slow_down() {
        let mut sim = Sim::new();
        sim.run_for(2);
        sim.save();
        sim.run_for(40); // push at ~30 s
        let pushed = sim.pushes[0];
        sim.run_for(200);
        let soon = sim
            .pulls
            .iter()
            .filter(|p| **p > pushed && **p <= pushed + 60 * S)
            .count();
        let later = sim
            .pulls
            .iter()
            .filter(|p| **p > pushed + 140 * S && **p <= pushed + 200 * S)
            .count();
        assert!(soon >= 10, "{soon} pulls in the minute after a push");
        assert!(later <= 2, "{later} pulls a couple of minutes later");
    }

    #[test]
    fn offline_backs_off_to_five_minutes() {
        let mut sim = Sim::new();
        sim.online = false;
        sim.run_for(30 * 60);
        // 5, 10, 20, 40, 80, 160, then 300 s apart: about 11 tries in 30 minutes.
        assert!(sim.requests <= 13, "{} tries offline", sim.requests);
        let delays = sim.schedule.backoff_secs();
        assert_eq!(delays, Some(300));
    }

    #[test]
    fn a_local_edit_resets_the_backoff_and_coming_back_online_pushes() {
        let mut sim = Sim::new();
        sim.online = false;
        sim.run_for(20 * 60);
        assert_eq!(sim.schedule.backoff_secs(), Some(300));
        sim.save();
        sim.step();
        assert_eq!(sim.schedule.backoff_secs(), Some(5));
        sim.online = true;
        sim.run_for(40);
        assert_eq!(
            sim.pushes.len(),
            1,
            "the edit reaches the hub within a push window"
        );
        assert_eq!(sim.schedule.backoff_secs(), None);
    }

    #[test]
    fn a_refused_key_is_not_reset_by_edits() {
        let mut sim = Sim::new();
        sim.auth_ok = false;
        sim.run_for(10 * 60);
        assert!(sim.schedule.auth_failed());
        let before = sim.schedule.backoff_secs();
        sim.save();
        sim.step();
        assert_eq!(sim.schedule.backoff_secs(), before);
    }

    #[test]
    fn held_work_is_not_pushed_every_tick() {
        let mut sim = Sim::new();
        sim.save();
        // The hub keeps it pending (no key for that user): pushed, stays.
        let held = sim.pending;
        let mut pushes = 0;
        for _ in 0..600 {
            if let Some(run) = sim.schedule.tick(sim.now, held) {
                if run.push {
                    pushes += 1;
                }
                sim.schedule
                    .record(sim.now, run, held, Outcome::Ok { moved: false });
            }
            sim.now += S;
        }
        assert!(pushes <= 6, "{pushes} pushes of held work in 10 minutes");
    }

    #[test]
    fn a_pull_request_pulls_at_once() {
        let mut sim = Sim::new();
        sim.run_for(5);
        let before = sim.pulls.len();
        sim.schedule.request_pull();
        sim.step();
        assert_eq!(sim.pulls.len(), before + 1);
    }

    #[test]
    fn resuming_pushes_and_pulls_at_once_without_backoff() {
        let mut sim = Sim::new();
        sim.online = false;
        sim.run_for(20 * 60);
        assert_eq!(sim.schedule.backoff_secs(), Some(300));
        sim.online = true;
        sim.save();
        sim.step();
        let pushes = sim.pushes.len();
        sim.schedule.resume();
        sim.step();
        assert_eq!(
            sim.pushes.len(),
            pushes + 1,
            "the edit goes on the first tick"
        );
        assert_eq!(sim.schedule.backoff_secs(), None);
    }

    #[test]
    fn next_at_tells_when_the_push_is_due() {
        let mut schedule = Schedule::new();
        let now = 1_000_000;
        let pending = Pending {
            change_sets: 1,
            last_edit: Some(now),
        };
        let run = schedule.tick(now, Pending::default()).unwrap();
        schedule.record(now, run, Pending::default(), Outcome::Ok { moved: false });
        assert_eq!(schedule.next_at(Pending::default()), now + IDLE_PULL);
        assert!(schedule.tick(now + S, pending).is_none());
        // The edit brings the pull forward; the push waits for quiet.
        assert_eq!(schedule.next_at(pending), now + S + ACTIVE_PULL);
        assert_eq!(schedule.push_due_at(pending), Some(now + QUIET));
    }
}
