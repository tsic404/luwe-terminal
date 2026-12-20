pub trait ImeContext {
    fn focus_out(&self);
    fn reset(&self);
    fn unbind(&self);
}

/// Retires an input-method context in an order that keeps stale composition
/// from surviving into the next context bound to the same engine.
pub fn retire_context<C: ImeContext>(
    context: &C,
    focused: bool,
    invalidate_session: impl FnOnce(),
) {
    invalidate_session();
    if focused {
        context.focus_out();
    }
    context.reset();
    context.unbind();
}
