//! IDA databases (`.idb`, `.i64`) read into plain values: the segments and their bytes,
//! functions with names, flags and the raw type strings of their prototypes, names,
//! comments, entry points and the database's own type library (TIL) section. [`Records`]
//! reads the same database as the rows of idb-rs's SQLite export: raw netnodes, function
//! chunks and register variables, imports, exports, items, string literals and xrefs.
//!
//! The container, ID0 B-tree, root record, ID1/IDAS/ID2 flags and NAM readers are ported
//! from idb-rs (https://github.com/Vector35/idb-rs, Apache-2.0), Copyright Rubens Brandao and
//! the idb-rs contributors; see NOTICE. Type strings are left undecoded here: unlace's TIL
//! decoder (`unlace_analysis::protos::til`) renders them as C.
//!
//! Every read is bounded by its section; malformed input is an [`Error`] or a skipped
//! item listed in [`Database::errors`] (or counted per table in [`Records::errors`]), never a
//! panic.

mod bytes;
mod database;
mod id0;
mod nam;
mod reader;
mod records;
mod registers;
mod root;
mod sections;
mod typestring;
mod userdata;

#[cfg(test)]
mod tests;

pub use database::{
    Comment, CommentKind, Database, EntryPoint, Function, Info, Load, LocalType, MemoryRun, Name,
    Perms, Segment, TypeInfo,
};
pub use records::{
    ChunkRow, CommentRow, ExportRow, FunctionRow, HeadRow, ImportRow, NameRow, NetnodeRow,
    RecordErrors, Records, RegVarRow, SegmentRow, StringRow, XrefRow,
};
pub use registers::{micro_register, register_name};
pub use typestring::{FrameMember, Sizes, UserCallType, Width, frame_members, usercall, width};
pub use userdata::{
    DataItem, Frame, HexRays, OperandForm, Patch, RegVar, UserCall, UserComment, UserNumber,
    UserVariable, VarLocation,
};

/// Why a database could not be read.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Format(String),
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
