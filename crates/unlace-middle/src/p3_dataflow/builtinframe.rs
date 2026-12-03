//! (unlace `repstring`) The frame buffers a copy or fill builtin writes or reads.
//!
//! `repstring` replaces an x86 `rep movs`/`rep stos` loop over a frame buffer
//! with a `builtin_memcpy`/`builtin_memset` placed after heritage. The loop's
//! element STORE (and, for a copy, its LOAD) was a heritage guard, which gave
//! the variable layout an open range over the whole buffer
//! (`MapState::addGuard`). The builtin is no guarded access, so `repstring`
//! records its frame buffers here and `gatherOpen` adds their ranges in the
//! guards' place.

use crate::context::OpId;

/// One frame buffer of a builtin: the CALLOTHER, the buffer's stack offset, and
/// the element width and count of the loop it replaced.
#[derive(Clone, Copy, Debug)]
pub struct FrameExtent {
    pub call: OpId,
    pub start: u64,
    pub width: i32,
    pub count: u64,
}

/// The [`FrameExtent`]s of a function's builtins.
#[derive(Default)]
pub struct FrameExtents(pub Vec<FrameExtent>);
crate::unlace_func_state!(FrameExtents, keep_across_clear: false);
