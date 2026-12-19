use std::path::PathBuf;
use std::process::ExitCode;

use ziagent_core::catalog::Connector;
use ziagent_harness::{Harness, HarnessConfig, read_session};

const HELP: &str = "ZiAgent Harness 诊断\n\n用法：\n  ziagent-doctor doctor [工作目录] [会话目录]\n  ziagent-doctor session <会话目录>\n  ziagent-doctor trace <会话目录>\n  ziagent-doctor hooks status [工作目录]\n  ziagent-doctor hooks replay <会话目录> [工作目录]\n  ziagent-doctor harness-audit [工作目录]\n  ziagent-doctor eval\n  ziagent-doctor --help\n\ndoctor 检查运行内核、工具注册与会话存储，不请求模型。\nhooks / harness-audit 支持离线规则回放与反模式体检。\neval 运行 20 题固定配置离线评测消融。\n实际交互请使用 ZiAgent Desktop。Bash 使用当前用户权限。";

fn run(args: Vec<String>) -> Result<(), Box<dyn std::error::Error>> {
    match args.first().map(String::as_str) {
        None | Some("--help" | "-h") if args.len() <= 1 => println!("{HELP}"),
        Some("eval") if args.len() == 1 => {
            let report = ziagent_harness::evolution::eval_bench()?;
            println!("{}", serde_json::to_string_pretty(&report)?);
        }
        Some("harness-audit") if args.len() <= 2 => {
            let ws = args
                .get(1)
                .map(PathBuf::from)
                .unwrap_or(std::env::current_dir()?);
            let report = ziagent_harness::user_hooks::audit::audit_harness_workspace(&ws);
            println!("{}", serde_json::to_string_pretty(&report)?);
        }
        Some("hooks") => match args.get(1).map(String::as_str) {
            Some("status") if args.len() <= 3 => {
                let ws = args
                    .get(2)
                    .map(PathBuf::from)
                    .unwrap_or(std::env::current_dir()?);
                let merged = ziagent_harness::user_hooks::config::load_merged_hooks(&ws);
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "workspace": ws,
                        "disabled": merged.disabled,
                        "secret_guard": merged.secret_guard,
                        "total_hooks": merged.total_count(),
                        "untrusted": merged.untrusted_project_hooks().len(),
                        "warnings": merged.load_warnings,
                    }))?
                );
            }
            Some("replay") if args.len() == 3 || args.len() == 4 => {
                let session_dir = PathBuf::from(&args[2]);
                let ws = args
                    .get(3)
                    .map(PathBuf::from)
                    .unwrap_or(std::env::current_dir()?);
                let report =
                    ziagent_harness::user_hooks::audit::replay_hooks_on_session(&ws, &session_dir)
                        .map_err(|e| -> Box<dyn std::error::Error> { e.into() })?;
                println!("{}", serde_json::to_string_pretty(&report)?);
            }
            _ => return Err("hooks 子命令无效；支持 status / replay".into()),
        },
        Some("trace") if args.len() == 2 => {
            let trace = ziagent_harness::trace::inspect_session(std::path::Path::new(&args[1]))?;
            println!("{}", ziagent_harness::trace::format_trace(&trace));
        }
        Some("doctor") if args.len() <= 3 => {
            let workspace = args
                .get(1)
                .map(PathBuf::from)
                .unwrap_or(std::env::current_dir()?);
            let session_dir = args
                .get(2)
                .map(PathBuf::from)
                .unwrap_or_else(|| workspace.join(".ziagent/sessions/local"));
            let mut harness = Harness::open(
                HarnessConfig {
                    workspace,
                    session_dir,
                },
                Connector::default(),
            )?;
            let count = harness.agents().len();
            let mut names = harness.rt().tools.names();
            names.sort();
            println!(
                "本地内核检查通过\n工作目录：{}\n工具：{}\n会话中的 Agent：{}\n本诊断不请求模型；实际交互请使用 ZiAgent Desktop",
                harness.workspace().display(),
                names.join("、"),
                count
            );
            harness.shutdown()?;
        }
        Some("session") if args.len() == 2 => {
            let session = read_session(&args[1])?;
            println!(
                "会话包含 {} 个 Agent，{} 项修复记录",
                session.agents.len(),
                session.repairs.len()
            );
            for agent in session.agents {
                println!(
                    "{}：{} 条消息{}",
                    agent.id,
                    agent.conversation.messages().len(),
                    if agent.retired { "（已停用）" } else { "" }
                );
            }
        }
        _ => return Err("命令或参数无效；请运行 ziagent-doctor --help".into()),
    }
    Ok(())
}

fn main() -> ExitCode {
    match run(std::env::args().skip(1).collect()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("执行失败：{error}");
            ExitCode::FAILURE
        }
    }
}
