//! A reserved range of virtual memory with one 8 KiB slot per page ID
//! (the vmcache idea): page `n` always lives at `base + n * PAGE_SIZE`, so
//! finding a cached page needs no lookup table.
//!
//! Reserving address space costs no memory. Physical memory is used only
//! for slots that are touched, and [`Region::release`] hands a slot's memory
//! back to the operating system when its page is evicted.
//!
//! Together with the two slot accessors in `manager.rs`, this is the only
//! `unsafe` code in the crate.

use std::io;

use urdr_storage_api::PAGE_SIZE;

/// A reserved region of `pages * PAGE_SIZE` bytes.
#[derive(Debug)]
pub struct Region {
    base: *mut u8,
    pages: u64,
}

impl Region {
    /// Reserves address space for `pages` pages.
    pub fn reserve(pages: u64) -> io::Result<Self> {
        let len = pages
            .checked_mul(PAGE_SIZE as u64)
            .and_then(|l| usize::try_from(l).ok())
            .filter(|&l| l > 0)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "region size"))?;
        let base = sys::reserve(len)?;
        Ok(Self { base, pages })
    }

    /// Number of page slots.
    pub fn pages(&self) -> u64 {
        self.pages
    }

    /// Makes slot `page` usable. Must be called before the slot is first
    /// written after [`reserve`](Self::reserve) or [`release`](Self::release).
    pub fn commit(&self, page: u64) -> io::Result<()> {
        self.check(page)?;
        sys::commit(self.slot_ptr(page), PAGE_SIZE)
    }

    /// Returns slot `page`'s physical memory to the operating system. The
    /// slot's contents are lost.
    pub fn release(&self, page: u64) -> io::Result<()> {
        self.check(page)?;
        sys::release(self.slot_ptr(page), PAGE_SIZE)
    }

    fn check(&self, page: u64) -> io::Result<()> {
        if page < self.pages {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "page slot out of range",
            ))
        }
    }

    /// The start of slot `page`. The caller checks `page < pages()`; an
    /// out-of-range slot is a bug in the buffer manager and panics.
    pub fn slot_ptr(&self, page: u64) -> *mut u8 {
        assert!(page < self.pages, "page slot out of range");
        // SAFETY: `page < self.pages`, so the offset stays inside the
        // reserved allocation of `pages * PAGE_SIZE` bytes, whose size was
        // checked to fit in `usize` (and so in `isize` on every supported
        // platform, as the OS never maps more than `isize::MAX` bytes).
        unsafe { self.base.add(page as usize * PAGE_SIZE) }
    }
}

impl Drop for Region {
    fn drop(&mut self) {
        let len = self.pages as usize * PAGE_SIZE;
        sys::unreserve(self.base, len);
    }
}

#[cfg(unix)]
mod sys {
    use std::io;

    pub fn reserve(len: usize) -> io::Result<*mut u8> {
        // SAFETY: an anonymous private mapping with a null hint touches no
        // existing memory; the result is checked for MAP_FAILED below.
        let p = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_NORESERVE,
                -1,
                0,
            )
        };
        if p == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        Ok(p.cast())
    }

    pub fn commit(_ptr: *mut u8, _len: usize) -> io::Result<()> {
        // Anonymous mappings are backed on first touch.
        Ok(())
    }

    pub fn release(ptr: *mut u8, len: usize) -> io::Result<()> {
        // SAFETY: `ptr..ptr + len` is one page slot inside our own mapping
        // (checked by the caller); MADV_DONTNEED only drops its contents,
        // which no reference outlives because the slot's page is evicted.
        let rc = unsafe { libc::madvise(ptr.cast(), len, libc::MADV_DONTNEED) };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn unreserve(ptr: *mut u8, len: usize) {
        // SAFETY: `ptr` and `len` are exactly what `reserve` mapped, and the
        // region is being dropped, so no slot pointer is used afterwards.
        unsafe {
            libc::munmap(ptr.cast(), len);
        }
    }
}

#[cfg(windows)]
mod sys {
    use std::io;

    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_DECOMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_NOACCESS, PAGE_READWRITE,
        VirtualAlloc, VirtualFree,
    };

    pub fn reserve(len: usize) -> io::Result<*mut u8> {
        // SAFETY: reserving fresh address space with a null hint touches no
        // existing memory; the result is checked for null below.
        let p = unsafe { VirtualAlloc(std::ptr::null(), len, MEM_RESERVE, PAGE_NOACCESS) };
        if p.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(p.cast())
    }

    pub fn commit(ptr: *mut u8, len: usize) -> io::Result<()> {
        // SAFETY: `ptr..ptr + len` is one page slot inside our reservation;
        // committing it makes it readable and writable.
        let p = unsafe { VirtualAlloc(ptr.cast(), len, MEM_COMMIT, PAGE_READWRITE) };
        if p.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn release(ptr: *mut u8, len: usize) -> io::Result<()> {
        // SAFETY: `ptr..ptr + len` is one committed page slot inside our
        // reservation, and its page is evicted, so nothing reads it.
        let ok = unsafe { VirtualFree(ptr.cast(), len, MEM_DECOMMIT) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn unreserve(ptr: *mut u8, _len: usize) {
        // SAFETY: `ptr` is the base address `reserve` returned, and the
        // region is being dropped, so no slot pointer is used afterwards.
        unsafe {
            VirtualFree(ptr.cast(), 0, MEM_RELEASE);
        }
    }
}

// PROTOTYPE ONLY (wasm feasibility spike, not for merge).
#[cfg(not(any(unix, windows)))]
mod sys {
    use std::io;
    fn no() -> io::Error {
        io::Error::new(io::ErrorKind::Unsupported, "no virtual memory API on this target")
    }
    pub fn reserve(_len: usize) -> io::Result<*mut u8> { Err(no()) }
    pub fn commit(_p: *mut u8, _len: usize) -> io::Result<()> { Err(no()) }
    pub fn release(_p: *mut u8, _len: usize) -> io::Result<()> { Err(no()) }
    pub fn unreserve(_p: *mut u8, _len: usize) {}
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

    use super::*;

    #[test]
    fn slots_are_writable_and_release_drops_contents() {
        // A large reservation costs only address space.
        let r = Region::reserve(1 << 20).unwrap();
        for page in [0, 1, 12_345, (1 << 20) - 1] {
            r.commit(page).unwrap();
            let p = r.slot_ptr(page);
            // SAFETY: the slot was just committed and nothing else uses it.
            let slot = unsafe { std::slice::from_raw_parts_mut(p, PAGE_SIZE) };
            slot.fill(0xab);
            assert!(slot.iter().all(|&b| b == 0xab));
            r.release(page).unwrap();
            r.commit(page).unwrap();
            // SAFETY: as above; released memory reads as zeros or as its old
            // contents, both valid `u8`s, and is overwritten on next use.
            let slot = unsafe { std::slice::from_raw_parts_mut(p, PAGE_SIZE) };
            slot.fill(1);
        }
        assert_eq!(r.slot_ptr(1) as usize - r.slot_ptr(0) as usize, PAGE_SIZE);
        assert_eq!(r.slot_ptr(0) as usize % 4096, 0);
    }

    #[test]
    #[should_panic(expected = "out of range")]
    fn out_of_range_slot_panics() {
        let r = Region::reserve(4).unwrap();
        let _ = r.slot_ptr(4);
    }
}
