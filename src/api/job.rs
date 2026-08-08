//! Work that takes longer than an answer should.
//!
//! # Core never waits
//!
//! [`crate::driver::adapter`] states the rule and calls it load-bearing: a command to a radio
//! queues a frame and returns, and the light's new level arrives later as an ordinary
//! notification. That is what makes a wedged Node process a line in a log rather than a frozen
//! living room.
//!
//! Two things never got the rule. Installing a driver crosses the internet twice; pairing a
//! device is a conversation with a bridge. Both ran inside a request, holding the house.
//!
//! Releasing the lock is not enough, and that is the point of this module. It fixes the freeze
//! and leaves four problems standing:
//!
//! - **The request still hangs.** Five minutes of a socket held open is five minutes of a
//!   configurator showing a spinner and a phone deciding the network is broken.
//! - **Nothing can say how it is going.** "Fetching the index", "downloading 4 MB",
//!   "installing" are all the same blank wait.
//! - **Nothing can be cancelled.** A download nobody wants any more finishes anyway.
//! - **A retry starts a second one.** A client that gave up and asked again is now downloading
//!   the same package twice, into the same directory.
//!
//! So slow work stops being request-scoped. A request *starts* a job and answers immediately
//! with its id; the job runs on the blocking pool; and what it is doing is published through
//! the revision counter, so the screen finds out over `/events` like it finds out about
//! anything else — no new channel, no polling loop, no second mechanism to keep in step.
//!
//! # What this is not
//!
//! Not a queue, not a scheduler, and not persisted. A job lost to a restart is a job that
//! should be started again rather than resumed: half an install is not a thing to pick up in
//! the middle, and the honest answer to "was the controller rebooted" is to ask again.
//!
//! ponytail: one thread per running job, and a job cannot be cancelled once it is in a
//! blocking call — the flag is checked between steps. That covers "stop before the next
//! download", which is the case people actually hit, and not "abandon this socket now". Give
//! the fetcher a deadline it polls if that becomes the complaint.

use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

/// How many finished jobs are kept for someone to read the outcome of.
///
/// Small on purpose: this is a controller, not a build server. What a person wants is "did the
/// thing I just asked for work", and beyond a handful the answer belongs in history.
const KEEP: usize = 32;

pub type JobId = String;

#[derive(Debug, Clone, PartialEq)]
pub enum State {
    /// Still going, and what it is doing — shown to whoever is watching.
    Running(String),
    Done(Value),
    Failed(String),
    /// Asked to stop, and it did.
    Cancelled,
}

#[derive(Debug, Clone)]
pub struct Job {
    pub id: JobId,
    /// What kind of work — `install`, `setup`. Shown, and used to find a running duplicate.
    pub kind: String,
    /// What it is about: a driver id, a device. Two jobs with the same kind and subject are
    /// the same job, which is what makes a retry join rather than duplicate.
    pub about: String,
    pub state: State,
    pub started: std::time::SystemTime,
}

impl Job {
    pub fn json(&self) -> Value {
        let (state, detail) = match &self.state {
            State::Running(note) => ("running", json!(note)),
            State::Done(value) => ("done", value.clone()),
            State::Failed(why) => ("failed", json!(why)),
            State::Cancelled => ("cancelled", Value::Null),
        };
        json!({
            "id": self.id,
            "kind": self.kind,
            "about": self.about,
            "state": state,
            "detail": detail,
        })
    }
}

/// Everything running or lately finished.
///
/// Its own lock, never the runtime's — the whole point is that a job holds nothing while it
/// works. A job body that wants the house takes it briefly, like any other caller.
#[derive(Default)]
pub struct Jobs {
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    jobs: BTreeMap<JobId, Job>,
    /// Ids in the order they were started, so the oldest finished one is the one to forget.
    order: Vec<JobId>,
    cancelled: std::collections::BTreeSet<JobId>,
}

/// Handed to a running job so it can say how it is going and ask whether to stop.
pub struct Progress {
    jobs: Arc<Jobs>,
    rt: Arc<Mutex<crate::runtime::Runtime>>,
    id: JobId,
}

impl Progress {
    /// Say what is happening now. Cheap, and it reaches the screen: this bumps the revision,
    /// which is what `/events` is already watching.
    pub fn note(&self, what: impl Into<String>) {
        let what = what.into();
        {
            let mut inner = self.jobs.inner.lock().unwrap();
            if let Some(job) = inner.jobs.get_mut(&self.id) {
                job.state = State::Running(what);
            }
        }
        self.rt.lock().unwrap().touched();
    }

    /// Whether somebody has asked this to stop. Checked between steps — see the module note.
    pub fn cancelled(&self) -> bool {
        self.jobs.inner.lock().unwrap().cancelled.contains(&self.id)
    }
}

impl Jobs {
    /// Start `body` in the background, or join the one already doing this.
    ///
    /// Returns the id either way, so a client that gave up and asked again gets the job it
    /// already started rather than a second download into the same directory.
    pub fn start(
        self: &Arc<Self>,
        rt: &Arc<Mutex<crate::runtime::Runtime>>,
        kind: &str,
        about: &str,
        body: impl FnOnce(&Progress) -> Result<Value, String> + Send + 'static,
    ) -> JobId {
        {
            let inner = self.inner.lock().unwrap();
            if let Some(running) = inner.jobs.values().find(|j| {
                j.kind == kind && j.about == about && matches!(j.state, State::Running(_))
            }) {
                return running.id.clone();
            }
        }

        let id = uuid::Uuid::new_v4().to_string();
        {
            let mut inner = self.inner.lock().unwrap();
            inner.jobs.insert(
                id.clone(),
                Job {
                    id: id.clone(),
                    kind: kind.to_string(),
                    about: about.to_string(),
                    state: State::Running("starting".into()),
                    started: std::time::SystemTime::now(),
                },
            );
            inner.order.push(id.clone());
            inner.forget_old();
        }
        rt.lock().unwrap().touched();

        let progress = Progress {
            jobs: Arc::clone(self),
            rt: Arc::clone(rt),
            id: id.clone(),
        };
        let (jobs, rt, finished) = (Arc::clone(self), Arc::clone(rt), id.clone());
        std::thread::spawn(move || {
            let outcome = body(&progress);
            {
                let mut inner = jobs.inner.lock().unwrap();
                let cancelled = inner.cancelled.remove(&finished);
                if let Some(job) = inner.jobs.get_mut(&finished) {
                    job.state = match (cancelled, outcome) {
                        (true, _) => State::Cancelled,
                        (false, Ok(value)) => State::Done(value),
                        (false, Err(why)) => State::Failed(why),
                    };
                }
            }
            // The screen finds out the same way it finds out about everything else.
            rt.lock().unwrap().touched();
        });

        id
    }

    /// Ask a job to stop. It stops between steps, not mid-socket — see the module note.
    pub fn cancel(&self, id: &str) -> bool {
        let mut inner = self.inner.lock().unwrap();
        let running = inner
            .jobs
            .get(id)
            .is_some_and(|j| matches!(j.state, State::Running(_)));
        if running {
            inner.cancelled.insert(id.to_string());
        }
        running
    }

    pub fn get(&self, id: &str) -> Option<Value> {
        self.inner.lock().unwrap().jobs.get(id).map(Job::json)
    }

    /// Newest first, which is the order somebody wants to read them in.
    pub fn list(&self) -> Vec<Value> {
        let inner = self.inner.lock().unwrap();
        inner
            .order
            .iter()
            .rev()
            .filter_map(|id| inner.jobs.get(id))
            .map(Job::json)
            .collect()
    }
}

impl Inner {
    /// Forget the oldest *finished* job once there are too many. A running one is never
    /// forgotten, however old — something is still holding a thread for it.
    fn forget_old(&mut self) {
        while self.order.len() > KEEP {
            let Some(pos) = self.order.iter().position(|id| {
                self.jobs
                    .get(id)
                    .is_some_and(|j| !matches!(j.state, State::Running(_)))
            }) else {
                return;
            };
            let id = self.order.remove(pos);
            self.jobs.remove(&id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use driver_sdk::proxy::ProxyRegistry;

    fn house() -> Arc<Mutex<crate::runtime::Runtime>> {
        Arc::new(Mutex::new(crate::runtime::Runtime::new(
            ProxyRegistry::bundled().expect("the shipped contracts load"),
        )))
    }

    fn settle(jobs: &Arc<Jobs>, id: &str) -> Value {
        for _ in 0..400 {
            let job = jobs.get(id).expect("the job exists");
            if job["state"] != "running" {
                return job;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("job never finished");
    }

    #[test]
    fn a_job_answers_before_it_has_finished() {
        let (jobs, rt) = (Arc::new(Jobs::default()), house());
        let (tx, rx) = std::sync::mpsc::channel();
        let id = jobs.start(&rt, "test", "slow", move |_| {
            rx.recv().ok();
            Ok(json!({ "ok": true }))
        });

        // The whole point: an id is in hand while the work is still going.
        assert_eq!(jobs.get(&id).unwrap()["state"], "running");
        tx.send(()).unwrap();
        assert_eq!(settle(&jobs, &id)["detail"]["ok"], json!(true));
    }

    /// A client that gave up and asked again must not start a second download into the same
    /// directory. This is the case that makes a spinner into a corrupted install.
    #[test]
    fn asking_twice_joins_the_job_already_running() {
        let (jobs, rt) = (Arc::new(Jobs::default()), house());
        let (tx, rx) = std::sync::mpsc::channel();
        let runs = Arc::new(std::sync::atomic::AtomicUsize::new(0));

        let counter = Arc::clone(&runs);
        let first = jobs.start(&rt, "install", "roku.tv", move |_| {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            rx.recv().ok();
            Ok(json!({}))
        });
        let again = jobs.start(&rt, "install", "roku.tv", |_| {
            panic!("a second body ran — the retry started its own download")
        });

        assert_eq!(first, again, "the retry must join the job already running");
        tx.send(()).unwrap();
        settle(&jobs, &first);
        assert_eq!(runs.load(std::sync::atomic::Ordering::SeqCst), 1);

        // ...but once it has finished, asking again is a new job rather than the old answer.
        let fresh = jobs.start(&rt, "install", "roku.tv", |_| Ok(json!({})));
        assert_ne!(fresh, first);
        settle(&jobs, &fresh);
    }

    #[test]
    fn a_job_that_is_asked_to_stop_stops_and_says_so() {
        let (jobs, rt) = (Arc::new(Jobs::default()), house());
        let id = jobs.start(&rt, "test", "cancellable", |progress| {
            for _ in 0..400 {
                if progress.cancelled() {
                    return Ok(json!({ "stopped": true }));
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            Err("never noticed".into())
        });

        assert!(jobs.cancel(&id));
        assert_eq!(settle(&jobs, &id)["state"], "cancelled");
        assert!(
            !jobs.cancel(&id),
            "a finished job cannot be cancelled again"
        );
    }

    /// Progress has to reach the screen, and the screen is already watching the revision. If
    /// these two mechanisms drift apart, a job's progress becomes a second thing to poll.
    #[test]
    fn progress_moves_the_revision_so_a_screen_hears_about_it() {
        let (jobs, rt) = (Arc::new(Jobs::default()), house());
        let before = rt.lock().unwrap().revision();
        let (tx, rx) = std::sync::mpsc::channel();
        let id = jobs.start(&rt, "test", "noisy", move |progress| {
            progress.note("downloading");
            rx.recv().ok();
            Ok(json!({}))
        });

        for _ in 0..200 {
            if jobs.get(&id).unwrap()["detail"] == json!("downloading") {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(jobs.get(&id).unwrap()["detail"], json!("downloading"));
        assert!(
            rt.lock().unwrap().revision() > before,
            "a job that says nothing the revision can see is a job nobody is told about"
        );
        tx.send(()).unwrap();
        settle(&jobs, &id);
    }

    /// A running job is never forgotten, however old — something is still holding a thread.
    #[test]
    fn finished_jobs_are_forgotten_and_running_ones_are_not() {
        let (jobs, rt) = (Arc::new(Jobs::default()), house());
        let (tx, rx) = std::sync::mpsc::channel();
        let held = jobs.start(&rt, "test", "held", move |_| {
            rx.recv().ok();
            Ok(json!({}))
        });

        for n in 0..KEEP + 8 {
            let id = jobs.start(&rt, "test", &format!("quick {n}"), |_| Ok(json!({})));
            settle(&jobs, &id);
        }

        assert!(
            jobs.get(&held).is_some(),
            "a job still running was forgotten while it was working"
        );
        assert!(jobs.list().len() <= KEEP + 1, "{}", jobs.list().len());
        tx.send(()).unwrap();
        settle(&jobs, &held);
    }
}
