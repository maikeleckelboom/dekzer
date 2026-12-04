//! Native pointer capture shared by the waveform gestures and the artwork stage.
use gpui_kit::{prelude::*, *};
use std::{rc::Rc, time::Duration};

pub(crate) struct PointerCapture {
    token: Rc<gpui_windows_gpu::CaptureHoverPause>,
    _watch: Task<()>,
}

impl PointerCapture {
    pub fn acquire<V: 'static>(
        window: &mut Window,
        cx: &mut Context<V>,
        cancel: fn(&mut V, &mut Window, &mut Context<V>),
    ) -> Option<Self> {
        let scale = window.scale_factor();
        let token = Rc::new(gpui_windows_gpu::pause_hover_during_capture(window)?);
        if !token.has_capture_at(scale) {
            return None;
        }
        let capture = Rc::downgrade(&token);
        let owner = cx.weak_entity();
        // Capture can be revoked while the mouse is stationary. This only
        // checks ownership. Input delivery and rendering never wait for it.
        let watch = window.spawn(cx, async move |cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(24))
                    .await;
                let Some(token) = capture.upgrade() else {
                    break;
                };
                if !token.has_capture_at(scale) {
                    let _ = cx
                        .update(|window, cx| owner.update(cx, |view, cx| cancel(view, window, cx)));
                    break;
                }
            }
        });
        Some(Self {
            token,
            _watch: watch,
        })
    }

    pub fn has_capture_at(&self, scale: f32) -> bool {
        self.token.has_capture_at(scale)
    }
}
