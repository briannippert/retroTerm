//! Window and application event dispatch.

use super::*;
use winit::application::ApplicationHandler;
use winit::event::{StartCause, WindowEvent};
use winit::event_loop::ControlFlow;
use winit::window::WindowId;

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.state.is_some() {
            return;
        }
        match self.init(event_loop) {
            Ok(s) => self.state = Some(s),
            Err(e) => {
                self.error = Some(e);
                event_loop.exit();
            }
        }
    }

    fn new_events(&mut self, _: &ActiveEventLoop, cause: StartCause) {
        if let (StartCause::ResumeTimeReached { .. }, Some(st)) = (cause, &self.state) {
            st.window.request_redraw();
        }
    }

    fn user_event(&mut self, _: &ActiveEventLoop, event: UserEvent) {
        if let Some(st) = self.state.as_mut() {
            match event {
                UserEvent::Term(id, ev) => {
                    log::debug!("term event (tab {id}): {ev:?}");
                    st.on_term_event(id, ev);
                }
                UserEvent::Update(ev) => st.on_update_event(ev),
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(st) = self.state.as_mut() else {
            return;
        };
        if !matches!(
            event,
            WindowEvent::RedrawRequested | WindowEvent::CursorMoved { .. }
        ) {
            log::debug!("window event: {event:?}");
        }
        match event {
            WindowEvent::CloseRequested => st.begin_power_off(),
            WindowEvent::Resized(size) => {
                let changed = st.renderer.size() != (size.width.max(1), size.height.max(1));
                st.renderer.resize(size.width, size.height);
                st.relayout();
                if changed {
                    st.resize_at = Some(Instant::now());
                }
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                st.scale = scale_factor as f32;
                st.set_font_px(st.font_px);
            }
            WindowEvent::ModifiersChanged(m) => {
                st.mods = m.state();
                st.update_hover_link();
            }
            WindowEvent::Focused(f) => {
                st.focused = f;
                st.send_focus(f);
                if !f {
                    st.held_button = None;
                }
                st.damage();
            }
            WindowEvent::KeyboardInput { event, .. } => st.on_key(&event),
            WindowEvent::CursorMoved { position, .. } => st.on_mouse_move(position),
            WindowEvent::MouseInput { state, button, .. } => st.on_mouse_button(button, state),
            WindowEvent::MouseWheel { delta, .. } => st.on_wheel(delta),
            WindowEvent::RedrawRequested => st.draw(),
            _ => {}
        }
        if st.exit_now {
            event_loop.exit();
        }
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        if let Some(st) = self.state.as_mut()
            && !st.screenshot_run
        {
            st.persist();
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let Some(st) = self.state.as_mut() else {
            return;
        };
        if st.exit_now {
            event_loop.exit();
            return;
        }
        st.sync_hum();
        st.sync_switches();
        if st
            .resize_at
            .is_some_and(|t| Instant::now() - t >= RESIZE_SETTLE)
        {
            st.resize_at = None;
            st.mode_switch();
        }
        st.audio.idle(Instant::now());
        st.check_saver(Instant::now());
        let save_due = st.autosave(Instant::now());
        if st.animating() {
            event_loop.set_control_flow(ControlFlow::Wait);
            st.window.request_redraw();
        } else {
            // Idle: wake only for the next cursor blink or a pending save.
            let since = Instant::now() - st.blink_epoch;
            let n = since.as_millis() / BLINK.as_millis() + 1;
            let mut next = st.blink_epoch + BLINK * n as u32;
            if let Some(due) = save_due {
                next = next.min(due);
            }
            event_loop.set_control_flow(ControlFlow::WaitUntil(next));
        }
    }
}
