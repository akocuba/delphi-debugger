//! A window with a button, for trying how clicking works while the program
//! stands at a breakpoint. Every click runs the procedure once.
#![windows_subsystem = "windows"]

use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicI32, Ordering};

use sample_program::compute;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{COLOR_WINDOW, HBRUSH};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DispatchMessageW, GetDlgItem, GetMessageW, MSG,
    PostQuitMessage, RegisterClassW, SetWindowTextW, TranslateMessage, WM_COMMAND, WM_DESTROY,
    WNDCLASSW, WS_CHILD, WS_OVERLAPPEDWINDOW, WS_TABSTOP, WS_VISIBLE,
};

const BUTTON: i32 = 1;
const LABEL: i32 = 2;

static CLICKS: AtomicI32 = AtomicI32::new(0);

fn main() {
    let class = to_wide("DelphiDebuggerSample");
    // SAFETY: a null name means this program.
    let instance = unsafe { GetModuleHandleW(null()) };
    let window_class = WNDCLASSW {
        lpfnWndProc: Some(handle_message),
        hInstance: instance,
        hbrBackground: (COLOR_WINDOW + 1) as usize as HBRUSH,
        lpszClassName: class.as_ptr(),
        ..Default::default()
    };
    // SAFETY: the class and its name live during the call, which copies them.
    unsafe { RegisterClassW(&window_class) };
    let place = [CW_USEDEFAULT, CW_USEDEFAULT, 360, 160];
    let frame = WS_OVERLAPPEDWINDOW | WS_VISIBLE;
    let window = create(
        &class,
        "Program testowy debuggera",
        frame,
        place,
        null_mut(),
        0,
    );
    let button = to_wide("BUTTON");
    let style = WS_CHILD | WS_VISIBLE | WS_TABSTOP;
    create(&button, "Policz", style, [20, 20, 120, 30], window, BUTTON);
    let label = to_wide("STATIC");
    create(
        &label,
        "Kliknięcia: 0",
        WS_CHILD | WS_VISIBLE,
        [20, 70, 300, 24],
        window,
        LABEL,
    );

    let mut message = MSG::default();
    // SAFETY: `message` is a valid place for the result.
    while unsafe { GetMessageW(&mut message, null_mut(), 0, 0) } > 0 {
        // SAFETY: the message comes from Windows.
        unsafe {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

fn create(
    class: &[u16],
    title: &str,
    style: u32,
    [x, y, width, height]: [i32; 4],
    parent: HWND,
    id: i32,
) -> HWND {
    let title = to_wide(title);
    // SAFETY: both texts end with zero and live during the call.
    unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            title.as_ptr(),
            style,
            x,
            y,
            width,
            height,
            parent,
            id as usize as _,
            GetModuleHandleW(null()),
            null(),
        )
    }
}

extern "system" fn handle_message(
    window: HWND,
    message: u32,
    wide: WPARAM,
    long: LPARAM,
) -> LRESULT {
    match message {
        WM_COMMAND if wide as i32 & 0xffff == BUTTON => {
            let clicks = CLICKS.fetch_add(1, Ordering::Relaxed) + 1;
            let text = to_wide(&format!("Kliknięcia: {clicks}, wynik: {}", compute(clicks)));
            // SAFETY: the window belongs to this program, the text ends with
            // zero.
            unsafe { SetWindowTextW(GetDlgItem(window, LABEL), text.as_ptr()) };
            0
        }
        WM_DESTROY => {
            // SAFETY: no pointers are passed.
            unsafe { PostQuitMessage(0) };
            0
        }
        // SAFETY: passes on exactly what Windows gave.
        _ => unsafe { DefWindowProcW(window, message, wide, long) },
    }
}

fn to_wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}
