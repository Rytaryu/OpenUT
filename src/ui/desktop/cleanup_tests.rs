use super::{DesktopCleanup, finish_native_desktop};
use eframe::UserEvent;
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::platform::run_on_demand::EventLoopExtRunOnDemand;
use winit::platform::windows::EventLoopBuilderExtWindows;
use winit::window::{Window, WindowId};

#[derive(Default)]
struct HiddenDesktop {
    windows: Vec<Window>,
}

impl ApplicationHandler<UserEvent> for HiddenDesktop {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        for _ in 0..2 {
            self.windows.push(
                event_loop
                    .create_window(Window::default_attributes().with_visible(false))
                    .expect("the Windows test desktop must create a native window"),
            );
        }
        // Keep both Windows handles alive as the event loop returns, matching
        // the lifetime of eframe's windows at the restart boundary.
        event_loop.exit();
    }

    fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, _: WindowEvent) {}
}

#[test]
fn native_windows_are_destroyed_before_each_restart_can_continue() {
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
        let ids: Vec<_> = desktop.windows.iter().map(Window::id).collect();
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
