//! How much of its thread's stack the evaluator has in use, for the
//! limit on nested function calls (`Query::enter` in [`crate::eval`]).
//!
//! Every nested call takes stack, and a stack that overflows aborts the
//! whole process. How much one level takes depends on what the function
//! does between being called and calling again: 2.5 to 22 KB in a release
//! build and 14 to 150 KB in a debug build, for the twenty kinds of
//! recursion in `tests/nested_call_limit.rs`. A count of levels therefore
//! protects a stack only if it is set for the costliest kind, and then
//! stops the others long before they need to stop. So a thread that knows
//! its stack says so once ([`set_thread_stack`]), and the evaluator
//! measures: an address in the current stack frame, taken from the
//! highest such address seen on the thread, is the stack in use. Nothing
//! is read through the address, so this needs no `unsafe`.
//!
//! The statement belongs to the thread and not to the run or its
//! [`DynamicContext`](crate::DynamicContext): a context is a value that
//! can be used on any thread, while the stack is a property of the one
//! thread that evaluates. A run started inside another, as a stylesheet
//! under `fn:transform` is, is then measured from the same place and
//! does not get the whole stack again.

use std::cell::Cell;

/// The part of a thread's stack that nested function calls leave free:
/// room for what one function body puts on the stack before it calls
/// again or ends. A body nested as deeply as the parser accepts (395
/// `try` expressions, one in another) takes 1.7 MiB in a release build.
/// In a debug build it can take 12 MiB, which no reserve that leaves a
/// 16 MiB stack usable covers: there the reserve is for bodies of
/// ordinary depth.
pub(crate) const RESERVE: usize = if cfg!(debug_assertions) {
    4 << 20
} else {
    2 << 20
};

/// What a thread has said about its stack.
#[derive(Clone, Copy)]
struct Stack {
    /// Its size in bytes.
    size: usize,
    /// The highest address the stack has been seen at, which is where it
    /// begins as far as the evaluator knows: a stack grows towards lower
    /// addresses on every platform Rust has.
    top: usize,
}

thread_local! {
    static STACK: Cell<Option<Stack>> = const { Cell::new(None) };
}

/// Tells the evaluator that the calling thread has a stack of `bytes`
/// bytes. From then on, queries evaluated on this thread may nest their
/// function calls as deeply as that stack allows: at each call the
/// evaluator measures how much of the stack is in use and stops the query
/// with `urdr:LIMT0002` when the calls have left less than a reserve free
/// (2 MiB in a release build; half the stack if it has less than twice
/// that). The count of 200 levels no longer applies on this thread;
/// [`DynamicContext::max_call_depth`](crate::DynamicContext::max_call_depth),
/// where a host sets it, still does.
///
/// Call it where the thread starts, with the size the thread was given
/// (`std::thread::Builder::stack_size`, or a runtime's setting for the
/// threads it starts). The stack is taken to begin where this is called;
/// what was on it before comes out of the reserve. Said again on the same
/// thread, the size is replaced and the stack still begins at the highest
/// place the thread was seen. A size larger than
/// the thread really has takes the protection away, so a thread whose
/// stack is not known says nothing and keeps the count. So does
/// WebAssembly: a module can measure the part of its stack that lies in
/// its own memory, but not the engine's call stack beside it.
pub fn set_thread_stack(bytes: usize) {
    STACK.with(|stack| {
        let here = address();
        let top = stack.get().map_or(here, |known| known.top.max(here));
        stack.set(Some(Stack { size: bytes, top }));
    });
}

/// Whether nested calls have used up their part of this thread's stack;
/// `None` on a thread that has not said how much stack it has.
pub(crate) fn spent() -> Option<bool> {
    STACK.with(|stack| {
        let mut known = stack.get()?;
        let here = address();
        // Seen above where the thread spoke, or where a run was last
        // pulled from: the stack begins at least there.
        if here > known.top {
            known.top = here;
            stack.set(Some(known));
        }
        Some(known.top - here > room(known.size))
    })
}

/// What a thread that goes on with another thread's work is told about
/// that thread's stack, so that the calls it nests stop where the other
/// thread's would have stopped ([`go_on`]).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Used {
    /// The size the other thread said its stack has.
    size: usize,
    /// How much of it was in use where the work was handed on.
    used: usize,
}

/// How much of this thread's stack is in use, for a thread that goes on
/// with its work ([`go_on`]); `None` on a thread that has not said how
/// much stack it has.
pub(crate) fn used() -> Option<Used> {
    STACK.with(|stack| {
        let known = stack.get()?;
        Some(Used {
            size: known.size,
            used: known.top.saturating_sub(address()),
        })
    })
}

/// The stack a thread needs that goes on with work handed on with
/// `used`: the size the other thread has, so that whatever that thread
/// could still nest fits. A thread that said nothing counts its calls,
/// and the thread that goes on is given room for the count.
pub(crate) fn size_to_go_on(used: Option<Used>) -> usize {
    /// Room for 200 levels of the costliest kind of call in a debug
    /// build, as far as `tests/nested_call_limit.rs` knows them.
    const COUNTED: usize = 64 << 20;
    used.map_or(COUNTED, |used| used.size)
}

/// Says, on a thread that goes on with another thread's work, that the
/// calls nested there count as if they were nested here: the stack is
/// taken to have the other thread's size and to be in use as far as it
/// was there. Without `used` the thread says nothing, as the other one
/// did, and the count of levels goes on instead (`Query::enter`): what
/// it said when it went on with earlier work no longer holds.
pub(crate) fn go_on(used: Option<Used>) {
    STACK.with(|stack| {
        stack.set(used.map(|used| Stack {
            size: used.size,
            top: address().saturating_add(used.used),
        }));
    });
}

/// How much of a stack of `size` bytes nested calls may use: all but the
/// reserve, and of a stack too small for that, half.
fn room(size: usize) -> usize {
    size - RESERVE.min(size / 2)
}

/// An address in the caller's stack frame.
#[inline(always)]
fn address() -> usize {
    let here = 0u8;
    std::ptr::from_ref(std::hint::black_box(&here)).addr()
}
