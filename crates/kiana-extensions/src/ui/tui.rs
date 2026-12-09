use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use kiana_tui::tui::{Component, FocusTarget, TuiStopOptions};
use rquickjs::class::Trace;
use rquickjs::function::Opt;
use rquickjs::{Array, Class, Ctx, Exception, Function, JsLifetime, Object, Value};

use crate::engine::EngineResult;

use super::adapter::{
    self, JsComponent, JsEngineSlot, drop_ref, load_ref, store_ref, with_active_ctx,
};
use super::overlay::{JsOverlayHandle, overlay_options_from_js};
use super::terminal::{BridgeTerminal, JsTerminal};
use super::values::opt_value;

// ===========================================================================
// TUI 代理
// ===========================================================================

/// 从宿主 TUI 取回终端句柄（TS `TuiBase.terminal` 是公开字段）。
///
/// `Tui` trait 没有终端访问器（`tui.rs` 是 §4.9 的冻结契约），具体渲染器
/// （[`kiana_tui::TuiMainScreen`] / [`kiana_tui::TuiAltScreen`]）用 `Component::as_any` 暴露自身；
/// 未知宿主返回 `None`（调用方退回静态尺寸的 [`BridgeTerminal`]）。
pub(super) fn host_terminal(
    tui: &Arc<kiana_tui::tui::ExtensionTui>,
) -> Option<Rc<RefCell<Box<dyn kiana_tui::Terminal>>>> {
    tui.read(|tui| {
        let any = tui.as_any()?;
        if let Some(main) = any.downcast_ref::<kiana_tui::TuiMainScreen>() {
            return Some(Rc::clone(main.terminal()));
        }
        if let Some(alt) = any.downcast_ref::<kiana_tui::TuiAltScreen>() {
            return Some(Rc::clone(alt.terminal()));
        }
        None
    })
    .flatten()
}

/// 通过 `tui.addChild` 挂上去的子项记录。
struct AddedChild {
    /// JS 对象的引用 id。
    reference: u64,
    /// 组件在堆上的数据地址（`Box` 移动不改变它），`removeChild` 用它找回挂载项。
    address: usize,
}

/// `factory(tui, …)` 收到的 TUI 代理对象（`tui.ts:464–493` 的运行期面）。
///
/// 把 `Arc<kiana_tui::tui::ExtensionTui>` 转成 JS 可见的方法面：渲染/停止、overlay 句柄、焦点、子组件增删、终端。
/// 工厂闭包是 `Send + Sync`、不持有引擎，因此代理只持有 TUI；`terminal` 首次读取时构造并
/// 缓存 `JsTerminal`（Drop 时只登记引用清理）。
///
/// `addChild` 记录 `(引用 id, 组件堆地址)`：`removeChild` 用对象身份找引用、用堆地址在 TUI
/// 的子项里定位（备用屏会把子项包进共享代理，因此还要在子树里递归查找）。
#[derive(Trace, JsLifetime)]
#[rquickjs::class(rename = "TUIProxy")]
pub struct JsTui {
    #[qjs(skip_trace)]
    inner: Option<Arc<kiana_tui::tui::ExtensionTui>>,
    #[qjs(skip_trace)]
    added: RefCell<Vec<AddedChild>>,
    /// `tui.terminal` 的 JS 实例引用（同一代理重复读取返回同一对象）。
    #[qjs(skip_trace)]
    terminal_ref: RefCell<Option<u64>>,
}

impl Drop for JsTui {
    fn drop(&mut self) {
        // `tui.terminal` 的实例缓存在 `__kiana_refs` 里；代理被 GC 时释放它（`JsTerminal`
        // 没有 `dispose`，延迟清理只做 drop_ref）。
        if let Some(reference) = self.terminal_ref.get_mut().take() {
            adapter::schedule_disposal(reference);
        }
        // `added` 里的组件引用由对应 `JsComponent` 的 Drop 释放（组件随 TUI 树销毁）；
        // 空代理（`new TUIProxy()`）没有组件包装，`addChild` 记录的引用没有释放路径。
    }
}

impl JsTui {
    /// 从 `Arc<kiana_tui::tui::ExtensionTui>` 构造。
    ///
    /// 同时把它登记为 `LAST_TUI`（弱引用）：宿主 `onHandle` 回调拿到的 overlay 句柄没有
    /// TUI 引用，`unfocus({ target })` 解析组件对象时靠这个最近值回退。
    pub fn from_tui(tui: Arc<kiana_tui::tui::ExtensionTui>) -> Self {
        // 记下最近的宿主 TUI：`onHandle` 收到的 overlay 句柄没有 TUI 引用，
        // `unfocus({target})` 解析组件对象时用它回退。
        LAST_TUI.with(|slot| *slot.borrow_mut() = Some(Arc::downgrade(&tui)));
        JsTui {
            inner: Some(tui),
            added: RefCell::new(Vec::new()),
            terminal_ref: RefCell::new(None),
        }
    }

    /// 内部 TUI。
    pub(super) fn tui(&self) -> Option<&Arc<kiana_tui::tui::ExtensionTui>> {
        self.inner.as_ref()
    }
}

#[rquickjs::methods]
impl JsTui {
    /// 原生构造器不对外开放（工厂提供实例）；`new TUIProxy()` 返回空代理。
    #[qjs(constructor)]
    fn new() -> EngineResult<Self> {
        Ok(JsTui {
            inner: None,
            added: RefCell::new(Vec::new()),
            terminal_ref: RefCell::new(None),
        })
    }

    /// `requestRender(force = false)`。
    #[qjs(rename = "requestRender")]
    fn request_render(&self, force: Option<bool>) {
        if let Some(tui) = self.tui() {
            tui.update(move |tui| tui.request_render(force.unwrap_or(false)));
        }
    }

    /// `renderNow(force = false)`。
    ///
    /// 同步渲染会调用挂载树里的 JS 组件 `render`，因此必须复用当前事务（§2.2）。
    #[qjs(rename = "renderNow")]
    fn render_now(&self, ctx: Ctx<'_>, force: Option<bool>) {
        with_active_ctx(ctx.clone(), || {
            if let Some(tui) = self.tui() {
                tui.update(move |tui| tui.render_now(force.unwrap_or(false)));
            }
        })
    }

    /// `start()`。
    #[qjs(rename = "start")]
    fn start(&self, ctx: Ctx<'_>) {
        with_active_ctx(ctx.clone(), || {
            if let Some(tui) = self.tui() {
                tui.update(move |tui| tui.start());
            }
        })
    }

    /// `stop()`。
    #[qjs(rename = "stop")]
    fn stop(&self, ctx: Ctx<'_>) {
        with_active_ctx(ctx.clone(), || {
            if let Some(tui) = self.tui() {
                tui.update(move |tui| {
                    tui.stop(TuiStopOptions {
                        preserve_screen: false,
                    })
                });
            }
        })
    }

    /// `hideOverlay()`。
    #[qjs(rename = "hideOverlay")]
    fn hide_overlay(&self) {
        if let Some(tui) = self.tui() {
            tui.update(move |tui| tui.hide_overlay());
        }
    }

    /// `addChild(component)`。
    ///
    /// 代理没有内部 TUI（`new TUIProxy()`）时只记录引用，不实际挂载；`getChildComponents()`
    /// 仍然返回它。
    #[qjs(rename = "addChild")]
    fn add_child<'js>(&self, ctx: Ctx<'js>, component: Value<'js>) -> EngineResult<()> {
        with_active_ctx(ctx.clone(), || {
            let Some(object) = component.as_object() else {
                return Err(Exception::throw_message(&ctx, "component is not an object"));
            };
            let reference = store_ref(&ctx, object.clone().into_value())?;
            let Some(engine) = JsEngineSlot::current() else {
                drop_ref(&ctx, reference);
                return Err(Exception::throw_message(
                    &ctx,
                    "Cannot add a component: the extension runtime is not available",
                ));
            };
            let Some(tui) = self.tui() else {
                self.added.borrow_mut().push(AddedChild {
                    reference,
                    address: 0,
                });
                return Ok(());
            };
            let child: Box<dyn Component> = Box::new(JsComponent::from_ref(&engine, reference));
            // `Box` 移进 `Vec<Box<dyn Component>>` 不改变堆地址；`removeChild` 按它找回挂载项。
            let address = child.as_ref() as *const dyn Component as *const () as usize;
            tui.update(move |tui| tui.add_child(child));
            self.added
                .borrow_mut()
                .push(AddedChild { reference, address });
            Ok(())
        })
    }

    /// `removeChild(component)`。
    ///
    /// TS 的 `Container.removeChild` 按对象引用找到挂载项并 `splice`，不调用 `dispose()`
    /// （`tui.ts:370-377`）。Rust 侧按 addChild 时记录的堆地址找回顶层子项并移除；
    /// 组件的 `JsComponent` 包装被 `detach()`，因此不会误调 JS `dispose()`，引用表项由
    /// 代理释放。若被移除的子树正持有焦点，焦点清空（TS 保留对已移除组件的引用，
    /// Rust 的索引目标无法表达这一点）。
    #[qjs(rename = "removeChild")]
    fn remove_child<'js>(&self, ctx: Ctx<'js>, component: Value<'js>) -> EngineResult<()> {
        with_active_ctx(ctx.clone(), || {
            let Some(object) = component.as_object().cloned() else {
                return Ok(());
            };
            let references: Vec<u64> = self
                .added
                .borrow()
                .iter()
                .map(|entry| entry.reference)
                .collect();
            let mut matched = None;
            for reference in references {
                if load_ref(&ctx, reference)
                    .ok()
                    .and_then(|value| value.as_object().cloned())
                    .is_some_and(|candidate| candidate == object)
                {
                    matched = Some(reference);
                    break;
                }
            }
            let Some(reference) = matched else {
                return Ok(());
            };
            let entry = {
                let mut added = self.added.borrow_mut();
                added
                    .iter()
                    .position(|entry| entry.reference == reference)
                    .map(|index| added.remove(index))
            };
            let Some(entry) = entry else {
                return Ok(());
            };
            if let Some(tui) = self.tui() {
                tui.update(move |tui| {
                    let mut index = None;
                    tui.with_children(&mut |children| {
                        let Some(found) = children.iter().position(|child| {
                            child.as_ref() as *const dyn Component as *const () as usize
                                == entry.address
                                || subtree_contains(child.as_ref(), entry.address)
                        }) else {
                            return;
                        };
                        // 先就地 `detach()`：组件从树里摘下后 Drop 不再误调 JS `dispose()`（TS 的
                        // `Container.removeChild` 只是 splice）。备用屏会把子项包进共享代理，
                        // 因此沿容器子项下钻（代理会透传遍历）。
                        detach_js_components(children[found].as_mut());
                        index = Some(found);
                    });
                    if let Some(index) = index {
                        tui.remove_child_at(index);
                    }
                });
            }
            drop_ref(&ctx, reference);
            Ok(())
        })
    }

    /// `showOverlay(component, options = {})`。
    #[qjs(rename = "showOverlay")]
    fn show_overlay<'js>(
        &self,
        ctx: Ctx<'js>,
        component: Value<'js>,
        options: Opt<Value<'js>>,
    ) -> EngineResult<Value<'js>> {
        with_active_ctx(ctx.clone(), || {
            let Some(object) = component.as_object() else {
                return Err(Exception::throw_message(&ctx, "component is not an object"));
            };
            let reference = store_ref(&ctx, object.clone().into_value())?;
            let Some(engine) = JsEngineSlot::current() else {
                drop_ref(&ctx, reference);
                return Err(Exception::throw_message(
                    &ctx,
                    "Cannot show an overlay: the extension runtime is not available",
                ));
            };
            let options_object = opt_value(&options)
                .as_ref()
                .and_then(|value| value.as_object())
                .cloned();
            let overlay_options = overlay_options_from_js(&ctx, options_object.as_ref())?;
            let Some(tui) = self.tui() else {
                return Ok(Value::new_undefined(ctx.clone()));
            };
            let child: Box<dyn Component> = Box::new(JsComponent::from_ref(&engine, reference));
            let handle = tui
                .try_update(|tui| tui.show_overlay(child, overlay_options))
                .ok_or_else(|| Exception::throw_message(&ctx, "renderer is busy"))?;
            let instance = Class::instance(
                ctx.clone(),
                JsOverlayHandle {
                    inner: RefCell::new(Some(handle)),
                    tui: Some(Arc::clone(tui)),
                },
            )?;
            Ok(instance.into_value())
        })
    }

    /// `hasOverlay()`。
    #[qjs(rename = "hasOverlay")]
    fn has_overlay(&self) -> bool {
        self.tui()
            .and_then(|tui| tui.read(|tui| tui.has_overlay()))
            .unwrap_or(false)
    }

    /// `setFocus(component | undefined)`。
    ///
    /// TS 按组件引用设置焦点（`tui.ts:621-623`）；Rust 的 [`FocusTarget`] 是树内下标，
    /// 因此按 `containsComponent` 语义在挂载树里找到该对象（JS `Container.children` 递归），
    /// 再聚焦包含它的组件路径。找不到时保持当前焦点不变。
    #[qjs(rename = "setFocus")]
    fn set_focus<'js>(&self, ctx: Ctx<'js>, component: Opt<Value<'js>>) -> EngineResult<()> {
        with_active_ctx(ctx.clone(), || {
            let Some(tui) = self.tui() else {
                return Ok(());
            };
            let Some(value) = opt_value(&component) else {
                tui.update(move |tui| tui.set_focus(None));
                return Ok(());
            };
            let Some(object) = value.as_object().cloned() else {
                return Ok(());
            };
            let target = resolve_component_focus_target(tui, &ctx, &object)?;
            if let Some(target) = target {
                tui.update(move |tui| tui.set_focus(Some(target)));
            }
            Ok(())
        })
    }

    /// `getChildComponents()`。
    #[qjs(rename = "getChildComponents")]
    fn get_child_components<'js>(&self, ctx: Ctx<'js>) -> EngineResult<Array<'js>> {
        with_active_ctx(ctx.clone(), || {
            let array = Array::new(ctx.clone())?;
            for (index, entry) in self.added.borrow().iter().enumerate() {
                array.set(index, load_ref(&ctx, entry.reference)?)?;
            }
            Ok(array)
        })
    }

    /// `terminal`：宿主终端（TS `TuiBase.terminal` 是公开字段；`rows`/`columns` 实时）。
    #[qjs(get, rename = "terminal")]
    fn terminal<'js>(&self, ctx: Ctx<'js>) -> EngineResult<Value<'js>> {
        with_active_ctx(ctx.clone(), || {
            if let Some(reference) = *self.terminal_ref.borrow()
                && let Ok(value) = load_ref(&ctx, reference)
                && !value.is_undefined()
            {
                return Ok(value);
            }
            let terminal = self.tui().and_then(host_terminal).unwrap_or_else(|| {
                Rc::new(RefCell::new(
                    Box::new(BridgeTerminal) as Box<dyn kiana_tui::Terminal>
                ))
            });
            let instance = Class::instance(ctx.clone(), JsTerminal::from_terminal(terminal))?;
            let value = instance.into_value();
            let reference = store_ref(&ctx, value.clone())?;
            *self.terminal_ref.borrow_mut() = Some(reference);
            Ok(value)
        })
    }
}

/// 挂载树里的 JS 组件：`(从顶层子项开始的下标路径, 引用 id)`。
fn collect_component_refs(
    component: &dyn Component,
    path: &mut Vec<usize>,
    out: &mut Vec<(Vec<usize>, u64)>,
) {
    if let Some(js) = component
        .as_any()
        .and_then(|any| any.downcast_ref::<JsComponent>())
    {
        out.push((path.clone(), js.reference()));
        return;
    }
    let mut index = 0usize;
    component.for_each_container_child(&mut |child| {
        path.push(index);
        collect_component_refs(child, path, out);
        path.pop();
        index += 1;
        true
    });
}

/// 把 JS 组件对象解析成 [`FocusTarget`]：先在挂载树里找精确匹配，再按 TS
/// `containsComponent` 的容器包含关系回退到包含它的挂载组件。
///
/// `tui.setFocus(component)` 与 `overlayHandle.unfocus({ target })` 共用
/// （`tui.ts:621-623、836-841`）。
pub(super) fn resolve_component_focus_target<'js>(
    tui: &Arc<kiana_tui::tui::ExtensionTui>,
    ctx: &Ctx<'js>,
    object: &Object<'js>,
) -> EngineResult<Option<FocusTarget>> {
    // 收集挂载树里的 JS 组件（下标路径 + 引用 id），期间不做 JS 调用。
    let mut mounted: Vec<(Vec<usize>, u64)> = Vec::new();
    tui.try_update(|tui| {
        let len = tui.children_len();
        for index in 0..len {
            let mut path = vec![index];
            tui.with_children(&mut |children| {
                if let Some(child) = children.get(index) {
                    collect_component_refs(child.as_ref(), &mut path, &mut mounted);
                }
            });
        }
    });
    let mut exact = None;
    let mut containing = None;
    for (path, reference) in &mounted {
        let Some(candidate) = load_ref(ctx, *reference)
            .ok()
            .and_then(|value| value.as_object().cloned())
        else {
            continue;
        };
        if candidate == *object {
            exact = Some(path.clone());
            break;
        }
        if containing.is_none() && contains_component_js(ctx, &candidate, object)? {
            containing = Some(path.clone());
        }
    }
    let Some(path) = exact.or(containing) else {
        return Ok(None);
    };
    Ok(Some(if path.len() == 1 {
        FocusTarget::Component { index: path[0] }
    } else {
        FocusTarget::Path {
            path: kiana_tui::tui::FocusPath::new(&path).unwrap_or_default(),
        }
    }))
}

thread_local! {
    /// 最近构造过代理的宿主 TUI（`Weak`，不延长生命周期）。
    ///
    /// `overlayHandle.unfocus({ target })` 的句柄可能来自宿主 `onHandle` 回调（只有
    /// `Box<dyn OverlayHandle>`，没有 TUI 引用）；解析组件对象为 [`FocusTarget`] 时需要
    /// 当前 TUI。单线程运行时只有一个活动 TUI，这里按“最近一个”回退。
    static LAST_TUI: RefCell<Option<std::sync::Weak<kiana_tui::tui::ExtensionTui>>> = const { RefCell::new(None) };
}

/// 最近的宿主 TUI（见 [`LAST_TUI`]）。
pub(super) fn last_tui() -> Option<Arc<kiana_tui::tui::ExtensionTui>> {
    LAST_TUI
        .try_with(|slot| slot.borrow().as_ref().and_then(std::sync::Weak::upgrade))
        .ok()
        .flatten()
}

/// 子树里是否包含挂载在 `address` 的组件（备用屏把子项包进共享代理）。
fn subtree_contains(component: &dyn Component, address: usize) -> bool {
    if component as *const dyn Component as *const () as usize == address {
        return true;
    }
    let mut found = false;
    component.for_each_container_child(&mut |child| {
        if subtree_contains(child, address) {
            found = true;
            false
        } else {
            true
        }
    });
    found
}

/// 把子树里的 [`JsComponent`] 标记为“已摘除”（释放引用所有权，但**不**调用 JS `dispose()`）。
fn detach_js_components(component: &mut (dyn Component + 'static)) {
    if let Some(js) = component
        .as_any_mut()
        .and_then(|any| any.downcast_mut::<JsComponent>())
    {
        js.detach();
        return;
    }
    component.for_each_container_child_mut(&mut |child| {
        detach_js_components(child);
        true
    });
}

/// TS `containsComponent(root, target)`：JS `Container.children` 递归（`__kiana_contains_component`）。
fn contains_component_js<'js>(
    ctx: &Ctx<'js>,
    root: &Object<'js>,
    target: &Object<'js>,
) -> EngineResult<bool> {
    let helper: Option<Function> = ctx.globals().get("__kiana_contains_component")?;
    match helper {
        Some(helper) => Ok(helper.call((root.clone(), target.clone()))?),
        None => Ok(false),
    }
}
