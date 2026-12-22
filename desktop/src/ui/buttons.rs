//! 버튼 활성 규칙. C# MainForm.UpdateButtons에 자동 실행 등록·해제를 더했다.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ButtonState {
    pub busy: bool,
    /// 취소할 수 있는 Python 실행 중 (프로그램 파일 준비 중에는 아니다)
    pub running: bool,
    pub deploy_failed: bool,
    pub checked: bool,
    pub config_complete: bool,
    pub registered: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Buttons {
    pub check: bool,
    pub setup: bool,
    pub sync: bool,
    pub cancel: bool,
    pub register: bool,
    pub unregister: bool,
}

pub fn buttons(state: &ButtonState) -> Buttons {
    let idle = !state.busy && !state.deploy_failed;
    Buttons {
        check: idle,
        setup: idle && state.checked,
        sync: idle && state.config_complete,
        cancel: state.busy && state.running,
        register: idle && state.config_complete,
        unregister: idle && state.registered,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buttons_follow_main_form_rules() {
        let all = ButtonState {
            checked: true,
            config_complete: true,
            registered: true,
            ..ButtonState::default()
        };
        let on = |check, setup, sync, cancel, register, unregister| Buttons {
            check,
            setup,
            sync,
            cancel,
            register,
            unregister,
        };
        for (state, expected) in [
            (
                ButtonState::default(),
                on(true, false, false, false, false, false),
            ),
            (all, on(true, true, true, false, true, true)),
            (
                ButtonState {
                    checked: true,
                    ..ButtonState::default()
                },
                on(true, true, false, false, false, false),
            ),
            (
                ButtonState {
                    config_complete: true,
                    ..ButtonState::default()
                },
                on(true, false, true, false, true, false),
            ),
            (
                ButtonState {
                    registered: true,
                    ..ButtonState::default()
                },
                on(true, false, false, false, false, true),
            ),
            (
                ButtonState {
                    busy: true,
                    running: true,
                    ..all
                },
                on(false, false, false, true, false, false),
            ),
            (
                ButtonState { busy: true, ..all },
                on(false, false, false, false, false, false),
            ), // 프로그램 파일 준비 중
            (
                ButtonState {
                    deploy_failed: true,
                    ..all
                },
                on(false, false, false, false, false, false),
            ),
        ] {
            assert_eq!(buttons(&state), expected, "{state:?}");
        }
    }
}
