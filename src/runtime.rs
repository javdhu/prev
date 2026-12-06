use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;

type Task = Box<dyn FnOnce() + Send + 'static>;

struct Queue {
    tasks: VecDeque<(u64, Arc<AtomicU64>, Task)>,
    closed: bool,
}

/// Zero-dep LIFO worker pool with per-channel generation cancellation so rapid page flips
/// or zoom/resize storms always prioritize the newest frame and discard stale work.
pub struct WorkerPool {
    shared: Arc<(Mutex<Queue>, Condvar)>,
    stop: Arc<AtomicBool>,
    threads: Vec<thread::JoinHandle<()>>,
}

impl WorkerPool {
    pub fn new(num_workers: usize) -> Self {
        let shared = Arc::new((
            Mutex::new(Queue {
                tasks: VecDeque::new(),
                closed: false,
            }),
            Condvar::new(),
        ));
        let stop = Arc::new(AtomicBool::new(false));
        let mut threads = Vec::with_capacity(num_workers);

        for i in 0..num_workers.max(1) {
            let sh = Arc::clone(&shared);
            let st = Arc::clone(&stop);
            if let Ok(h) = thread::Builder::new()
                .name(format!("prev-worker-{i}"))
                .spawn(move || {
                    loop {
                        let job = {
                            let (lock, cv) = &*sh;
                            let mut q = lock.lock().unwrap();
                            while q.tasks.is_empty() && !q.closed {
                                q = cv.wait(q).unwrap();
                            }
                            if q.closed {
                                break;
                            }
                            // LIFO pop: newest render request runs first!
                            q.tasks.pop_back()
                        };
                        if st.load(Ordering::Relaxed) {
                            break;
                        }
                        if let Some((epoch, current_epoch, task)) = job
                            && epoch == current_epoch.load(Ordering::Acquire) {
                                task();
                            }
                    }
                })
            {
                threads.push(h);
            }
        }
        Self {
            shared,
            stop,
            threads,
        }
    }

    pub fn spawn_latest<F>(&self, epoch: u64, current_epoch: Arc<AtomicU64>, f: F)
    where
        F: FnOnce() + Send + 'static,
    {
        let (lock, cv) = &*self.shared;
        if let Ok(mut q) = lock.lock() {
            if q.tasks.len() > 32 {
                q.tasks.pop_front();
            }
            q.tasks.push_back((epoch, current_epoch, Box::new(f)));
            cv.notify_one();
        }
    }
}

impl Drop for WorkerPool {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let (lock, cv) = &*self.shared;
        if let Ok(mut q) = lock.lock() {
            q.closed = true;
            q.tasks.clear();
            cv.notify_all();
        }
        for h in self.threads.drain(..) {
            let _ = h.join();
        }
    }
}
