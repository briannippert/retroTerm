//! macOS menu bar fix-ups.

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{msg_send_id, sel};
use objc2_app_kit::{NSApplication, NSView};
use objc2_foundation::MainThreadMarker;
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;

/// Make the app menu's Quit (Cmd+Q) act like the window's close button.
/// winit points it at `terminate:`, which ends the app without an event, so
/// the app could neither ask about running programs nor play the power-off.
///
/// Returns None if the menu isn't as expected; Quit then stays as it was.
pub fn quit_closes_window(window: &Window) -> Option<()> {
    let mtm = MainThreadMarker::new()?;
    let RawWindowHandle::AppKit(handle) = window.window_handle().ok()?.as_raw() else {
        return None;
    };
    // SAFETY: the handle holds a valid NSView while `window` is borrowed, and
    // this is the main thread.
    let view: Retained<NSView> = unsafe { Retained::retain(handle.ns_view.as_ptr().cast()) }?;
    let ns_window = view.window()?;
    // Asking the delegate directly, unlike `performClose:`, also works while
    // the window is minimized. winit's turns this into CloseRequested.
    // SAFETY: `delegate` takes nothing and returns an object or nil.
    let delegate: Option<Retained<AnyObject>> = unsafe { msg_send_id![&ns_window, delegate] };
    let delegate = delegate?;
    // SAFETY: plain getters and setters on the main thread. The item holds its
    // target weakly, and `windowShouldClose:` takes one object, like an action.
    unsafe {
        let app_menu = NSApplication::sharedApplication(mtm)
            .mainMenu()?
            .itemArray()
            .first()?
            .submenu()?;
        let items = app_menu.itemArray();
        let quit = items
            .iter()
            .find(|item| item.action() == Some(sel!(terminate:)))?;
        quit.setTarget(Some(&delegate));
        quit.setAction(Some(sel!(windowShouldClose:)));
    }
    Some(())
}
