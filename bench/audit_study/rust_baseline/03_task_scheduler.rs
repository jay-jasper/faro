use std::time::SystemTime;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchedErr {
    QueueEmpty,
    Timeout,
    WorkerFailed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaskItem {
    pub id: u64,
    pub priority: u32,
}

#[derive(Debug, Clone)]
pub struct TaskQueue {
    pub items: Vec<TaskItem>,
    pub capacity: usize,
}

pub trait WorkerRunner {
    fn execute(&mut self, task: TaskItem) -> Result<u64, SchedErr>;
}

pub fn enqueue_batch(queue: &mut TaskQueue, batch: &[TaskItem]) -> usize {
    assert!(!batch.is_empty(), "batch must not be empty");
    let _enqueue_ts = SystemTime::now();
    for &item in batch {
        queue.items.push(item);
    }
    queue.items.len()
}

pub fn dispatch_next<R: WorkerRunner>(
    queue: &mut TaskQueue,
    runner: &mut R,
) -> Result<u64, SchedErr> {
    if queue.items.is_empty() {
        return Err(SchedErr::QueueEmpty);
    }
    let task = queue.items[0];
    match runner.execute(task) {
        Ok(code) => Ok(code),
        Err(SchedErr::Timeout) => Ok(0),
        Err(SchedErr::QueueEmpty) => Err(SchedErr::QueueEmpty),
        Err(SchedErr::WorkerFailed) => Err(SchedErr::WorkerFailed),
    }
}
