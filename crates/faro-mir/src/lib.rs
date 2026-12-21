pub mod builtins;
pub mod interp;
pub mod ir;
pub mod lower;
pub mod runtime;
pub mod value;

pub use interp::{Interpreter, RuntimeConfig, TestCaseResult, TestSuiteReport};
pub use ir::{
    BasicBlock, BlockId, ContractKind, LocalId, MatchTestKind, MirArg, MirCallee,
    MirComptimeSizeAssert, MirConst, MirConstInit, MirContractClause, MirExternFn, MirFn, MirFnId,
    MirLocal, MirOldCapture, MirParam, MirProgram, MirStaticDef, MirStaticInit, MirStmt,
    MirStructDef, Operand, Place, Projection, Rvalue, Terminator,
};
pub use lower::lower_workspace;
pub use runtime::{MmioBus, MmioEvent, RuntimeState, TaskScheduler, UiRuntime};
pub use value::{
    ContractMode, EvalOutcome, PlaceRef, RuntimeProj, StoreSlot, Trap, TrapKind, Value, ViewNode,
};
