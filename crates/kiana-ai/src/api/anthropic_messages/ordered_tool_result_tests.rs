use super::*;

#[test]
fn image_tool_result_keeps_order_without_empty_text_blocks() {
    let image = |data: &str| {
        UserContentBlock::Image(ImageContent {
            data: data.into(),
            mime_type: "image/png".into(),
            ..Default::default()
        })
    };
    let text = |value: &str| {
        UserContentBlock::Text(crate::types::TextContent {
            text: value.into(),
            ..Default::default()
        })
    };
    let result = convert_content_blocks(&[
        image("QQ=="),
        text(""),
        text("one"),
        image("Qg=="),
        text("two"),
    ]);
    let image_only = convert_content_blocks(&[text(""), image("QQ==")]);
    assert_eq!(image_only[0]["text"], "(see attached image)");
    assert_eq!(image_only[1]["source"]["data"], "QQ==");
    assert_eq!(
        result,
        json!([
            {"type":"image", "source":{"type":"base64", "media_type":"image/png", "data":"QQ=="}},
            {"type":"text", "text":"one"},
            {"type":"image", "source":{"type":"base64", "media_type":"image/png", "data":"Qg=="}},
            {"type":"text", "text":"two"}
        ])
    );
}

#[test]
fn error_result_multiple_images_keep_position_references() {
    let text = |value: &str| {
        UserContentBlock::Text(crate::types::TextContent {
            text: value.into(),
            ..Default::default()
        })
    };
    let image = |data: &str| {
        UserContentBlock::Image(ImageContent {
            data: data.into(),
            mime_type: "image/png".into(),
            ..Default::default()
        })
    };
    let message = Message::ToolResult(ToolResultMessage {
        tool_call_id: "call-1".into(),
        tool_name: "read".into(),
        is_error: true,
        content: vec![image("QQ=="), text("one"), image("Qg=="), text("two")],
        role: Default::default(),
        details: None,
        usage: None,
        nested_calls: None,
        timestamp: 0,
        duration_ms: None,
    });
    let converted = convert_messages(&[message], false, None, None).expect("convert");
    let content = &converted.messages[0]["content"];
    assert_eq!(
        content[0]["content"],
        "[Error image 1]\none\n[Error image 2]\ntwo"
    );
    assert_eq!(
        content[1]["text"],
        "Images from the error result of tool call call-1 (read):"
    );
    assert_eq!(content[2]["text"], "[Error image 1]");
    assert_eq!(content[3]["source"]["data"], "QQ==");
    assert_eq!(content[4]["text"], "[Error image 2]");
    assert_eq!(content[5]["source"]["data"], "Qg==");
}
