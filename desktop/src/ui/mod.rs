//! 설정 창 (gpui-kit).
pub mod buttons;
pub mod machine;
pub mod mfa_dialog;
pub mod setup_window;

use std::sync::Arc;

use gpui_kit::component::Theme;
use gpui_kit::{
    App, AppContext as _, Bounds, KeyBinding, Menu, MenuItem, QuitMode, TitlebarOptions,
    WindowBounds, WindowOptions, actions, px, size,
};

use crate::app_lock::{AppLock, LockName};
use crate::paths::{Paths, preflight};
use machine::RealMachine;
use setup_window::SetupWindow;

actions!(garmin_box, [Quit]);

/// 앱과 테스트가 창을 열기 전에 한 번
pub fn init(cx: &mut App) {
    mfa_dialog::init(cx);
}

/// 설정 창은 하나만 연다. 두 창이 같은 입력·확인용 토큰을 두고 다투지 않게 한다.
/// 쓰기 검사(preflight)보다 먼저 잡는다: 검사가 잠깐 실패해도 잠금 없는 창이 열리지 않게.
/// Mac 잠금 파일은 설치 폴더에 쓸 수 없으면 못 잡는다: 그때만 잠금 없이(None) 열고 창이 문제를 알린다.
pub fn window_lock(paths: &Paths) -> Result<Option<AppLock>, String> {
    match AppLock::try_acquire(paths, LockName::Window) {
        Ok(Some(held)) => Ok(Some(held)),
        Ok(None) => Err("garmin-box 설정 창이 이미 열려 있습니다.".into()),
        Err(_) if preflight(paths).is_some() => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

/// 설정 창을 열고 닫힐 때까지 돈다. 설치 폴더에 쓸 수 없으면 창이 알린다.
pub fn run_app(paths: Paths) -> Result<(), String> {
    let _window_lock = window_lock(&paths)?;
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            init(cx);
            // Windows는 마지막 창을 닫으면 끝난다. Mac도 같게 하고, 메뉴가 없으면 ⌘Q를 듣지 않으므로 메뉴를 단다
            cx.set_quit_mode(QuitMode::LastWindowClosed);
            if cx.platform_info().is_mac() {
                cx.bind_keys([KeyBinding::new("cmd-q", Quit, None)]);
                cx.set_menus([
                    Menu::new("garmin-box").items([MenuItem::action("garmin-box 종료", Quit)])
                ]);
            }
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(760.), px(780.)),
                    cx,
                ))),
                window_min_size: Some(size(px(640.), px(560.))),
                titlebar: Some(TitlebarOptions {
                    title: Some("garmin-box 설정".into()),
                    ..Default::default()
                }),
                ..Default::default()
            };
            let opened = gpui_kit::open_window(options, cx, |window, cx| {
                Theme::sync_system_appearance(Some(window), cx);
                cx.new(|cx| SetupWindow::new(paths, Arc::new(RealMachine), window, cx))
            });
            let Ok((_, view)) = opened else {
                eprintln!("설정 창을 열지 못했습니다.");
                return cx.quit();
            };
            let view = view.downgrade();
            // Dock의 '종료'는 창 닫기도 ⌘Q도 거치지 않는다. Windows에서는 PC를 끌 때도 불려 설치를 시작하면 안 되므로 Mac만 단다
            if cx.platform_info().is_mac() {
                let view = view.clone();
                cx.on_app_quit(move |cx| {
                    view.update(cx, |this, _| this.close_requested()).ok(); // 이미 닫혔으면 할 일이 없다
                    async {}
                })
                .detach();
            }
            // ⌘Q도 창 닫기와 같다: 작업 중이면 취소하고 끝난 뒤 닫는다(마지막 창이 닫히면 앱이 끝난다)
            cx.on_action(move |_: &Quit, cx| {
                let close_now = view
                    .update(cx, |this, _| this.close_requested())
                    .unwrap_or(true);
                if close_now {
                    cx.quit();
                }
            });
        });
    Ok(())
}
