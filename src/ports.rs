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
    // The fixed-time methods are for callers that already control the clock.
    // Live lease operations must use the clock-aware methods.
    fn heartbeat(&mut self, claim: &Claim, now: i64) -> Result<i64> {
        self.heartbeat_with_clock(claim, &|| now)
    }
    fn finish(&mut self, claim: &Claim, output: &Payload, now: i64) -> Result<()> {
        self.finish_with_clock(claim, output, &|| now)
    }
    fn fail(&mut self, claim: &Claim, cause: Failure, now: i64) -> Result<()> {
        self.fail_with_clock(claim, cause, &|| now)
    }

    // Implementations must acquire the write lock before reading the clock
    // authority and validating the holder, epoch and expiry. Rejected lease
    // mutations must leave the state, output and events untouched.
    fn heartbeat_with_clock(&mut self, claim: &Claim, clock: &dyn Fn() -> i64) -> Result<i64>;
    fn finish_with_clock(
        &mut self,
        claim: &Claim,
        output: &Payload,
        clock: &dyn Fn() -> i64,
    ) -> Result<()>;
    fn fail_with_clock(
        &mut self,
        claim: &Claim,
        cause: Failure,
        clock: &dyn Fn() -> i64,
    ) -> Result<()>;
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
    InvalidOutput,
    Expression(crate::workflow_expressions::ExpressionFailure),
}

impl Failure {
    pub fn code(self) -> &'static str {
        match self {
            Self::Transient => "transient",
            Self::InvalidOutput => "invalid_output",
            Self::Expression(error) => error.code(),
        }
    }

    pub fn retryable(self) -> bool {
        matches!(self, Self::Transient)
    }
}
