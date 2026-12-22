//! Garmin 인증 코드 창. 본 창을 막지 않는 작은 창이라(C#과 같음) 떠 있는 동안에도 본 화면의 취소를 누를 수 있다.
//! 확인은 적은 코드를, 취소·Escape·닫기는 빈 줄을 보낸다. 작업이 먼저 끝나면 본 창이 이 창을 닫는다.
use std::sync::mpsc;

use gpui_kit::base::actions::Cancel;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, Context, Entity, Focusable as _,
    InteractiveElement as _, IntoElement, KeyBinding, ParentElement as _, Render, Styled as _,
    Subscription, TitlebarOptions, Window, WindowBounds, WindowKind, WindowOptions, px, size,
};

const CONTEXT: &str = "MfaDialog";

pub fn init(cx: &mut App) {
    // 입력 칸이 Escape를 쓰지 않으면 창의 취소로 넘어온다
    cx.bind_keys([KeyBinding::new("escape", Cancel, Some(CONTEXT))]);
}

pub struct MfaDialog {
    code: Entity<InputState>,
    answer: Option<mpsc::Sender<String>>,
    _subscription: Subscription,
}

impl MfaDialog {
    pub fn open(answer: mpsc::Sender<String>, cx: &mut App) -> Option<AnyWindowHandle> {
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(380.), px(180.)),
                cx,
            ))),
            titlebar: Some(TitlebarOptions {
                title: Some("Garmin 인증 코드".into()),
                ..Default::default()
            }),
            kind: WindowKind::Floating,
            is_resizable: false,
            is_minimizable: false,
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |window, cx| {
            cx.new(|cx| MfaDialog::new(answer, window, cx))
        })
        .map(|(handle, _)| handle)
        .ok()
    }

    fn new(answer: mpsc::Sender<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let code = cx.new(|cx| InputState::new(window, cx));
        code.focus_handle(cx).focus(window, cx);
        let subscription = cx.subscribe_in(
            &code,
            window,
            |this: &mut Self, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.confirm(window, cx);
                }
            },
        );
        // 제목 표시줄의 닫기도 취소다
        let view = cx.entity().downgrade();
        window.on_window_should_close(cx, move |_, cx| {
            view.update(cx, |this, _| this.send(String::new())).ok();
            true
        });
        MfaDialog {
            code,
            answer: Some(answer),
            _subscription: subscription,
        }
    }

    fn send(&mut self, code: String) {
        if let Some(answer) = self.answer.take() {
            let _ = answer.send(code); // 작업이 이미 끝났으면 받을 곳이 없다
        }
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let code = self.code.read(cx).value().trim().to_string();
        self.send(code);
        window.remove_window();
    }

    fn cancel(&mut self, window: &mut Window) {
        self.send(String::new());
        window.remove_window();
    }
}

impl Render for MfaDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        v_flex()
            .key_context(CONTEXT)
            .on_action(cx.listener(|this, _: &Cancel, window, _| this.cancel(window)))
            .size_full()
            .p_4()
            .gap_3()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child("Garmin이 보낸 일회용 인증 코드를 입력하세요.")
            .child(Input::new(&self.code).id("mfa-code"))
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("mfa-cancel")
                            .label("취소")
                            .on_click(cx.listener(|this, _, window, _| this.cancel(window))),
                    )
                    .child(
                        Button::new("mfa-ok")
                            .primary()
                            .label("확인")
                            .on_click(cx.listener(|this, _, window, cx| this.confirm(window, cx))),
                    ),
            )
    }
}
