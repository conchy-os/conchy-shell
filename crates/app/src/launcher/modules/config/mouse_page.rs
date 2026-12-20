//! Mouse and touchpad: speed, acceleration, scrolling and tapping.

use crate::language::tr;
use gpui::{App, Entity, SharedString};
use services::input::{AccelProfile, Change, ClickMethod, InputBackend};
use ui::{Color, IconName};

use super::input_model::{InputModel, State};
use super::settings_form::{self as rows, Number};
use crate::launcher::content::{Accessory, Detail, Form, Item};

/// The row of the mouse and the touchpad, with their form beside it.
pub fn item(model: &Entity<InputModel>, cx: &App) -> Item {
    let (has_touchpad, loaded) = match model.read(cx).loaded() {
        Some(l) => (l.has_touchpad, true),
        None => (true, false),
    };
    let mut item = Item::new("mouse", crate::language::text("Mouse & Touchpad"))
        .icon(IconName::Mouse)
        .subtitle(crate::language::text("Pointer speed, acceleration, scrolling and tap to click"))
        .keywords("mouse touchpad trackpad pointer speed sensitivity acceleration accel flat adaptive scroll natural inverted reverse macbook инверсия инвертировать скролл прокрутка направление тачпад колесо left handed tap click gestures disable while typing palm")
        .actions(super::system::edit())
        .detail(Detail::new().form({
            let model = model.clone();
            move |form, cx| input_form(form, &model, cx)
        }));
    if loaded && !has_touchpad {
        item = item.accessory(Accessory::tag(tr("No touchpad", "Нет тачпада")).color(Color::Muted));
    }
    item
}

fn input_form(form: &mut Form, model: &Entity<InputModel>, cx: &App) {
    if pointer_form(form, model, cx) {
        touchpad_form(form, model, cx);
        footer(form, model.read(cx));
    }
}

/// What every form says before and after its rows.
fn status(form: &mut Form, model: &InputModel) -> bool {
    match &model.state {
        State::Loading => {
            rows::note(
                form,
                crate::language::text("Reading the current settings…"),
                Color::Muted,
            );
            false
        }
        State::Failed(err) => {
            rows::note(
                form,
                format!("Could not read the settings: {err}"),
                Color::Error,
            );
            false
        }
        State::Ready(_) => true,
    }
}

fn footer(form: &mut Form, model: &InputModel) {
    if let Some(err) = &model.error {
        rows::note(form, format!("Could not apply: {err}"), Color::Error);
    }
    rows::note(
        form,
        if model.backend == InputBackend::ConchyWm {
            crate::language::tr(
                model.backend.persistence_note(),
                "Изменения применяются сразу",
            )
        } else {
            model.backend.persistence_note()
        },
        Color::Muted,
    );
}

fn accel_options() -> Vec<SharedString> {
    vec![
        tr("Adaptive", "Адаптивное").into(),
        tr("Flat", "Постоянное").into(),
    ]
}

fn accel_index(profile: AccelProfile) -> Option<usize> {
    Some(match profile {
        AccelProfile::Adaptive => 0,
        AccelProfile::Flat => 1,
    })
}

fn accel_from(index: usize) -> AccelProfile {
    if index == 1 {
        AccelProfile::Flat
    } else {
        AccelProfile::Adaptive
    }
}

/// Whether the rows were drawn, and not only what is wrong.
fn pointer_form(form: &mut Form, model: &Entity<InputModel>, cx: &App) -> bool {
    let m = model.read(cx);
    rows::title(
        form,
        tr("Scroll direction", "Направление прокрутки"),
        tr(
            "Set the touchpad and mouse wheel separately",
            "Для тачпада и колеса мыши отдельно",
        ),
    );
    if m.backend == InputBackend::Unsupported {
        rows::note(form, m.backend.persistence_note(), Color::Warning);
        return false;
    }
    if !status(form, m) {
        return false;
    }
    let Some(loaded) = m.loaded() else {
        return false;
    };
    let p = &loaded.settings.pointer;
    let natural = loaded.settings.touchpad.natural_scroll;
    rows::toggle(
        form,
        "tp-natural",
        tr("Invert touchpad scrolling", "Инверсия прокрутки тачпада"),
        if natural {
            tr(
                "Swipe up to move content up, like on a MacBook",
                "Пальцы вверх — содержимое вверх, как на MacBook",
            )
        } else {
            tr(
                "Swipe up to move content down",
                "Пальцы вверх — содержимое вниз",
            )
        },
        natural,
        {
            let model = model.clone();
            move |v, cx| model.update(cx, |m, cx| m.change(Change::TouchpadNaturalScroll(v), cx))
        },
        cx,
    );
    rows::toggle(
        form,
        "mouse-natural",
        tr("Invert mouse wheel", "Инверсия колеса мыши"),
        if p.natural_scroll {
            tr(
                "Wheel up moves content up",
                "Колесо вверх — содержимое вверх",
            )
        } else {
            tr(
                "Wheel up moves content down",
                "Колесо вверх — содержимое вниз",
            )
        },
        p.natural_scroll,
        {
            let model = model.clone();
            move |v, cx| model.update(cx, |m, cx| m.change(Change::PointerNaturalScroll(v), cx))
        },
        cx,
    );
    rows::title(
        form,
        crate::language::text("Mouse"),
        tr("Pointer and wheel", "Указатель и колесо"),
    );

    rows::heading(form, crate::language::text("Movement"));
    rows::number(
        form,
        Number {
            id: "mouse-speed".into(),
            label: crate::language::text("Pointer speed"),
            description: crate::language::text("Slower on the left, faster on the right"),
            value: p.speed,
            min: -1.0,
            max: 1.0,
            step: 0.05,
            unit: None,
            default: 0.0,
        },
        {
            let model = model.clone();
            move |v, cx| model.update(cx, |m, cx| m.change(Change::PointerSpeed(v), cx))
        },
        cx,
    );
    rows::choice(
        form,
        "mouse-accel",
        crate::language::text("Acceleration"),
        tr(
            "Adaptive speeds the pointer up with the hand; flat keeps it 1:1",
            "Адаптивное ускорение зависит от скорости движения мыши",
        ),
        accel_options(),
        accel_index(p.accel_profile),
        {
            let model = model.clone();
            move |ix, cx| {
                model.update(cx, |m, cx| {
                    m.change(Change::PointerAccel(accel_from(ix)), cx)
                })
            }
        },
        cx,
    );
    rows::toggle(
        form,
        "mouse-left-handed",
        crate::language::text("Left-handed"),
        crate::language::text("Swap the left and right buttons"),
        p.left_handed,
        {
            let model = model.clone();
            move |v, cx| model.update(cx, |m, cx| m.change(Change::PointerLeftHanded(v), cx))
        },
        cx,
    );

    rows::heading(form, crate::language::text("Scrolling"));
    rows::number(
        form,
        Number {
            id: "mouse-scroll".into(),
            label: crate::language::text("Scroll speed"),
            description: crate::language::text("How far one wheel step scrolls"),
            value: p.scroll_speed,
            min: 0.1,
            max: 5.0,
            step: 0.1,
            unit: Some("×"),
            default: 1.0,
        },
        {
            let model = model.clone();
            move |v, cx| model.update(cx, |m, cx| m.change(Change::PointerScrollSpeed(v), cx))
        },
        cx,
    );
    true
}

fn touchpad_form(form: &mut Form, model: &Entity<InputModel>, cx: &App) {
    let m = model.read(cx);
    rows::title(
        form,
        crate::language::text("Touchpad"),
        crate::language::text("Taps, scrolling and speed of the built-in touchpad"),
    );
    if m.backend == InputBackend::Unsupported {
        rows::note(form, m.backend.persistence_note(), Color::Warning);
        return;
    }
    if !status(form, m) {
        return;
    }
    let Some(loaded) = m.loaded() else { return };
    let t = &loaded.settings.touchpad;
    if !loaded.has_touchpad {
        rows::note(
            form,
            tr(
                "No touchpad was found; these settings apply when one is connected.",
                "Настройки применятся при подключении тачпада",
            ),
            Color::Warning,
        );
    }

    rows::heading(form, crate::language::text("Clicking"));
    rows::toggle(
        form,
        "tp-tap",
        crate::language::text("Tap to click"),
        crate::language::text("A light tap counts as a click; two fingers as a right click"),
        t.tap_to_click,
        {
            let model = model.clone();
            move |v, cx| model.update(cx, |m, cx| m.change(Change::TouchpadTap(v), cx))
        },
        cx,
    );
    rows::toggle(
        form,
        "tp-drag",
        crate::language::text("Tap and drag"),
        crate::language::text("Tap, then touch again and move to drag"),
        t.tap_and_drag,
        {
            let model = model.clone();
            move |v, cx| model.update(cx, |m, cx| m.change(Change::TouchpadTapAndDrag(v), cx))
        },
        cx,
    );
    rows::choice(
        form,
        "tp-click-method",
        crate::language::text("Press to click"),
        tr(
            "Corners of the pad for right click, or the number of fingers",
            "Правый клик по углу тачпада или двумя пальцами",
        ),
        vec![
            crate::language::text("Pad areas").into(),
            crate::language::text("Finger count").into(),
        ],
        Some(match t.click_method {
            ClickMethod::ButtonAreas => 0,
            ClickMethod::Clickfinger => 1,
        }),
        {
            let model = model.clone();
            move |ix, cx| {
                let method = if ix == 1 {
                    ClickMethod::Clickfinger
                } else {
                    ClickMethod::ButtonAreas
                };
                model.update(cx, |m, cx| {
                    m.change(Change::TouchpadClickMethod(method), cx)
                })
            }
        },
        cx,
    );
    rows::toggle(
        form,
        "tp-dwt",
        crate::language::text("Disable while typing"),
        crate::language::text(tr(
            "Ignore the touchpad while keys are pressed, so a palm does not move the pointer",
            "Блокировать случайные касания при наборе текста",
        )),
        t.disable_while_typing,
        {
            let model = model.clone();
            move |v, cx| {
                model.update(cx, |m, cx| {
                    m.change(Change::TouchpadDisableWhileTyping(v), cx)
                })
            }
        },
        cx,
    );

    rows::heading(form, crate::language::text("Movement"));
    rows::number(
        form,
        Number {
            id: "tp-speed".into(),
            label: crate::language::text("Pointer speed"),
            description: crate::language::text("Slower on the left, faster on the right"),
            value: t.speed,
            min: -1.0,
            max: 1.0,
            step: 0.05,
            unit: None,
            default: 0.0,
        },
        {
            let model = model.clone();
            move |v, cx| model.update(cx, |m, cx| m.change(Change::TouchpadSpeed(v), cx))
        },
        cx,
    );
    rows::choice(
        form,
        "tp-accel",
        crate::language::text("Acceleration"),
        tr(
            "Adaptive speeds the pointer up with the finger; flat keeps it 1:1",
            "Адаптивное ускорение зависит от скорости движения пальца",
        ),
        accel_options(),
        accel_index(t.accel_profile),
        {
            let model = model.clone();
            move |ix, cx| {
                model.update(cx, |m, cx| {
                    m.change(Change::TouchpadAccel(accel_from(ix)), cx)
                })
            }
        },
        cx,
    );

    rows::heading(form, crate::language::text("Scrolling"));
    rows::number(
        form,
        Number {
            id: "tp-scroll".into(),
            label: crate::language::text("Scroll speed"),
            description: crate::language::text("How far a two-finger swipe scrolls"),
            value: t.scroll_speed,
            min: 0.1,
            max: 5.0,
            step: 0.1,
            unit: Some("×"),
            default: 1.0,
        },
        {
            let model = model.clone();
            move |v, cx| model.update(cx, |m, cx| m.change(Change::TouchpadScrollSpeed(v), cx))
        },
        cx,
    );
}
