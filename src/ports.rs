use crate::model::{
    Admission, Claim, EngineStats, Event, Node, Payload, Publication, Result, Revision, RunSummary,
    RunView, StartRun, WorkflowSummary,
};

pub trait WorkflowStore {
    fn publish(&mut self, publication: Publication) -> Result<Revision>;
    fn revision(&self, id: &str, revision: Option<i64>) -> Result<Revision>;
    fn workflows(&self) -> Result<Vec<WorkflowSummary>>;
}

pub trait ExecutionQueue {
    fn submit(&mut self, request: StartRun, now: i64) -> Result<Admission>;
    fn run(&self, id: i64) -> Result<RunView>;
    fn runs(&self, workflow_id: &str, before: i64) -> Result<Vec<RunSummary>>;
    fn replay(&mut self, id: i64, now: i64) -> Result<Admission>;
    fn cancel(&mut self, id: i64, now: i64) -> Result<RunView>;
    fn stats(&self) -> Result<EngineStats>;
    fn claim(&mut self, worker: &str, now: i64) -> Result<Option<Claim>>;
    fn heartbeat(&mut self, claim: &Claim, now: i64) -> Result<i64>;
    fn finish(&mut self, claim: &Claim, output: &Payload, now: i64) -> Result<()>;
    fn finish_with_clock(
        &mut self,
        claim: &Claim,
        output: &Payload,
        clock: &dyn Fn() -> i64,
    ) -> Result<()> {
        self.finish(claim, output, clock())
    }
    fn fail(&mut self, claim: &Claim, cause: Failure, now: i64) -> Result<()>;
}

pub trait ExecutionEvents {
    fn events(&self, run_id: i64, after: i64, limit: u32) -> Result<Vec<Event>>;
}

pub trait NodeExecutor {
    fn execute(&self, node: &Node, input: Payload) -> std::result::Result<Payload, Failure>;
}

#[derive(Debug, Clone, Copy)]
pub enum Failure {
    Transient,
    /// A model provider refused a call for now and said how many seconds to
    /// wait. Retried as a transient failure is, and not before that time.
    Throttled(u32),
    InvalidOutput,
    /// A model call was refused because the run is at one of its ceilings.
    LimitExceeded(crate::run_limits::LimitKind),
    /// An explicit stop or incomplete agent tool loop; never retried automatically.
    Stopped,
}

impl Failure {
    pub fn code(self) -> &'static str {
        match self {
            Self::Transient | Self::Throttled(_) => "transient",
            Self::InvalidOutput => "invalid_output",
            Self::LimitExceeded(kind) => kind.code(),
            Self::Stopped => "stopped",
        }
    }

    pub fn retryable(self) -> bool {
        matches!(self, Self::Transient | Self::Throttled(_))
    }
}
