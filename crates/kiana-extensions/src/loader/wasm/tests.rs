use std::time::Duration;

use super::*;

#[test]
fn instances_start_with_bounded_fuel_and_memory() {
    let engine = JsEngine::new().unwrap();
    let empty = Module::new(&ENGINE, b"\0asm\x01\0\0\0").unwrap();
    let budget = WasmBudget::from(&ExtensionCapabilities {
        memory_max_pages: u32::MAX,
        fuel: u64::MAX,
        timeout_ms: u64::MAX,
        ..Default::default()
    });
    assert_eq!(budget.timeout, Duration::from_secs(5));
    engine.with_js(|ctx| {
        let host = test_host(&engine, &ctx, budget);
        let wrapper = instantiate(&ctx, &empty, None, &host).unwrap();
        let wrapper = wrapper.borrow();
        let instance = &wrapper._data;
        let mut store = instance.store.borrow_mut();
        assert_eq!(store.get_fuel().unwrap(), 50_000_000);
        let memory =
            wasmtime::Memory::new(&mut *store, wasmtime::MemoryType::new(1, None)).unwrap();
        assert!(memory.grow(&mut *store, 1024).is_err());
        assert_eq!(memory.size(&*store), 1);
    });
}

#[test]
fn restricted_configuration_caps_memory_fuel_and_execution_time() {
    let engine = JsEngine::new().unwrap();
    let capabilities = ExtensionCapabilities {
        memory_max_pages: 1,
        fuel: 10,
        timeout_ms: 1000,
        ..Default::default()
    };
    install_with_capabilities(&engine, &capabilities).unwrap();
    let budget = WasmBudget::from(&capabilities);
    let module = Module::new(
        &ENGINE,
        r#"(module
            (memory (export "memory") 1)
            (func (export "loop") (loop br 0)))"#,
    )
    .unwrap();
    engine.with_js(|ctx| {
        let host = test_host(&engine, &ctx, budget);
        let wrapper = instantiate(&ctx, &module, None, &host).unwrap();
        let wrapper = wrapper.borrow();
        let instance = &wrapper._data;
        let mut store = instance.store.borrow_mut();
        let memory = instance.instance.get_memory(&mut *store, "memory").unwrap();
        assert!(memory.grow(&mut *store, 1).is_err());
        let run = instance
            .instance
            .get_typed_func::<(), ()>(&mut *store, "loop")
            .unwrap();
        let active = start_call(&mut store).unwrap();
        let error = run.call(&mut *store, ()).unwrap_err();
        assert_eq!(
            error.downcast_ref::<wasmtime::Trap>(),
            Some(&wasmtime::Trap::OutOfFuel)
        );
        drop(active);

        store.data_mut().budget.timeout = Duration::from_millis(2);
        let _active = start_call(&mut store).unwrap();
        store.set_fuel(u64::MAX).unwrap();
        let error = run.call(&mut *store, ()).unwrap_err();
        assert!(format!("{error:#}").contains("WebAssembly execution timed out"));
    });
}

#[test]
fn store_counts_imported_and_declared_tables_and_caps_table_size() {
    let engine = JsEngine::new().unwrap();
    let budget = WasmBudget::from(&ExtensionCapabilities {
        fuel: 1000,
        timeout_ms: 100,
        ..Default::default()
    });
    engine.with_js(|ctx| {
        let host = test_host(&engine, &ctx, budget);
        let imports: Object = ctx.eval("({m: {t: {}}})").unwrap();
        let declarations = "(table 1 funcref) ".repeat(8);
        let mixed = format!(r#"(module (import "m" "t" (table 1 funcref)) {declarations})"#);
        let large = "(module (table 65537 funcref))";
        for source in [&mixed, large] {
            let module = Module::new(&ENGINE, source).unwrap();
            assert!(instantiate(&ctx, &module, Some(&imports), &host).is_err());
            let error = take_exception(&ctx, JsErrorKind::Host);
            assert_eq!(error.name, "LinkError");
            assert_eq!(host.live_instances.get(), 0);
        }
        let eight = Module::new(&ENGINE, format!("(module {declarations})")).unwrap();
        assert!(instantiate(&ctx, &eight, None, &host).is_ok());
    });
}

fn test_host(engine: &JsEngine, ctx: &Ctx<'_>, budget: WasmBudget) -> WasmHost {
    WasmHost::new(engine, ctx, &ctx.eval(HELPERS_JS).unwrap(), budget)
}
