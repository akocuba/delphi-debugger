//! Procedures that look as if Delphi compiled them: arguments in registers,
//! frames, variables below the frame address and an object with a Delphi class
//! table. A library procedure without a frame stands between the two others.
//! `Fail` raises an exception the way Delphi does.

use std::arch::{asm, global_asm};
use std::io::Write;
use std::sync::atomic::{AtomicU32, Ordering};

use windows_sys::Win32::System::Diagnostics::Debug::RaiseException;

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
    ".long _sample_raise - _sample_compute",
    ".long _sample_fail - _sample_compute",
    ".long 41f - _sample_fail",
    ".long 42f - _sample_fail",
    ".long 43f - _sample_fail",
    ".long _sample_descend - _sample_compute",
    ".long 51f - _sample_descend",
    ".long 52f - _sample_descend",
    ".long 53f - _sample_descend",
    ".long 54f - _sample_descend",
    ".long _sample_rest - _sample_compute",
    ".long 61f - _sample_rest",
    ".long 62f - _sample_rest",
    ".long 63f - _sample_rest",
    ".long _sample_spin - _sample_compute",
    ".long 71f - _sample_spin",
    ".long 72f - _sample_spin",
    ".long 73f - _sample_spin",
    ".long 74f - _sample_spin",
    ".long _sample_outer - _sample_compute",
    ".long 81f - _sample_outer",
    ".long 82f - _sample_outer",
    ".long 83f - _sample_outer",
    ".long 84f - _sample_outer",
    ".long _sample_older - _sample_compute",
    ".long 86f - _sample_older",
    ".long 87f - _sample_older",
    ".long 88f - _sample_older",
    ".long _sample_keep - _sample_compute",
    ".long 91f - _sample_keep",
    ".long 92f - _sample_keep",
    ".long 93f - _sample_keep",
    ".long _sample_smash - _sample_compute",
    ".long 96f - _sample_smash",
    ".long 97f - _sample_smash",
    ".long 98f - _sample_smash",
    ".long 99f - _sample_smash",
    ".globl _sample_compute",
    "_sample_compute:", // line 10: begin
    "push ebp",
    ".byte 0x8b, 0xec", // mov ebp, esp, as Delphi writes it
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
    "push ebp",
    "push 0", // a local record
    "push 0",
    // The register for frames may hold anything here.
    "mov ecx, [_sample_register]",
    "cmp ecx, 0",
    "je 3f",
    "xor ebp, ebp",
    "cmp ecx, 1",
    "je 3f",
    "mov ebp, 5",
    "cmp ecx, 2",
    "je 3f",
    "mov ebp, esp",
    "3:",
    "call _sample_compute",
    "add esp, 8",
    "pop ebp",
    "pop ebx",
    "ret",
    ".globl _sample_total",
    "_sample_total:", // line 30: begin
    "push ebp",
    ".byte 0x8b, 0xec", // mov ebp, esp
    "push edx",
    "31:", // Apply(Amount)
    "call _sample_apply",
    "32:", // end
    "mov esp, ebp",
    "pop ebp",
    "ret",
    "33:",
    // The helper behind `raise`. It passes on the registers of its caller.
    "_sample_raise:",
    "pop edx",
    "push esp",
    "push ebp",
    "push edi",
    "push esi",
    "push ebx",
    "push eax",
    "push edx",
    "push esp",
    "call _sample_report",
    "pop ecx",
    "mov edx, [esp]",
    "add esp, 28",
    "push edx",
    "ret",
    ".globl _sample_fail",
    "_sample_fail:", // line 40: begin
    "push ebp",
    ".byte 0x8b, 0xec", // mov ebp, esp
    "push edx",
    "41:", // raise ESampleError.Create(...)
    "mov eax, offset _sample_error",
    "call _sample_raise",
    "42:", // end
    "mov esp, ebp",
    "pop ebp",
    "ret",
    "43:",
    ".globl _sample_descend",
    "_sample_descend:", // line 50: begin
    "push ebp",
    ".byte 0x8b, 0xec", // mov ebp, esp
    "push edx",
    "51:", // if Depth > 0 then Descend(Depth - 1)
    "mov edx, [ebp-4]",
    "test edx, edx",
    "jz 52f",
    "dec edx",
    "call _sample_descend",
    "52:", // Inc(Level)
    "lock inc dword ptr [_sample_level]",
    "53:", // end
    "mov esp, ebp",
    "pop ebp",
    "ret",
    "54:",
    ".globl _sample_rest",
    "_sample_rest:", // line 60: begin
    "push ebp",
    ".byte 0x8b, 0xec", // mov ebp, esp
    "push edx",
    "61:", // if Window.ShowModal = mrNo then
    "call _sample_wait",
    "jmp 4f",
    "62:", // Inc(Level), and the end without a line of its own
    "lock inc dword ptr [_sample_level]",
    "4:",
    "mov esp, ebp",
    "pop ebp",
    "ret",
    "63:",
    ".globl _sample_spin",
    "_sample_spin:", // line 70: begin
    "push ebp",
    ".byte 0x8b, 0xec", // mov ebp, esp
    "push edx",
    "push eax",
    "71:", // while not Ready and (Rounds > 0) do Dec(Rounds); Spin(Depth - 1)
    "mov ecx, [ebp-8]",
    "2:",
    "cmp dword ptr [_sample_ready], 0",
    "jne 3f",
    "dec ecx",
    "jnz 2b",
    "3:",
    "mov edx, [ebp-4]",
    "test edx, edx",
    "jz 72f",
    "dec edx",
    "mov eax, [ebp-8]",
    "call _sample_spin",
    "72:", // Inc(Level)
    "lock inc dword ptr [_sample_level]",
    "73:", // end
    "mov esp, ebp",
    "pop ebp",
    "ret",
    "74:",
    ".globl _sample_outer",
    "_sample_outer:", // line 80: begin
    "push ebp",
    ".byte 0x8b, 0xec", // mov ebp, esp
    "push 44",
    "81:", // Older
    "call _sample_older",
    "82:", // Keep(33)
    "mov edx, 33",
    "call _sample_keep",
    "83:", // end
    "mov esp, ebp",
    "pop ebp",
    "ret",
    "84:",
    "_sample_older:", // line 85: begin
    "push ebp",
    ".byte 0x8b, 0xec", // mov ebp, esp
    "add esp, -16",
    "86:", // Keep(77)
    "mov edx, 77",
    "call _sample_keep",
    "87:", // end
    "mov esp, ebp",
    "pop ebp",
    "ret",
    "88:",
    "_sample_keep:", // line 90: begin
    "push ebp",
    ".byte 0x8b, 0xec", // mov ebp, esp
    "push edx",
    "add esp, -64", // an array that nothing has filled yet
    "91:",          // if Item <> 77 then Smash
    "cmp dword ptr [ebp-4], 77",
    "je 92f",
    "call _sample_smash",
    "92:", // end
    "mov esp, ebp",
    "pop ebp",
    "ret",
    "93:",
    "_sample_smash:", // line 95: begin
    "push ebp",
    ".byte 0x8b, 0xec", // mov ebp, esp
    "push dword ptr [ebp]",
    "96:", // Items[High(Items) + 1] := 5
    "mov dword ptr [ebp], 5",
    "97:", // Inc(Level)
    "lock inc dword ptr [_sample_level]",
    "98:", // end, repaired so that the program can go on
    "mov ecx, [ebp-4]",
    "mov [ebp], ecx",
    "mov esp, ebp",
    "pop ebp",
    "ret",
    "99:",
    ".data",
    ".long _sample_class", // a Delphi class table points to itself
    ".zero 28",
    ".long _sample_class_name",
    ".long 20", // the size of an object with the hidden field at its end
    ".long _sample_class_parent",
    ".zero 44",
    "_sample_class:",
    ".long 0",
    "_sample_class_parent:",
    ".long _sample_known_class",
    ".long _sample_known_class", // the only class with fields in the debug information
    ".zero 12",
    ".long _sample_known_description",
    ".zero 12",
    ".long _sample_known_name",
    ".long 20",
    ".zero 48",
    "_sample_known_class:",
    ".long 0",
    "_sample_known_description:",
    ".byte 7",
    "_sample_known_name:",
    ".byte 7",
    ".ascii \"TSample\"",
    ".zero 10",
    ".byte 6",
    ".ascii \"Sample\"",
    ".balign 4",
    ".globl _sample_object",
    "_sample_object:",
    ".long _sample_class",
    ".long 21",
    ".quad 85000", // 8.5 as Currency
    ".long 0",
    "_sample_class_name:",
    ".byte 14",
    ".ascii \"TDerivedSample\"",
    ".balign 4",
    ".long _sample_error_class",
    ".zero 28",
    ".long _sample_error_name",
    ".zero 4",
    ".long _sample_error_parent", // leads to the parent in one more step
    ".zero 44",
    "_sample_error_class:",
    ".long 0",
    "_sample_error_parent:",
    ".long _sample_base_class",
    ".long _sample_base_class",
    ".zero 28",
    ".long _sample_base_name",
    ".zero 52",
    "_sample_base_class:",
    ".long 0",
    "_sample_error:",
    ".long _sample_error_class",
    ".long _sample_error_text",
    "_sample_error_name:",
    ".byte 12",
    ".ascii \"ESampleError\"",
    "_sample_base_name:",
    ".byte 9",
    ".ascii \"Exception\"",
    ".balign 4",
    ".long 9",
    "_sample_error_text:",
    ".short 'W', 'r', 'o', 'n', 'g', ' ', 's', 'u', 'm', 0",
    ".balign 8",
    "_sample_product:",
    ".double 1.5",
    "_sample_level:",
    ".long 0",
    "_sample_ready:",
    ".long 0",
    "_sample_register:",
    ".long 0",
    ".text",
);

unsafe extern "C" {
    static sample_object: u32;
    /// Not a C function, see [`compute`].
    fn sample_total();
    fn sample_fail();
    fn sample_descend();
    fn sample_rest();
    fn sample_spin();
    fn sample_outer();
    static sample_ready: AtomicU32;
    static sample_register: AtomicU32;
}

/// The code and the number of arguments that Delphi uses.
pub const DELPHI_EXCEPTION: u32 = 0x0eed_fade;
const ARGUMENTS: u32 = 7;

#[unsafe(no_mangle)]
extern "C" fn sample_report(arguments: *const usize) {
    // SAFETY: the helper has just put that many arguments there.
    unsafe { RaiseException(DELPHI_EXCEPTION, 0, ARGUMENTS, arguments) };
}

/// Stands in Windows until somebody answers, like a modal window. Says so
/// first, for tests that need the thread to be here.
#[unsafe(no_mangle)]
extern "C" fn sample_wait() {
    // Most tests do not listen.
    let _ = writeln!(std::io::stdout(), "waiting");
    let _ = std::io::stdin().read_line(&mut String::new());
}

/// Calls itself `depth` times.
pub fn descend(depth: i32) {
    // SAFETY: as in [`compute`].
    unsafe {
        asm!(
            "call {procedure}",
            procedure = sym sample_descend,
            inlateout("edx") depth => _,
            clobber_abi("C"),
        );
    }
}

/// Reads one line of the input in the middle of a procedure.
pub fn rest() {
    // SAFETY: as in [`compute`].
    unsafe {
        asm!(
            "call {procedure}",
            procedure = sym sample_rest,
            inlateout("edx") 0 => _,
            clobber_abi("C"),
        );
    }
}

/// Goes round in one line until the rounds are over or somebody calls
/// [`make_ready`], and then calls itself `depth` times. No rounds mean very many.
pub fn spin(depth: i32, rounds: u32) {
    // SAFETY: as in [`compute`].
    unsafe {
        asm!(
            "call {procedure}",
            procedure = sym sample_spin,
            inlateout("edx") depth => _,
            inlateout("eax") rounds => _,
            clobber_abi("C"),
        );
    }
}

/// Calls a procedure twice. The second time the frame of the first call is still
/// on the stack, and the register that was kept for the procedure is overwritten.
pub fn overwrite() {
    // SAFETY: as in [`compute`]. The register is repaired before it is used.
    unsafe {
        asm!(
            "call {procedure}",
            procedure = sym sample_outer,
            clobber_abi("C"),
        );
    }
}

/// Decides what the library procedure without a frame keeps in the register for
/// frames: 0 leaves it alone, 1 is zero, 2 a small number and 3 the address of
/// zeros on the stack.
pub fn use_register(what: u32) {
    // SAFETY: as in [`make_ready`].
    unsafe { &sample_register }.store(what, Ordering::SeqCst);
}

pub fn make_ready(is_ready: bool) {
    // SAFETY: the variable has the size of the type and lives as long as the
    // program.
    unsafe { &sample_ready }.store(u32::from(is_ready), Ordering::SeqCst);
}

/// Raises an exception. Returns when somebody has handled it.
pub fn fail(reason: i32) {
    // SAFETY: as in [`compute`].
    unsafe {
        asm!(
            "call {procedure}",
            procedure = sym sample_fail,
            inlateout("edx") reason => _,
            clobber_abi("C"),
        );
    }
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
