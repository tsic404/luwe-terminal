use std::cell::RefCell;
use std::rc::Rc;

use luwe_terminal::ui::ime_lifecycle::{retire_context, ImeContext};

struct RecordingContext {
    events: Rc<RefCell<Vec<&'static str>>>,
}

impl ImeContext for RecordingContext {
    fn focus_out(&self) {
        self.events.borrow_mut().push("focus_out");
    }

    fn reset(&self) {
        self.events.borrow_mut().push("reset");
    }

    fn unbind(&self) {
        self.events.borrow_mut().push("unbind");
    }
}

#[test]
fn retiring_a_focused_context_invalidates_first_and_resets_before_unbinding() {
    let events = Rc::new(RefCell::new(Vec::new()));
    let context = RecordingContext {
        events: Rc::clone(&events),
    };

    retire_context(&context, true, || events.borrow_mut().push("invalidate"));

    assert_eq!(
        *events.borrow(),
        ["invalidate", "focus_out", "reset", "unbind"]
    );
}

#[test]
fn retiring_an_unfocused_context_still_resets_engine_composition() {
    let events = Rc::new(RefCell::new(Vec::new()));
    let context = RecordingContext {
        events: Rc::clone(&events),
    };

    retire_context(&context, false, || events.borrow_mut().push("invalidate"));

    assert_eq!(*events.borrow(), ["invalidate", "reset", "unbind"]);
}
