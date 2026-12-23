//! Window and application event dispatch.

use super::*;
use crate::animation::POWER_OFF_SECS;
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
        if let (StartCause::ResumeTimeReached { .. }, Some(st)) = (cause, &self.state)
            && !st.hidden()
        {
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
            WindowEvent::CloseRequested => st.request_quit(Action::QuitNow),
            WindowEvent::Destroyed => st.exit_now = true,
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
            WindowEvent::Occluded(o) => {
                st.occluded = o;
                if !o {
                    st.damage();
                }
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
            if let Err(e) = st.save_workspace() {
                log::error!("save workspace: {e:#}");
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let Some(st) = self.state.as_mut() else {
            return;
        };
        // A hidden window may get no frames, so the power-off can't rely on
        // drawing one to finish.
        let power_off = Duration::from_secs_f32(POWER_OFF_SECS);
        if st.exit_now || st.power_off_at.is_some_and(|t| t.elapsed() > 2 * power_off) {
            event_loop.exit();
            return;
        }
        if st.search_due.is_some_and(|t| Instant::now() >= t) {
            st.search_find(Direction::Left);
        }
        st.reload(Instant::now());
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
        if st.hidden() {
            // Keep the timers above going, without drawing.
            let next = Instant::now() + HIDDEN_WAKE;
            let next = [st.search_due, save_due]
                .into_iter()
                .flatten()
                .fold(next, Instant::min);
            event_loop.set_control_flow(ControlFlow::WaitUntil(next));
        } else if st.animating() {
            // Vsync paces this. The timer is for a hidden window whose
            // frames the compositor holds back.
            event_loop.set_control_flow(ControlFlow::WaitUntil(Instant::now() + HIDDEN_WAKE));
            st.window.request_redraw();
        } else {
            // Idle: wake only for the next cursor blink or a pending save.
            let since = Instant::now() - st.blink_epoch;
            let n = since.as_millis() / BLINK.as_millis() + 1;
            let mut next = st.blink_epoch + BLINK * n as u32;
            if st.performance == config::Performance::Balanced && st.crt.enabled && st.crt.animate {
                next = next.min(st.last_frame + Duration::from_millis(125));
            }
            if let Some(due) = st.search_due {
                next = next.min(due);
            }
            if let Some(due) = save_due {
                next = next.min(due);
            }
            event_loop.set_control_flow(ControlFlow::WaitUntil(next));
        }
    }
}
