//! The SPI flash driver's guard (SAFE-1, SAFE-2): which program and erase requests reach the chip. The firmware's
//! storage driver asks these before any command goes out; reads are never limited.

use core::ops::Range;

use ferrite_core::layout;

/// The chip's program page and erase sector (ferrite-store's `PAGE` and `SECTOR`).
pub const PAGE: u32 = 256;
pub const SECTOR: u32 = 4096;

/// A program inside the factory calibration sector while Console's `CALIB` door is open. It is still exactly one
/// page and wholly inside the 4 KB block; the door alone is not enough.
pub fn calibration_program_ok(addr: u32, len: u32) -> bool {
    calibration_program_ok_with(layout::calibration_open(), addr, len)
}

fn calibration_program_ok_with(open: bool, addr: u32, len: u32) -> bool {
    open && layout::in_calibration(addr, len) && len != 0 && len <= PAGE && addr / PAGE == (addr + len - 1) / PAGE
}

/// A 4 KB erase of the factory calibration sector while Console's `CALIB` door is open.
pub fn calibration_erase_ok(addr: u32) -> bool {
    calibration_erase_ok_with(layout::calibration_open(), addr)
}

fn calibration_erase_ok_with(open: bool, addr: u32) -> bool {
    open && addr.is_multiple_of(SECTOR) && layout::in_calibration(addr, SECTOR)
}

/// Wholly inside one of the writable ranges (`ferrite_core::layout::WRITABLE`, or none in the bring-up build).
pub fn writable(ok: &[Range<u32>], addr: u32, len: u32) -> bool {
    addr.checked_add(len).is_some_and(|end| ok.iter().any(|r| r.start <= addr && end <= r.end))
}

/// A page program: not empty, writable, and inside one page (writable first: its sum can't overflow).
pub fn program_ok(ok: &[Range<u32>], addr: u32, len: u32) -> bool {
    len != 0 && len <= PAGE && writable(ok, addr, len) && addr / PAGE == (addr + len - 1) / PAGE
}

/// A 4 KB sector erase, the only erase there is: sector-aligned, and the whole sector writable (the check is on the
/// erase unit, never the range the caller meant).
pub fn erase_ok(ok: &[Range<u32>], addr: u32) -> bool {
    addr.is_multiple_of(SECTOR) && writable(ok, addr, SECTOR)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Orjux: the calibration door reaches the 4 KB block only, one page at a time, and never without the door.
    #[test]
    fn calibration_door_is_narrow() {
        let a = layout::CALIBRATION.start;
        assert!(calibration_program_ok_with(true, a, 64));
        assert!(!calibration_program_ok_with(false, a, 64), "shut");
        assert!(!calibration_program_ok_with(true, a - 1, 1), "before the block");
        assert!(!calibration_program_ok_with(true, a, 0));
        assert!(!calibration_program_ok_with(true, a, PAGE + 1));
        assert!(!calibration_program_ok_with(true, a + 0xF8, 16), "across a page");
        assert!(!calibration_program_ok_with(true, layout::CALIBRATION.end - 8, 16), "past the block");
        assert!(calibration_erase_ok_with(true, a));
        assert!(!calibration_erase_ok_with(false, a), "shut");
        assert!(!calibration_erase_ok_with(true, a + 0x800), "unaligned");
        assert!(!calibration_erase_ok_with(true, a - SECTOR), "outside");
    }
}
