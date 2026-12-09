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
        let (instance, _) = instantiate(&ctx, &empty, None, budget).unwrap();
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
        let (instance, _) = instantiate(&ctx, &module, None, budget).unwrap();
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
