//! One procedure that looks as if Delphi compiled it: arguments in registers, a
//! frame, variables below the frame address and an object with a Delphi class
//! table.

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
    fn sample_compute();
}

/// Returns the doubled count. A breakpoint inside sees four variables.
pub fn compute(count: i32) -> i32 {
    let doubled;
    // SAFETY: the procedure takes its arguments in these registers, keeps the
    // stack balanced and changes nothing outside the listed registers except
    // its own variable.
    unsafe {
        asm!(
            "call {procedure}",
            procedure = sym sample_compute,
            inlateout("eax") &raw const sample_object => doubled,
            in("edx") count,
            clobber_abi("C"),
        );
    }
    doubled
}
