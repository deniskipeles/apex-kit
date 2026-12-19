//! ApexQuery v2: typed AST plus a SQLite compiler.

pub mod ast;
pub mod compiler;

pub use ast::{
    AggExpr, CaseBranch, CaseSpec, CastSpec, CteDefinition, Directive, ExistsSpec, ExpandRelation,
    ExpandSpec, ExprNode, FnSpec, GroupByKey, OrderBySpec, QueryExecMode, RawSpec, RecursiveCte,
    RecursiveStepQuery, ScalarSpec, SelectSpec, SetOpSpec, SourceRef, StepJoin, V2Query,
    WindowFrame, WindowSpec, is_v2_query,
};
pub use compiler::{CompiledQuery, FieldCtx, MAX_PAYLOAD_BYTES, MAX_ROWS, SqlSource, V2Compiler};
