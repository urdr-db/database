//! Owned, aligned I/O buffers.

use std::fmt;

/// Alignment and size granularity of every I/O: offsets and lengths must be
/// multiples of this, so the same code works with direct I/O everywhere.
pub const IO_ALIGN: usize = 4096;

#[derive(Clone, Copy)]
#[repr(C, align(4096))]
struct Block([u8; IO_ALIGN]);

const _: () = assert!(std::mem::size_of::<Block>() == IO_ALIGN);
const _: () = assert!(std::mem::align_of::<Block>() == IO_ALIGN);

/// An owned buffer whose address is aligned to [`IO_ALIGN`] and whose length
/// is a multiple of it.
///
/// I/O calls take the buffer by value and hand it back on completion, so the
/// kernel never writes into memory the caller has freed, even if the future
/// is dropped mid-operation.
pub struct IoBuf {
    blocks: Box<[Block]>,
}

impl IoBuf {
    /// A zeroed buffer of `blocks * IO_ALIGN` bytes.
    pub fn zeroed(blocks: usize) -> Self {
        Self {
            blocks: vec![Block([0; IO_ALIGN]); blocks].into_boxed_slice(),
        }
    }

    /// A zeroed buffer of at least `len` bytes, rounded up to [`IO_ALIGN`].
    pub fn with_len(len: usize) -> Self {
        Self::zeroed(len.div_ceil(IO_ALIGN))
    }

    /// Length in bytes.
    pub fn len(&self) -> usize {
        self.blocks.len() * IO_ALIGN
    }

    /// Whether the buffer has zero length.
    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }

    /// The buffer's bytes.
    pub fn as_slice(&self) -> &[u8] {
        let len = self.len();
        // SAFETY: `Block` is `repr(C)` around `[u8; IO_ALIGN]` with size
        // equal to `IO_ALIGN` (checked above), so a slice of `n` blocks is
        // `n * IO_ALIGN` contiguous, initialised bytes with no padding. The
        // returned slice borrows `self`, so the memory outlives it.
        unsafe { std::slice::from_raw_parts(self.blocks.as_ptr().cast::<u8>(), len) }
    }

    /// The buffer's bytes, mutably.
    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        let len = self.len();
        // SAFETY: as in `as_slice`; the exclusive borrow of `self` guarantees
        // no other reference to the bytes exists while this one lives, and
        // every byte pattern is a valid `Block`.
        unsafe { std::slice::from_raw_parts_mut(self.blocks.as_mut_ptr().cast::<u8>(), len) }
    }
}

impl Clone for IoBuf {
    fn clone(&self) -> Self {
        Self {
            blocks: self.blocks.clone(),
        }
    }
}

impl fmt::Debug for IoBuf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IoBuf").field("len", &self.len()).finish()
    }
}
