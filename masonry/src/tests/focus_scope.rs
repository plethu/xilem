// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use crate::app::{FocusOutcome, FocusStep};
use crate::core::keyboard::Key;
use crate::core::{
    CollectionWidget as _, FocusDirection, Ime, NewWidget, SubwindowId, TextEvent, Widget,
    WidgetId, WidgetTag,
};
use crate::kurbo::Point;
use crate::layout::AsUnit;
use crate::testing::{ModularWidget, TestHarness};
use crate::theme::test_property_set;
use crate::widgets::{Flex, Portal};

type Stop = ModularWidget<()>;

fn stop(tag: WidgetTag<Stop>) -> NewWidget<Stop> {
    ModularWidget::new(())
        .accepts_focus(true)
        .measure_fn(|_, _, _, _, _, _| 20.px())
        .prepare()
        .with_tag(tag)
}

fn column<const N: usize>(tags: [WidgetTag<Stop>; N]) -> NewWidget<Flex> {
    tags.into_iter()
        .fold(Flex::column(), |column, tag| column.with_fixed(stop(tag)))
        .prepare()
}

/// Two widgets, and room for a dialog after them.
struct Window {
    harness: TestHarness<Flex>,
    page: WidgetTag<Flex>,
    first: WidgetTag<Stop>,
    second: WidgetTag<Stop>,
}

impl Window {
    fn new() -> Self {
        let (page, first, second) = (
            WidgetTag::unique(),
            WidgetTag::unique(),
            WidgetTag::unique(),
        );
        let root = Flex::column().with_fixed(column([first, second]).with_tag(page));
        let mut harness = TestHarness::create(test_property_set(), root.prepare());
        harness.focus_on(second);
        Self {
            harness,
            page,
            first,
            second,
        }
    }

    /// Covers what there is with a dialog, and disables it, as an app does.
    fn open(&mut self, dialog: NewWidget<Flex>) {
        self.harness.edit_root_widget(|mut root| {
            let covered = root.widget.len() - 1;
            Flex::get_mut(&mut root, covered).ctx.set_disabled(true);
            Flex::add_fixed(&mut root, dialog.with_focus_scope(true));
        });
    }

    /// Closes the last dialog, and enables what it covered.
    fn close(&mut self) {
        self.harness.edit_root_widget(|mut root| {
            let last = root.widget.len() - 1;
            Flex::remove(&mut root, last);
            Flex::get_mut(&mut root, last - 1).ctx.set_disabled(false);
        });
    }

    fn set_page_disabled(&mut self, disabled: bool) {
        self.harness
            .edit_widget(self.page, |mut page| page.ctx.set_disabled(disabled));
    }

    fn id(&self, tag: WidgetTag<Stop>) -> Option<WidgetId> {
        Some(self.harness.get_widget(tag).id())
    }

    #[track_caller]
    fn assert_focused(&self, tag: WidgetTag<Stop>) {
        assert_eq!(self.harness.focused_widget_id(), self.id(tag));
    }
}

#[test]
fn an_open_scope_keeps_the_keyboard_and_gives_the_focus_back() {
    let mut window = Window::new();
    let (yes, no) = (WidgetTag::unique(), WidgetTag::unique());
    window.open(column([yes, no]));
    window.assert_focused(yes);

    for (shift, expected) in [(false, no), (false, yes), (true, no), (true, yes)] {
        window.harness.press_tab_key(shift);
        window.assert_focused(expected);
    }

    window.harness.focus_toward(FocusDirection::Down);
    window.assert_focused(no);
    // Up from the first would lead out of it.
    window.harness.focus_on(yes);
    window.harness.focus_toward(FocusDirection::Up);
    window.assert_focused(no);

    window.set_page_disabled(false);
    // Not even now that there is something to go to.
    window.harness.press_tab_key(false);
    window.assert_focused(yes);

    window.close();
    window.assert_focused(window.second);
    window.harness.press_tab_key(false);
    window.assert_focused(window.first);
}

#[test]
fn the_keyboard_comes_back_to_a_scope_that_lost_the_focus() {
    let mut window = Window::new();
    let (yes, no) = (WidgetTag::unique(), WidgetTag::unique());
    window.open(column([yes, no]));

    window.harness.clear_focus();
    window.harness.press_tab_key(false);
    window.assert_focused(yes);

    window.harness.clear_focus();
    let outcome = window.harness.focus_toward(FocusDirection::Down);
    assert_eq!(outcome, FocusOutcome::Moved(window.id(yes).unwrap()));
}

#[test]
fn a_widget_that_asks_for_focus_has_it_as_the_scope_opens() {
    let mut window = Window::new();
    let (yes, no) = (WidgetTag::unique(), WidgetTag::unique());
    let dialog = Flex::column()
        .with_fixed(stop(yes))
        .with_fixed(stop(no).with_auto_focus(true));
    window.open(dialog.prepare());
    window.assert_focused(no);
    window.close();
    window.assert_focused(window.second);
}

/// A page that is still disabled after the dialog over it has closed.
fn window_that_owes_the_focus() -> Window {
    let mut window = Window::new();
    window.open(column([WidgetTag::unique()]));
    window
        .harness
        .edit_root_widget(|mut root| Flex::remove(&mut root, 1));
    assert_eq!(window.harness.focused_widget_id(), None);
    window
}

#[test]
fn what_had_the_focus_gets_it_back_once_it_is_enabled() {
    let mut window = window_that_owes_the_focus();
    window.set_page_disabled(false);
    window.assert_focused(window.second);

    // It isn't given back a second time.
    window.harness.clear_focus();
    window.set_page_disabled(true);
    window.set_page_disabled(false);
    assert_eq!(window.harness.focused_widget_id(), None);
}

#[test]
fn input_in_between_settles_what_the_focus_is_owed_to() {
    let key = Key::Character("w".into());
    let type_in = |window: &mut Window, event| {
        window.harness.process_text_event(event);
    };

    // Whatever closed the dialog is still to be released.
    let mut window = window_that_owes_the_focus();
    window
        .harness
        .process_text_event(TextEvent::key_up(key.clone()));
    window.harness.mouse_button_release(None);
    window.set_page_disabled(false);
    window.assert_focused(window.second);

    let inputs: [&dyn Fn(&mut Window); 8] = [
        &|window| type_in(window, TextEvent::key_down(key.clone())),
        &|window| type_in(window, TextEvent::Ime(Ime::Commit("w".into()))),
        &|window| type_in(window, TextEvent::ClipboardPaste("w".into())),
        &|window| window.harness.mouse_button_press(None),
        // On something that doesn't take the focus.
        &|window| {
            let button = WidgetTag::unique();
            window
                .harness
                .edit_root_widget(|mut root| Flex::add_fixed(&mut root, stop(button)));
            window.harness.accessibility_click_on(button);
        },
        &|window| {
            window.harness.focus_toward(FocusDirection::Down);
        },
        &|window| window.harness.clear_focus(),
        // Typing goes on in the focus fallback.
        &|window| {
            let field = WidgetTag::unique();
            window
                .harness
                .edit_root_widget(|mut root| Flex::add_fixed(&mut root, stop(field)));
            window.harness.set_focus_fallback(field);
            type_in(window, TextEvent::key_down(key.clone()));
        },
    ];
    for (index, input) in inputs.into_iter().enumerate() {
        let mut window = window_that_owes_the_focus();
        input(&mut window);
        window.set_page_disabled(false);
        assert_eq!(window.harness.focused_widget_id(), None, "input {index}");
    }
}

#[test]
fn a_click_by_assistive_technology_that_closes_the_dialog_gives_the_focus_back() {
    let mut window = Window::new();
    let close = WidgetTag::unique();
    window.open(column([close]));
    window.harness.accessibility_click_on(close);
    window
        .harness
        .edit_root_widget(|mut root| Flex::remove(&mut root, 1));
    window.set_page_disabled(false);
    window.assert_focused(window.second);
}

#[test]
fn a_form_that_is_disabled_while_it_saves_gets_the_focus_back() {
    let (mut window, [resume, quit]) = window_with_menu();
    let set_saving = |window: &mut Window, saving| {
        window.harness.edit_root_widget(|mut root| {
            Flex::get_mut(&mut root, 1).ctx.set_disabled(saving);
        });
    };
    set_saving(&mut window, true);
    assert_eq!(window.harness.focused_widget_id(), None);
    set_saving(&mut window, false);
    // It starts afresh.
    window.assert_focused(resume);
    window.harness.focus_on(quit);
    window.close();
    window.assert_focused(window.second);
}

#[test]
fn a_card_that_takes_the_focus_gets_it_if_what_it_held_is_gone() {
    let mut window = Window::new();
    let (card, opener) = (WidgetTag::unique(), WidgetTag::unique());
    window.harness.edit_widget(window.page, |mut page| {
        let held = vec![stop(WidgetTag::unique()), stop(opener)];
        let card_widget = ModularWidget::new_multi_parent(held).accepts_focus(true);
        Flex::add_fixed(&mut page, card_widget.prepare().with_tag(card));
    });
    window.harness.focus_on(opener);
    window.open(column([WidgetTag::unique()]));
    window.harness.edit_widget(card, |mut card| {
        let opener = card.widget.state.pop().unwrap();
        card.ctx.remove_child(opener);
    });
    window
        .harness
        .edit_root_widget(|mut root| Flex::remove(&mut root, 1));
    assert_eq!(window.harness.focused_widget_id(), None);
    window.set_page_disabled(false);
    let card = window.harness.get_widget(card).id();
    assert_eq!(window.harness.focused_widget_id(), Some(card));
}

#[test]
fn dialogs_over_each_other_can_each_be_enabled_later() {
    let (mut window, [_, quit]) = window_with_menu();
    window.open(column([WidgetTag::unique()]));
    window
        .harness
        .edit_root_widget(|mut root| Flex::remove(&mut root, 2));
    assert_eq!(window.harness.focused_widget_id(), None);
    window.harness.edit_root_widget(|mut root| {
        Flex::get_mut(&mut root, 1).ctx.set_disabled(false);
    });
    window.assert_focused(quit);

    window
        .harness
        .edit_root_widget(|mut root| Flex::remove(&mut root, 1));
    assert_eq!(window.harness.focused_widget_id(), None);
    window.set_page_disabled(false);
    window.assert_focused(window.second);
}

#[test]
fn what_is_not_in_the_tab_order_gets_the_focus_back_too() {
    let mut window = Window::new();
    let tab = WidgetTag::unique();
    window.harness.edit_widget(window.page, |mut page| {
        let tab = ModularWidget::new(()).prepare().with_tag(tab);
        Flex::add_fixed(&mut page, tab);
    });
    window.harness.focus_on(tab);
    window.open(column([WidgetTag::unique()]));
    window.close();
    window.assert_focused(tab);
}

#[test]
fn a_panel_with_the_focus_can_become_a_scope() {
    let (mut window, _) = window_with_menu();
    let (panel, yes) = (WidgetTag::unique(), WidgetTag::unique());
    window.harness.edit_root_widget(|mut root| {
        Flex::add_fixed(&mut root, column([yes]).with_tag(panel));
    });
    window.harness.focus_on(yes);
    window
        .harness
        .edit_widget(panel, |mut panel| panel.ctx.set_focus_scope(true));
    window.assert_focused(yes);

    window
        .harness
        .edit_root_widget(|mut root| Flex::remove(&mut root, 1));
    window.close();
    window.assert_focused(window.second);
}

#[test]
fn what_had_the_focus_gets_it_back_after_another_dialog() {
    let mut window = window_that_owes_the_focus();
    let yes = WidgetTag::unique();
    window.open(column([yes]));
    window.set_page_disabled(false);
    window.assert_focused(yes);
    window.set_page_disabled(true);
    window
        .harness
        .edit_root_widget(|mut root| Flex::remove(&mut root, 1));
    assert_eq!(window.harness.focused_widget_id(), None);
    window.set_page_disabled(false);
    window.assert_focused(window.second);
}

#[test]
fn an_open_dialog_with_nothing_to_focus_is_not_left_for_what_had_the_focus() {
    let mut window = window_that_owes_the_focus();
    window.open(column([]));
    window.set_page_disabled(false);
    assert_eq!(window.harness.focused_widget_id(), None);
}

#[test]
fn what_is_focused_or_pressed_first_keeps_the_focus() {
    let other = WidgetTag::unique();
    let add_other = |window: &mut Window| {
        window
            .harness
            .edit_root_widget(|mut root| Flex::add_fixed(&mut root, stop(other)));
    };

    let mut window = window_that_owes_the_focus();
    add_other(&mut window);
    window.harness.press_tab_key(false);
    window.assert_focused(other);
    window.set_page_disabled(false);
    window.assert_focused(other);

    let mut window = window_that_owes_the_focus();
    window.harness.edit_root_widget(|mut root| {
        Flex::get_mut(&mut root, 0).ctx.set_disabled(false);
        Flex::add_fixed(&mut root, stop(other).with_auto_focus(true));
    });
    window.assert_focused(other);

    let mut window = window_that_owes_the_focus();
    add_other(&mut window);
    window.harness.mouse_click_on(other, None);
    window.set_page_disabled(false);
    assert_ne!(window.harness.focused_widget_id(), window.id(window.second));
}

#[test]
fn the_focus_goes_beside_what_had_it_if_that_is_gone() {
    let (mut window, _) = window_with_menu();
    window.harness.edit_widget(window.page, |mut page| {
        Flex::remove(&mut page, 1);
    });
    window.close();
    window.assert_focused(window.first);
}

#[test]
fn the_last_of_several_scopes_counts_and_each_gives_back_to_the_one_before() {
    let mut window = Window::new();
    let (outer, inner) = (WidgetTag::unique(), WidgetTag::unique());
    window.open(column([outer]));
    window.open(column([inner]));
    window.assert_focused(inner);
    window.harness.press_tab_key(false);
    window.assert_focused(inner);

    window.close();
    window.assert_focused(outer);
    window.harness.press_tab_key(false);
    window.assert_focused(outer);

    // Both at once
    let another = WidgetTag::unique();
    window.open(column([another]));
    window.assert_focused(another);
    window.harness.edit_root_widget(|mut root| {
        Flex::remove(&mut root, 2);
        Flex::remove(&mut root, 1);
        Flex::get_mut(&mut root, 0).ctx.set_disabled(false);
    });
    window.assert_focused(window.second);
}

#[test]
fn a_scope_is_closed_while_it_is_disabled() {
    let mut window = Window::new();
    let (dialog, yes) = (WidgetTag::unique(), WidgetTag::unique());
    window.harness.edit_root_widget(|mut root| {
        let dialog = column([yes]).with_tag(dialog).with_focus_scope(true);
        Flex::add_fixed(&mut root, dialog);
    });
    window.assert_focused(yes);
    for (disabled, expected) in [(true, window.second), (false, yes)] {
        window
            .harness
            .edit_widget(dialog, |mut dialog| dialog.ctx.set_disabled(disabled));
        window.assert_focused(expected);
    }

    // Once it is no scope, the focus stays where it is and Tab leaves it.
    window
        .harness
        .edit_widget(dialog, |mut dialog| dialog.ctx.set_focus_scope(false));
    window.assert_focused(yes);
    window.harness.press_tab_key(false);
    window.assert_focused(window.first);
}

/// A page with a menu over it, whose second widget has the focus.
fn window_with_menu() -> (Window, [WidgetTag<Stop>; 2]) {
    let mut window = Window::new();
    let (resume, quit) = (WidgetTag::unique(), WidgetTag::unique());
    window.open(column([resume, quit]));
    window.harness.focus_on(quit);
    (window, [resume, quit])
}

#[test]
fn a_disabled_dialog_gets_the_focus_back_where_it_was() {
    let (mut window, [_, quit]) = window_with_menu();
    let yes = WidgetTag::unique();
    window.open(column([yes]));
    window.assert_focused(yes);
    window.close();
    window.assert_focused(quit);
    window.close();
    window.assert_focused(window.second);
}

#[test]
fn a_dialog_in_place_of_another_gives_back_what_the_first_took() {
    let (mut window, _) = window_with_menu();
    let yes = WidgetTag::unique();
    window.harness.edit_root_widget(|mut root| {
        Flex::remove(&mut root, 1);
        Flex::add_fixed(&mut root, column([yes]).with_focus_scope(true));
    });
    window.assert_focused(yes);
    window.close();
    window.assert_focused(window.second);
}

#[test]
fn a_dialog_in_place_of_a_disabled_one_gives_back_what_the_first_took() {
    let (mut window, _) = window_with_menu();
    let yes = WidgetTag::unique();
    window.harness.edit_root_widget(|mut root| {
        Flex::add_fixed(&mut root, column([yes]).with_focus_scope(true));
        let mut menu = Flex::get_mut(&mut root, 1);
        menu.ctx.set_disabled(true);
    });
    window.assert_focused(yes);
    window.harness.edit_root_widget(|mut root| {
        Flex::remove(&mut root, 2);
        Flex::get_mut(&mut root, 0).ctx.set_disabled(false);
    });
    window.assert_focused(window.second);
}

#[test]
fn a_dialog_hands_on_what_it_would_have_given_back_if_it_goes_first() {
    let (mut window, _) = window_with_menu();
    let yes = WidgetTag::unique();
    window.open(column([yes]));
    window
        .harness
        .edit_root_widget(|mut root| Flex::remove(&mut root, 1));
    window.assert_focused(yes);
    window.close();
    window.assert_focused(window.second);
}

#[test]
fn a_dialog_starts_afresh_if_what_had_the_focus_in_it_is_disabled() {
    let (mut window, [resume, quit]) = window_with_menu();
    window.open(column([WidgetTag::unique()]));
    window
        .harness
        .edit_widget(quit, |mut quit| quit.ctx.set_disabled(true));
    window.close();
    window.assert_focused(resume);
}

#[test]
fn what_was_disabled_before_the_dialog_opened_gets_the_focus_back() {
    let mut window = Window::new();
    let yes = WidgetTag::unique();
    window.set_page_disabled(true);
    assert_eq!(window.harness.focused_widget_id(), None);
    window.open(column([yes]));
    window.assert_focused(yes);
    window.close();
    window.assert_focused(window.second);
}

#[test]
fn a_popup_over_a_dialog_belongs_to_it() {
    let (mut window, [resume, quit]) = window_with_menu();
    let (above, below) = (WidgetTag::unique(), WidgetTag::unique());
    window.harness.render_root().add_subwindow(
        SubwindowId::next(),
        column([above, below]).erased(),
        Point::ORIGIN,
    );

    for expected in [above, below] {
        window.harness.press_tab_key(false);
        window.assert_focused(expected);
    }
    window.harness.press_tab_key(false);
    window.assert_focused(resume);
    for expected in [below, above, quit] {
        window.harness.press_tab_key(true);
        window.assert_focused(expected);
    }

    window.harness.focus_on(above);
    window.harness.focus_toward(FocusDirection::Down);
    window.assert_focused(below);

    // A dialog opened from the popup gives the focus back to it.
    let yes = WidgetTag::unique();
    window.open(column([yes]));
    window.assert_focused(yes);
    window.close();
    window.assert_focused(below);
}

#[test]
fn a_dialog_opens_on_what_a_scroll_view_holds() {
    let mut window = Window::new();
    let yes = WidgetTag::unique();
    let content = Portal::new(stop(yes)).prepare();
    window.open(Flex::column().with_fixed(content).prepare());
    window.assert_focused(yes);
}

#[test]
fn a_step_can_be_kept_to_a_part_beside_the_scope() {
    let (mut window, [resume, quit]) = window_with_menu();
    window.set_page_disabled(false);
    let page = window.harness.get_widget(window.page).id();
    let step = FocusStep {
        within: Some(page),
        ..FocusDirection::Down.into()
    };
    let outcome = window.harness.focus_toward(step);
    assert_eq!(
        outcome,
        FocusOutcome::Moved(window.id(window.first).unwrap())
    );

    // The scope counts if it is in the part. Only outside of it is there something above.
    window.harness.focus_on(resume);
    let whole = window.harness.root_id();
    window.harness.focus_toward(FocusStep {
        within: Some(whole),
        ..FocusDirection::Up.into()
    });
    window.assert_focused(quit);
}

#[test]
fn a_dialog_is_entered_on_what_a_scroll_view_holds() {
    let mut window = Window::new();
    let yes = WidgetTag::unique();
    let content = Portal::new(stop(yes)).prepare();
    window.open(Flex::column().with_fixed(content).prepare());
    window.harness.clear_focus();
    window.harness.focus_toward(FocusDirection::Down);
    window.assert_focused(yes);
}

#[test]
fn a_covered_widget_can_stop_being_a_scope() {
    let (mut window, [_, quit]) = window_with_menu();
    window.open(column([WidgetTag::unique()]));
    window.harness.edit_root_widget(|mut root| {
        Flex::get_mut(&mut root, 1).ctx.set_focus_scope(false);
    });
    window.close();
    window.assert_focused(quit);
    window.set_page_disabled(false);
    window.harness.press_tab_key(false);
    window.assert_focused(window.first);
}
