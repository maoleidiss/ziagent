use std::path::{Path, PathBuf};

use ziagent_core::tool::{Tool, ToolContext, ToolErrorKind};

use crate::edit::{Edit, EditArgs, Replacement};
use crate::fs::{link_new, publish, write_atomic_if, write_new};
use crate::read::{Read, ReadArgs};
use crate::workspace::{Local, Root, Workspace};
use crate::{Seen, Write, WriteArgs};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ziagent-tools-{name}-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(dir.join("real")).ok();
    crate::fs::real_path(&dir)
}

fn read_baseline(edit: &Edit, path: &str) {
    let read = Read { root: edit.root.clone(), seen: edit.seen.clone(), blobs_dir: None };
    futures::executor::block_on(read.call(&mut ToolContext::new(), ReadArgs::new(path))).expect("read baseline");
}

#[test]
fn fs_confinement_crlf_bom_and_edit_toctou_guards() {
    let dir = scratch("confine");
    let base = dir.join("real");
    std::fs::write(dir.join("outside.txt"), "secret\n").unwrap();
    let root = Root { base: Some(base), confine: true, ..Root::default() };
    let read = Read { root: root.clone(), seen: Seen::default(), blobs_dir: None };
    let write = Write { root, ..Default::default() };

    let outside = dir.join("outside.txt").to_string_lossy().into_owned();
    for path in ["../outside.txt", outside.as_str()] {
        assert_eq!(
            futures::executor::block_on(read.call(&mut ToolContext::new(), ReadArgs::new(path))).err().map(|e| e.kind()),
            Some(ToolErrorKind::PermissionDenied)
        );
    }
    assert!(futures::executor::block_on(write.call(&mut ToolContext::new(), WriteArgs::new("../new.txt", "x"))).is_err());
    assert!(!dir.join("new.txt").exists());

    let p_a = dir.join("a.txt");
    let raced = publish(&p_a, b"model\n", |tmp, tgt| {
        std::fs::write(tgt, "user\n")?;
        link_new(tmp, tgt)
    });
    assert_eq!(raced.map_err(|e| e.kind()), Err(std::io::ErrorKind::AlreadyExists));
    assert!(write_new(&dir.join("b.txt"), b"new\n").is_ok());
    assert!(matches!(write_atomic_if(&p_a, b"model\n", || Ok(false)), Ok(false)));
    assert_eq!(Local.join(Path::new("/project"), Path::new("~bob/x")), Path::new("/project").join("~bob/x"));

    // Read-before-edit, stale-file TOCTOU rejection, and BOM+CRLF preservation
    let edit = Edit::default();
    let base_p = dir.join("baseline.txt");
    std::fs::write(&base_p, "old text\n").unwrap();
    let run = || futures::executor::block_on(edit.call(&mut ToolContext::new(), EditArgs::new(base_p.to_string_lossy(), [Replacement::new("old", "new")])));
    assert!(run().unwrap_err().to_string().contains("read the file"));
    read_baseline(&edit, &base_p.to_string_lossy());
    std::fs::write(&base_p, "old text\nuser addition\n").unwrap();
    assert!(run().unwrap_err().to_string().contains("changed since last read"));
    read_baseline(&edit, &base_p.to_string_lossy());
    run().unwrap();
    assert_eq!(std::fs::read_to_string(&base_p).unwrap(), "new text\nuser addition\n");

    let bom_p = dir.join("bom.txt");
    std::fs::write(&bom_p, "\u{feff}let a = \u{201c}x\u{201d};  \r\nlet b = 2;\r\n").unwrap();
    read_baseline(&edit, &bom_p.to_string_lossy());
    futures::executor::block_on(edit.call(&mut ToolContext::new(), EditArgs::new(bom_p.to_string_lossy(), [Replacement::new("let a = \"x\";\n", "let a = 1;\n")]))).unwrap();
    assert_eq!(std::fs::read_to_string(&bom_p).unwrap(), "\u{feff}let a = 1;\r\nlet b = 2;\r\n");

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn read_does_not_pollute_seen_views_before_delivery() {
    let dir = scratch("pre-dispatch-seen");
    let file = dir.join("big.rs");
    let body = "fn demo() -> usize { 42 }\n".repeat(160);
    std::fs::write(&file, &body).unwrap();
    let seen = Seen::default();
    let read = Read {
        root: Root {
            base: Some(dir.clone()),
            confine: true,
            ..Root::default()
        },
        seen: seen.clone(),
        blobs_dir: None,
    };
    let path_str = file.to_string_lossy().into_owned();

    // 模拟 pre_dispatch 抢跑执行 read 后被撤销：未进入 on_review_outcome 提交阶段
    let mut ctx1 = ToolContext::new();
    let out1 = futures::executor::block_on(read.call(&mut ctx1, ReadArgs::new(&path_str))).unwrap();
    let text1 = out1.as_text().unwrap();
    assert!(!text1.starts_with("[FILE_UNCHANGED_STUB:"));
    let delivered = ctx1
        .result::<crate::ReadViewDelivered>()
        .unwrap()
        .expect("should emit ReadViewDelivered fact");

    // 撤销后重跑：绝对不能误返 [FILE_UNCHANGED_STUB]
    let mut ctx2 = ToolContext::new();
    let out2 = futures::executor::block_on(read.call(&mut ctx2, ReadArgs::new(&path_str))).unwrap();
    assert!(
        !out2.as_text().unwrap().starts_with("[FILE_UNCHANGED_STUB:"),
        "cancelled pre_dispatch must not trigger FILE_UNCHANGED_STUB on rerun"
    );

    // 当且仅当结果正式交付模型历史并写入 seen.views 后，后续重复读取才返回 stub
    seen.remember_view_scoped(
        &delivered.scope,
        &delivered.path,
        delivered.first,
        delivered.limit,
        delivered.hash,
    );
    let mut ctx3 = ToolContext::new();
    let out3 = futures::executor::block_on(read.call(&mut ctx3, ReadArgs::new(&path_str))).unwrap();
    assert!(out3.as_text().unwrap().starts_with("[FILE_UNCHANGED_STUB:"));

    // Reading another slice (including a speculative read) must not erase delivered views.
    let mut ctx4 = ToolContext::new();
    let out4 = futures::executor::block_on(read.call(&mut ctx4, ReadArgs::new(&path_str))).unwrap();
    assert!(out4.as_text().unwrap().starts_with("[FILE_UNCHANGED_STUB:"));
    std::fs::write(&file, body.replace("42", "43")).unwrap();
    let mut ctx5 = ToolContext::new();
    let out5 = futures::executor::block_on(read.call(&mut ctx5, ReadArgs::new(&path_str))).unwrap();
    assert!(out5.as_text().unwrap().contains("43 }"));
    std::fs::remove_dir_all(&dir).ok();
}
