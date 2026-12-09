use super::super::client::{LlamaModelMeta, LlamaModelStatusInfo};
use super::*;

#[test]
fn model_descriptions_show_available_status_and_metadata() {
    let mut model = LlamaModelInfo {
        id: "model".to_string(),
        status: LlamaModelStatusInfo {
            value: "loaded".to_string(),
            ..Default::default()
        },
        meta: Some(LlamaModelMeta {
            n_ctx: Some(32768.0),
            size: Some(4.0 * 1024.0_f64.powi(3)),
            ftype: Some("Q4_K_M".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };
    assert_eq!(
        model_description(&model),
        "loaded · 4.00 GiB · Q4_K_M · 33k context"
    );
    model.status.value = "sleeping".to_string();
    assert_eq!(
        model_description(&model),
        "sleeping · 4.00 GiB · Q4_K_M · 33k context"
    );
    model.status.value = "unloaded".to_string();
    assert_eq!(model_description(&model), "unloaded · 4.00 GiB · Q4_K_M");
    model.meta = None;
    assert_eq!(model_description(&model), "unloaded");
}
