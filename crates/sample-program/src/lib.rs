//! Procedures that look as if Delphi compiled them: arguments in registers,
//! frames, variables below the frame address and an object with a Delphi class
//! table. A library procedure without a frame stands between the two others.

use std::arch::{asm, global_asm};

// The table before the procedure tells the tests where its lines begin.
global_asm!(
    ".text",
    ".ascii \"DELPHI-DBG-TEST:\"",
    ".long 11f - _sample_compute",
    ".long 12f - _sample_compute",
    ".long 14f - _sample_compute",
    ".long 15f - _sample_compute",
    ".long _sample_product",
    ".long _sample_apply - _sample_compute",
    ".long _sample_total - _sample_compute",
    ".long 31f - _sample_total",
    ".long 32f - _sample_total",
    ".long 33f - _sample_total",
    ".globl _sample_compute",
    "_sample_compute:", // line 10: begin
    "push ebp",
    "mov ebp, esp",
    "add esp, -12",
    "mov [ebp-4], eax",
    "mov [ebp-8], edx",
    "11:", // Doubled := Count * 2
    "mov eax, [ebp-8]",
    "add eax, eax",
    "mov [ebp-12], eax",
    "12:", // Product := Product * 2
    "fld qword ptr [_sample_product]",
    "fadd st(0), st(0)",
    "fstp qword ptr [_sample_product]",
    "wait",
    "mov eax, [ebp-12]",
    "14:", // end
    "mov esp, ebp",
    "pop ebp",
    "ret",
    "15:",
    "_sample_apply:", // a library: no lines and no frame
    "push ebx",
    "call _sample_compute",
    "pop ebx",
    "ret",
    ".globl _sample_total",
    "_sample_total:", // line 30: begin
    "push ebp",
    "mov ebp, esp",
    "push edx",
    "31:", // Apply(Amount)
    "call _sample_apply",
    "32:", // end
    "mov esp, ebp",
    "pop ebp",
    "ret",
    "33:",
    ".data",
    ".long _sample_class", // a Delphi class table points to itself
    ".zero 28",
    ".long _sample_class_name",
    ".zero 52",
    "_sample_class:",
    ".long 0",
    ".globl _sample_object",
    "_sample_object:",
    ".long _sample_class",
    "_sample_class_name:",
    ".byte 14",
    ".ascii \"TDerivedSample\"",
    ".balign 8",
    "_sample_product:",
    ".double 1.5",
    ".text",
);

unsafe extern "C" {
    static sample_object: u32;
    /// Not a C function, see [`compute`].
    fn sample_total();
}

/// Returns the doubled count. `Total` calls a library, which calls `Compute`.
pub fn compute(count: i32) -> i32 {
    let doubled;
    // SAFETY: the procedures take their arguments in these registers, keep the
    // stack balanced and change nothing outside the listed registers except
    // their own variable.
    unsafe {
        asm!(
            "call {procedure}",
            procedure = sym sample_total,
            inlateout("eax") &raw const sample_object => doubled,
            in("edx") count,
            clobber_abi("C"),
        );
    }
    doubled
}
