use std::time::Duration;

use super::*;

#[tokio::test(flavor = "current_thread")]
async fn late_reload_failure_preserves_cache_slots_and_background_driver() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let mut host = ExtensionHost::new().unwrap();
            let old = Rc::clone(host.engine());
            let old_generation = host.generation().clone();
            let cache_token = loader::factory_cache::use_extension_cache_cwd(".");
            loader::factory_cache::put_cached(Some(&cache_token), "fixture", Rc::new(42_u32));
            old.with_js(|ctx| {
                ctx.eval::<(), _>("globalThis.ticks = 0; setTimeout(() => { ticks++; }, 5);")
            })
            .unwrap();

            let failed = host.reload_with_validator(|candidate| {
                assert!(candidate.is_ready());
                Err(rquickjs::Error::new_loading_message(
                    "candidate",
                    "validation failed",
                ))
            });
            assert!(failed.is_err());
            assert!(Rc::ptr_eq(&old, host.engine()));
            assert!(Rc::ptr_eq(
                &old,
                &ui::adapter::JsEngineSlot::current().unwrap()
            ));
            assert_eq!(
                *loader::factory_cache::get_cached::<u32>(Some(&cache_token), "fixture").unwrap(),
                42
            );
            tokio::time::timeout(Duration::from_secs(2), async {
                loop {
                    if old.with_js(|ctx| ctx.eval::<i32, _>("ticks")).unwrap() == 1 {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("old timer must still fire");

            old.with_js(|ctx| ctx.eval::<(), _>("setTimeout(() => { ticks++; }, 60_000);"))
                .unwrap();
            assert!(old.next_timer_deadline().is_some());
            host.reload().unwrap();
            assert!(old.shutdown_token().is_cancelled());
            assert!(old.next_timer_deadline().is_none());
            assert!(Rc::ptr_eq(&old, old_generation.engine()));
            assert!(!loader::factory_cache::is_current_cache_token(Some(
                &cache_token
            )));
            assert!(Rc::ptr_eq(
                host.engine(),
                &ui::adapter::JsEngineSlot::current().unwrap()
            ));
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn idle_driver_pumps_timers_jobs_and_errors() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let host = ExtensionHost::new().unwrap();
            let engine = host.engine();
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
            crate::generation_driver::set_error_listener(engine, std::sync::Arc::new(move |error| {
                let _ = tx.send(error);
            }));
            // Let the driver park before queueing a standalone Promise job.
            tokio::time::sleep(Duration::from_millis(1)).await;
            engine.with_js(|ctx| ctx.eval::<(), _>(
                "Promise.resolve().then(() => { globalThis.jobRan = true; }); void 0;"
            )).unwrap();
            tokio::time::timeout(Duration::from_secs(2), async {
                loop {
                    if engine.with_js(|ctx| ctx.eval::<bool, _>("globalThis.jobRan === true")).unwrap() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            }).await.expect("standalone Promise job must wake the driver");
            engine.with_js(|ctx| ctx.eval::<(), _>(
                "setTimeout(() => { globalThis.ran = true; Promise.reject(new Error('idle rejection')); }, 5);"
            )).unwrap();
            let report = tokio::time::timeout(Duration::from_secs(2), rx.recv())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(report.event, "unhandledRejection");
            assert_eq!(report.error, "idle rejection");
            assert!(engine.with_js(|ctx| ctx.eval::<bool, _>("ran")).unwrap());
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn module_graph_uses_factory_budget_and_rejects_outside_import() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let _host = ExtensionHost::new().unwrap();
            let temp = tempfile::tempdir().unwrap();
            let outside = temp.path().join("outside.json");
            let inside = temp.path().join("extension");
            std::fs::create_dir(&inside).unwrap();
            std::fs::write(&outside, "{}").unwrap();
            let mut dependency = String::from("export const delay: number = 160;\n");
            for index in 0..8000 {
                use std::fmt::Write;
                writeln!(dependency, "type Fixture{index} = {{ value: number }};").unwrap();
            }
            std::fs::write(inside.join("dep.ts"), dependency).unwrap();
            std::fs::write(
                inside.join("valid.ts"),
                r#"
                import { delay } from './dep.ts';
                const start = Date.now();
                while (Date.now() - start < delay) {}
                export default function () {}
            "#,
            )
            .unwrap();
            std::fs::write(
                inside.join("blocked.ts"),
                r#"
                import outside from '../outside.json';
                export default function () { return outside; }
            "#,
            )
            .unwrap();
            let loaded = loader::load_extensions(
                &["valid.ts".into(), "blocked.ts".into()],
                inside.to_str().unwrap(),
                None,
                None,
            )
            .await;
            assert_eq!(loaded.extensions.len(), 1, "{:?}", loaded.errors);
            assert_eq!(loaded.errors.len(), 1);
            assert!(
                loaded.errors[0].error.contains("capability denied"),
                "{:?}",
                loaded.errors
            );
        })
        .await;
}
