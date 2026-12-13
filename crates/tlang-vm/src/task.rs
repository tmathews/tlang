//! Tasks: work the host does somewhere else, whose result a script takes
//! later (`docs/tasks.md`).
//!
//! A native makes a pair with [`Task::new`]: it returns the [`Task`], which
//! scripts see as a `task T`, and keeps the [`Completer`], which it may move
//! to another thread. The two share one slot. The completer puts a **Rust**
//! value in it; the script's thread turns that into a tl value the first
//! time a script looks, so a host thread never touches the VM.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use crate::native::{IntoValue, NativeCx, TlType, TypeDecls};
use crate::value::Value;

/// What a task holds for the script that asks.
enum Slot<T> {
    Running,
    /// Completed, and no script has looked yet.
    Done(T),
    /// The host failed it, or dropped its completer: a runtime error for
    /// whoever finds it first.
    Failed(String),
    /// The runtime has the value.
    Taken,
    /// Stopped by a restart or a runtime error before it was done. The
    /// host's work may carry on; its result has nowhere to go.
    Cancelled,
}

struct Shared<T> {
    slot: Mutex<Slot<T>>,
    changed: Condvar,
}

impl<T> Shared<T> {
    /// The slot. A thread that panicked while holding it left it whole:
    /// every change to it is one assignment.
    fn slot(&self) -> MutexGuard<'_, Slot<T>> {
        self.slot.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The half of a task a native returns: `Task<Sprite>` is `task sprite` to
/// scripts, and `Task<()>` a bare `task`.
pub struct Task<T = ()> {
    shared: Arc<Shared<T>>,
}

/// The half of a task the host keeps, to finish it. Dropping it without
/// finishing fails the task.
pub struct Completer<T = ()> {
    shared: Arc<Shared<T>>,
}

impl<T> Task<T> {
    /// A running task and the completer that finishes it.
    #[allow(clippy::new_ret_no_self)]
    pub fn new() -> (Task<T>, Completer<T>) {
        let shared = Arc::new(Shared {
            slot: Mutex::new(Slot::Running),
            changed: Condvar::new(),
        });
        (
            Task {
                shared: shared.clone(),
            },
            Completer { shared },
        )
    }
}

impl<T> Completer<T> {
    /// Finish the task with its value.
    ///
    /// `Err` hands the value back: the task was cancelled (the scripts
    /// stopped with a runtime error, or restarted), so no script will ever
    /// see it, and what to do with it is the host's call.
    pub fn complete(self, value: T) -> Result<(), T> {
        let mut slot = self.shared.slot();
        if !matches!(*slot, Slot::Running) {
            return Err(value);
        }
        *slot = Slot::Done(value);
        self.shared.changed.notify_all();
        Ok(())
    }

    /// Fail the task: a runtime error that stops the scripts, like a
    /// native returning `Err`. For an outcome the game expects, complete
    /// with a value that says so instead.
    pub fn fail(self, message: impl Into<String>) {
        let mut slot = self.shared.slot();
        if matches!(*slot, Slot::Running) {
            *slot = Slot::Failed(message.into());
            self.shared.changed.notify_all();
        }
    }

    /// Whether the task was cancelled, so the work can stop early.
    pub fn is_cancelled(&self) -> bool {
        matches!(*self.shared.slot(), Slot::Cancelled)
    }
}

impl<T> Drop for Completer<T> {
    fn drop(&mut self) {
        let mut slot = self.shared.slot();
        if matches!(*slot, Slot::Running) {
            *slot = Slot::Failed("the host dropped it without completing it".to_string());
            self.shared.changed.notify_all();
        }
    }
}

/// What a task can produce: a tl type, or `()` for a bare `task`.
pub trait TaskValue: Send + 'static {
    fn tl_task() -> String;
    fn tl_decls(decls: &mut TypeDecls);
    fn into_task_value(self, cx: &NativeCx) -> Value;
}

impl TaskValue for () {
    fn tl_task() -> String {
        "task".to_string()
    }
    fn tl_decls(_: &mut TypeDecls) {}
    fn into_task_value(self, _: &NativeCx) -> Value {
        Value::Unit
    }
}

impl<T: TlType + IntoValue + Send + 'static> TaskValue for T {
    fn tl_task() -> String {
        format!("task {}", T::tl_name())
    }
    fn tl_decls(decls: &mut TypeDecls) {
        T::tl_decls(decls);
    }
    fn into_task_value(self, cx: &NativeCx) -> Value {
        self.into_value(cx)
    }
}

impl<T: TaskValue> TlType for Task<T> {
    fn tl_name() -> String {
        T::tl_task()
    }

    fn tl_decls(decls: &mut TypeDecls) {
        T::tl_decls(decls);
    }
}

impl<T: TaskValue> IntoValue for Task<T> {
    fn into_value(self, cx: &NativeCx) -> Value {
        let link: Arc<dyn Link> = self.shared;
        cx.tasks.links.borrow_mut().push(link.clone());
        Value::Task(Rc::new(TaskObj {
            state: RefCell::new(TaskState::Running(link)),
        }))
    }
}

/// What the runtime found in a task's slot.
enum Taken {
    Running,
    Value(Value),
    Failed(String),
    Cancelled,
}

#[derive(PartialEq)]
enum LinkState {
    Running,
    Failed,
    /// Done or cancelled: nothing more will happen to it.
    Settled,
}

/// A task's slot, whatever its type: how the runtime reaches it.
trait Link {
    fn state(&self) -> LinkState;
    /// Block until it is no longer running.
    fn wait(&self);
    /// Cancel it if it is still running.
    fn cancel(&self);
    /// Take what it holds. A failure is reported once: taking it leaves
    /// the task cancelled.
    fn take(&self, cx: &NativeCx) -> Taken;
}

impl<T: TaskValue> Link for Shared<T> {
    fn state(&self) -> LinkState {
        match *self.slot() {
            Slot::Running => LinkState::Running,
            Slot::Failed(_) => LinkState::Failed,
            Slot::Done(_) | Slot::Taken | Slot::Cancelled => LinkState::Settled,
        }
    }

    fn wait(&self) {
        let mut slot = self.slot();
        while matches!(*slot, Slot::Running) {
            slot = self.changed.wait(slot).unwrap_or_else(|e| e.into_inner());
        }
    }

    fn cancel(&self) {
        let mut slot = self.slot();
        if matches!(*slot, Slot::Running | Slot::Failed(_)) {
            *slot = Slot::Cancelled;
        }
    }

    fn take(&self, cx: &NativeCx) -> Taken {
        let mut slot = self.slot();
        let next = match *slot {
            Slot::Running => return Taken::Running,
            Slot::Taken | Slot::Cancelled => return Taken::Cancelled,
            Slot::Done(_) => Slot::Taken,
            Slot::Failed(_) => Slot::Cancelled,
        };
        let found = std::mem::replace(&mut *slot, next);
        // Building the value may run for a while; the host's thread
        // shouldn't wait on it to ask whether it was cancelled.
        drop(slot);
        match found {
            Slot::Done(value) => Taken::Value(value.into_task_value(cx)),
            Slot::Failed(message) => Taken::Failed(message),
            _ => unreachable!("matched above"),
        }
    }
}

/// A `task` value: a reference, like a sig or a list.
pub struct TaskObj {
    state: RefCell<TaskState>,
}

enum TaskState {
    Running(Arc<dyn Link>),
    /// `Unit` for a bare task.
    Done(Value),
    Cancelled,
}

/// The message of a runtime error from a task.
fn failed(message: &str) -> String {
    format!("a task failed: {message}")
}

impl TaskObj {
    /// A task that is already done: what an unassigned `task T` is, holding
    /// `T`'s default.
    pub(crate) fn done(value: Value) -> Rc<TaskObj> {
        Rc::new(TaskObj {
            state: RefCell::new(TaskState::Done(value)),
        })
    }

    /// Bring the state up to date with the host's half. `Err` is a failure
    /// to stop the script with.
    fn poll(&self, cx: &NativeCx) -> Result<(), String> {
        let taken = match &*self.state.borrow() {
            TaskState::Running(link) => link.take(cx),
            _ => return Ok(()),
        };
        let next = match taken {
            Taken::Running => return Ok(()),
            Taken::Value(value) => TaskState::Done(value),
            Taken::Cancelled => TaskState::Cancelled,
            Taken::Failed(message) => {
                *self.state.borrow_mut() = TaskState::Cancelled;
                return Err(failed(&message));
            }
        };
        *self.state.borrow_mut() = next;
        Ok(())
    }

    /// `ready t`: whether it is done. A cancelled task is: nothing more
    /// will happen to it.
    pub(crate) fn ready(&self, cx: &NativeCx) -> Result<bool, String> {
        self.poll(cx)?;
        Ok(!matches!(*self.state.borrow(), TaskState::Running(_)))
    }

    /// `get t`: its value, once it is done.
    pub(crate) fn get(&self, cx: &NativeCx) -> Result<Value, String> {
        self.poll(cx)?;
        let waiting = match &*self.state.borrow() {
            TaskState::Running(link) => Some(link.clone()),
            _ => None,
        };
        if let Some(link) = waiting {
            link.wait();
            self.poll(cx)?;
        }
        match &*self.state.borrow() {
            TaskState::Done(value) => Ok(value.clone()),
            TaskState::Cancelled => Err(
                "this task was cancelled: the scripts stopped or restarted before it was done"
                    .to_string(),
            ),
            TaskState::Running(_) => unreachable!("waited for it"),
        }
    }

    /// Finish a task made with [`TaskObj::done`], for one whose value is
    /// only known after the task itself is needed.
    pub(crate) fn set_done(&self, value: Value) {
        *self.state.borrow_mut() = TaskState::Done(value);
    }

    /// The value of a done task, for looking inside without running it.
    pub(crate) fn value(&self) -> Option<Value> {
        match &*self.state.borrow() {
            TaskState::Done(value) => Some(value.clone()),
            _ => None,
        }
    }

    /// Whether the host is still working on it, as far as a script has
    /// seen.
    pub(crate) fn is_running(&self) -> bool {
        matches!(*self.state.borrow(), TaskState::Running(_))
    }

    /// Let go of a done task's value, to break a cycle through it.
    pub(crate) fn clear(&self) -> Option<Value> {
        match std::mem::replace(&mut *self.state.borrow_mut(), TaskState::Cancelled) {
            TaskState::Done(value) => Some(value),
            other => {
                *self.state.borrow_mut() = other;
                None
            }
        }
    }
}

/// The host tasks a VM has handed to its scripts and not yet seen finish:
/// what "are any running?" and "wait for all of them" are asked of, and
/// what a runtime error or a restart cancels. A task a script dropped stays
/// here until it finishes: its work still does.
#[derive(Default)]
pub(crate) struct Tasks {
    links: RefCell<Vec<Arc<dyn Link>>>,
}

impl Tasks {
    /// How many are still running.
    pub fn running(&self) -> usize {
        let mut links = self.links.borrow_mut();
        links.retain(|link| link.state() != LinkState::Settled);
        links
            .iter()
            .filter(|link| link.state() == LinkState::Running)
            .count()
    }

    /// The failure of a task no script has found yet, as a runtime error's
    /// message. Reported once.
    pub fn failure(&self, cx: &NativeCx) -> Option<String> {
        let mut links = self.links.borrow_mut();
        links.retain(|link| link.state() != LinkState::Settled);
        let at = links
            .iter()
            .position(|link| link.state() == LinkState::Failed)?;
        match links.remove(at).take(cx) {
            Taken::Failed(message) => Some(failed(&message)),
            _ => None,
        }
    }

    /// Block until none is running.
    pub fn wait(&self) {
        let links = self.links.borrow().clone();
        for link in links {
            link.wait();
        }
    }

    /// Cancel every task still running.
    pub fn cancel(&self) {
        for link in self.links.borrow_mut().drain(..) {
            link.cancel();
        }
    }

    /// Take over another VM's tasks: a reload's new program carries on
    /// with the old one's.
    pub fn adopt(&self, other: &Tasks) {
        self.links
            .borrow_mut()
            .append(&mut other.links.borrow_mut());
    }
}

impl Drop for Tasks {
    fn drop(&mut self) {
        self.cancel();
    }
}
