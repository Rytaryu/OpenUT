use std::sync::Arc;

use super::{DesktopCleanup, QuitOrigin, WindowVisibility, finish_native_desktop};
use eframe::UserEvent;
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::platform::run_on_demand::EventLoopExtRunOnDemand;
use winit::platform::windows::EventLoopBuilderExtWindows;
use winit::window::{Window, WindowId};

#[derive(Default)]
struct HiddenDesktop {
    windows: Vec<Arc<Window>>,
}

impl ApplicationHandler<UserEvent> for HiddenDesktop {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        for _ in 0..2 {
            self.windows.push(Arc::new(
                event_loop
                    .create_window(
                        Window::default_attributes()
                            .with_visible(false)
                            .with_active(false),
                    )
                    .expect("the Windows test desktop must create a native window"),
            ));
        }
        let native = &self.windows[0];
        let observed = super::Window::default();
        assert!(observed.native.set(Arc::clone(native)).is_ok());
        observed.state.borrow_mut().open();
        assert_eq!(
            observed.visibility(QuitOrigin::Tray),
            WindowVisibility::Hidden
        );
        native.set_visible(true);
        assert_eq!(
            observed.visibility(QuitOrigin::Tray),
            WindowVisibility::Visible
        );
        // Change native state without forwarding a resize or egui command to the shell.
        native.set_minimized(true);
        assert_eq!(
            observed.visibility(QuitOrigin::Tray),
            WindowVisibility::Minimized
        );
        assert_eq!(
            observed.visibility(QuitOrigin::Window),
            WindowVisibility::Visible
        );
        native.set_minimized(false);
        assert_eq!(
            observed.visibility(QuitOrigin::Tray),
            WindowVisibility::Visible
        );
        observed.state.borrow_mut().hide();
        assert_eq!(
            observed.visibility(QuitOrigin::Tray),
            WindowVisibility::Hidden
        );
        native.set_visible(false);
        // Keep both Windows handles alive as the event loop returns, matching
        // the lifetime of eframe's windows at the restart boundary.
        event_loop.exit();
    }

    fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, _: WindowEvent) {}
}

#[test]
fn native_visibility_is_sampled_before_each_quit_and_windows_are_destroyed_before_restart() {
    // Winit permits one EventLoop per process. Reuse it for the original
    // desktop and two later restarts, including the reset after every drain.
    let mut event_loop = EventLoop::<UserEvent>::with_user_event()
        .with_any_thread(true)
        .build()
        .expect("the Windows test thread must create its event loop");

    for cycle in 0..3 {
        let mut desktop = HiddenDesktop::default();
        event_loop
            .run_app_on_demand(&mut desktop)
            .expect("the native test desktop must return from its event loop");
        let ids: Vec<_> = desktop.windows.iter().map(|window| window.id()).collect();
        assert_eq!(ids.len(), 2);

        let mut cleanup = DesktopCleanup::default();
        finish_native_desktop(desktop, &mut event_loop, &mut cleanup)
            .expect("the native destroy messages must be processed before the marker");

        assert_eq!(cleanup.destroyed.len(), ids.len(), "cycle {cycle}");
        for id in ids {
            assert!(
                cleanup.destroyed.contains(&id),
                "cycle {cycle}: the native window survived desktop cleanup"
            );
        }
    }
}
