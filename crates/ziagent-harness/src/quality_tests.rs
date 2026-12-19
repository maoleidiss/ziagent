use super::*;
use serde_json::json;

#[test]
fn non_chain_promise_all_aggregates_tool_counts() {
    let args = json!({"code": "const [a,b,c] = await Promise.all([tools.readRaw({path:'a'}), tools.readRaw({path:'b'}), tools.search({pattern:'x'}), skills.memory({query:'q'})]);"});
    let steps = extract_ptc_steps(&args, None, false);
    assert_eq!(steps.len(), 3);
    assert_eq!(
        (steps[0].name.as_str(), steps[0].count, steps[0].status.as_str()),
        ("readRaw", 2, "running")
    );
    assert_eq!((steps[1].name.as_str(), steps[1].count), ("search", 1));
    assert_eq!((steps[2].name.as_str(), steps[2].count), ("memory", 1));
}

#[test]
fn chain_steps_keep_names_and_settle_failed() {
    let args = json!({"code": "await chain([{name:'scan', tool:'search'}, {name:'read', tool:'read'}])"});
    let running = extract_ptc_steps(&args, None, false);
    assert_eq!(
        running.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
        ["scan", "read"]
    );
    let settled = extract_ptc_steps(&args, Some("{\"failed_step\":\"read\"}"), true);
    assert_eq!(settled[0].status, "done");
    assert_eq!(settled[1].status, "failed");
    assert!(settled.iter().all(|s| s.count == 1));
}

#[test]
fn content_style_defaults_to_product_and_parses_aliases() {
    assert_eq!(ContentStyle::default(), ContentStyle::Product);
    assert_eq!(ContentStyle::parse("product"), Some(ContentStyle::Product));
    assert_eq!(ContentStyle::parse(" TECHNICAL "), Some(ContentStyle::Technical));
    assert_eq!(ContentStyle::parse("tech"), Some(ContentStyle::Technical));
    assert_eq!(ContentStyle::parse("other"), None);
    assert_eq!(ContentStyle::Product.as_str(), "product");
    assert_eq!(ContentStyle::Technical.as_str(), "technical");
}

#[test]
fn runtime_counts_override_static_sites() {
    // 代码里只有一个 readRaw 调用点（循环内），运行时真实执行 40 次 read + 2 次 search：
    // 呈现必须按真实次数（40/2），不能按静态调用点显示 1 次。
    let args = json!({"code": "for (const f of files) { results.push(await tools.readRaw({path:f})); }"});
    let result = "{\"script\":{\"calls\":42,\"failed_calls\":0,\"tool_calls\":{\"read\":40,\"search\":2}}}";
    let steps = extract_ptc_steps(&args, Some(result), false);
    let total: u32 = steps.iter().map(|s| s.count).sum();
    assert_eq!(total, 42);
    assert_eq!(steps.iter().find(|s| s.name == "readRaw").map(|s| s.count), Some(40));
    assert_eq!(steps.iter().find(|s| s.name == "search").map(|s| s.count), Some(2));
}

#[test]
fn runtime_total_scales_static_counts() {
    let args = json!({"code": "await Promise.all([tools.readRaw({path:'a'}), tools.search({pattern:'x'})]);"});
    let steps = extract_ptc_steps(&args, Some("{\"calls\":10}"), false);
    assert_eq!(steps.iter().map(|s| s.count).sum::<u32>(), 10);
}

#[test]
fn runtime_edit_counts_land_on_edit_steps() {
    // PTC 内部 edit/write 按真实执行次数计入对应子步（活动行据此汇总为「修改 N」）。
    let args = json!({"code": "await Promise.all([tools.edit({path:'a.rs', edits:[{old_text:'x', new_text:'y'}]}), tools.write({path:'b.txt', content:'hi'}), tools.readRaw({path:'c.rs'})]);"});
    let result = "{\"script\":{\"calls\":6,\"tool_calls\":{\"edit\":3,\"write\":2,\"read\":1}}}";
    let steps = extract_ptc_steps(&args, Some(result), false);
    assert_eq!(steps.iter().find(|s| s.name == "edit").map(|s| s.count), Some(3));
    assert_eq!(steps.iter().find(|s| s.name == "write").map(|s| s.count), Some(2));
    assert_eq!(steps.iter().find(|s| s.name == "readRaw").map(|s| s.count), Some(1));
    assert_eq!(steps.iter().map(|s| s.count).sum::<u32>(), 6);
}

#[test]
fn display_name_folds_script_sugar_aliases() {
    // 用户看到的子步名折叠成常驻工具：readRaw/readJson → read、bashSafe → bash。
    assert_eq!(ptc_display_name("readRaw"), "read");
    assert_eq!(ptc_display_name("readJson"), "read");
    assert_eq!(ptc_display_name("bashSafe"), "bash");
    assert_eq!(ptc_display_name("readArtifact"), "artifact");
    assert_eq!(ptc_display_name("safeFetch"), "web_fetch");
    assert_eq!(ptc_display_name("search"), "search");
    // 内部诊断名保持不变，避免丢失「脚本用了 raw 变体」这一信息。
    let args = json!({"code": "await Promise.all([tools.readRaw({path:'a'}), tools.readRaw({path:'b'})]);"});
    let steps = extract_ptc_steps(&args, None, false);
    assert_eq!(steps[0].name, "readRaw");
    assert_eq!(ptc_display_name(&steps[0].name), "read");
}

#[test]
fn truncated_display_json_still_counts_runtime_subcalls() {
    // 展示层把头尾裁剪到 16 KiB 后整段 JSON 不再合法，但尾部仍带 script.tool_calls：
    // 呈现必须按真实执行次数（11 读 + 22 搜 = 33），不能退化成截断代码里的静态调用点个数。
    let args = json!({"code": "const qs=[...]; // clipped head"});
    // 真实截断是头 10 KiB + 省略标记 + 尾 5 KiB 的任意拼接，整段 JSON 不合法；
    // 但尾部保留了 script 记录的 tool_calls 计数表。
    let raw = format!(
        r#"{{"output":["unterminated-head {}
… [展示层已省略 12345 B，完整原文保留于模型上下文与磁盘产物] …
"],"script":{{"id":"s","status":"completed","calls":33,"tool_calls":{{"read":11,"search":22}}}}}}"#,
        "x".repeat(4000)
    );
    assert!(serde_json::from_str::<Value>(&raw).is_err(), "fixture must be truncated JSON");
    let steps = extract_ptc_steps(&args, Some(&raw), false);
    let total: u32 = steps.iter().map(|s| s.count).sum();
    assert_eq!(total, 33, "steps: {steps:?}");
    assert_eq!(steps.iter().find(|s| s.name == "search").map(|s| s.count), Some(22));
    assert_eq!(steps.iter().find(|s| s.name == "read").map(|s| s.count), Some(11));
}

#[test]
fn no_tool_calls_yields_no_steps() {
    let args = json!({"code": "return 1 + 1;"});
    assert!(extract_ptc_steps(&args, None, false).is_empty());
}
