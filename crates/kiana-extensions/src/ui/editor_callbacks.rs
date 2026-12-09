use std::cell::RefCell;
use std::rc::Rc;

use rquickjs::{Ctx, Value};

use super::adapter::{JsArg, call_ref, load_ref, store_ref};

/// `Editor` 的 JS 回调槽。
#[derive(Clone)]
pub(super) struct EditorCallbacks {
    pub(super) submit: Rc<RefCell<Option<u64>>>,
    pub(super) change: Rc<RefCell<Option<u64>>>,
    pub(super) border: Rc<RefCell<Option<u64>>>,
    this: Rc<std::cell::Cell<u64>>,
    pub(super) pending_submit: Rc<RefCell<Option<String>>>,
    pub(super) pending_change: Rc<RefCell<Option<String>>>,
}

impl EditorCallbacks {
    pub(super) fn new() -> Self {
        EditorCallbacks {
            submit: Rc::new(RefCell::new(None)),
            change: Rc::new(RefCell::new(None)),
            border: Rc::new(RefCell::new(None)),
            this: Rc::new(std::cell::Cell::new(0)),
            pending_submit: Rc::new(RefCell::new(None)),
            pending_change: Rc::new(RefCell::new(None)),
        }
    }

    /// 记住 `this`（同一个编辑器实例终生不变）。
    pub(super) fn remember_this<'js>(&self, ctx: &Ctx<'js>, this: &Value<'js>) {
        if self.this.get() != 0 {
            return;
        }
        if let Some(object) = this.as_object()
            && let Ok(reference) = store_ref(ctx, object.clone().into_value())
        {
            self.this.set(reference);
        }
    }

    /// 派发 `onChange` / `onSubmit`（在 `Editor` 借用释放之后）。
    pub(super) fn drain(&self, ctx: &Ctx<'_>) {
        let receiver = if self.this.get() == 0 {
            None
        } else {
            load_ref(ctx, self.this.get())
                .ok()
                .and_then(|value| value.as_object().cloned())
        };
        if let Some(text) = self.pending_change.borrow_mut().take() {
            let reference = *self.change.borrow();
            if let Some(reference) = reference {
                let _ = call_ref::<Value>(
                    ctx,
                    reference,
                    receiver.clone().map(|object| object.into_value()),
                    &[JsArg::String(text)],
                );
            }
        }
        if let Some(text) = self.pending_submit.borrow_mut().take() {
            let reference = *self.submit.borrow();
            if let Some(reference) = reference {
                let _ = call_ref::<Value>(
                    ctx,
                    reference,
                    receiver.map(|object| object.into_value()),
                    &[JsArg::String(text)],
                );
            }
        }
    }
}
