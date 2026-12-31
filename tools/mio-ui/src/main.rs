mod format_glyphs;
mod anim;
mod atlas;
mod svg_import;
mod prune;
mod dsl_diag;
mod components;
mod deps;
mod codegen;
mod contrast;
mod angle_atlas;
mod check;
#[allow(dead_code)]
mod fold;
mod project;
mod replay_diff;
mod terminal;

use anyhow::{Context, Result, anyhow, bail, ensure};
use clap::{Parser, Subcommand};
use project::{
    BaselineFrame, BaselineSuite, DisplayProfile, ProjectConfig, TemplateKind, scaffold_project,
    validate_project_dir,
};
use serde::Serialize;
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
};
use terminal::{SelectOption, StepOutcome};

const AFTER_HELP: &str = "\
任务分组：
  建界面
    mio-ui new [path]            创建自包含 UI 样例（交互终端省略 path 启动向导）

  无板与无窗口验证（适合本地与 CI）
    mio-ui check [--json]        检查内置字形覆盖、许可资源与静态缓冲预算
    mio-ui replay [case] [--json] 运行固定输入与时钟回放，比对业务状态与像素摘要

  资源烘焙
    mio-ui bake-icons --out <dir> <Icon:Size>...  使用 SSAA 预烘焙 8-bpp 图标掩码

  桌面交互
    mio-ui preview               打开桌面模拟器窗口（需要图形会话，无需连接开发板）

退出码：
  0    执行成功且全部检查/回放通过
  非0  参数缺失、缺字/资源错误、回放差异、无图形会话或用户取消";

#[derive(Parser)]
#[command(
    name = "mio-ui",
    version,
    about = "Mio · 嵌入式零堆图形框架界面向导、资源检查与无窗口回归工具",
    after_help = AFTER_HELP
)]
struct Cli {
    #[command(subcommand)]
    command: Action,
}

#[derive(Subcommand)]
enum Action {
    /// 创建可独立预览与回放的 Mio UI 项目
    #[command(visible_alias = "n")]
    New {
        /// 目标项目目录（省略时在交互终端启动引导向导）
        path: Option<PathBuf>,
        /// 界面模板（省略时向导提问，非交互默认 dashboard）
        #[arg(long, value_enum)]
        template: Option<TemplateKind>,
        /// 显示档位（省略时向导提问，非交互默认 rgb565）
        #[arg(long, value_enum)]
        display: Option<DisplayProfile>,
    },
    /// 打开本地桌面预览窗口（无需开发板；无图形会话时可改用 check / replay）
    Preview,
    /// 静态检查字形覆盖、资源清单与显示缓冲预算（无需窗口系统）
    Check {
        /// 以带版本号的 JSON 文档输出结果
        #[arg(long)]
        json: bool,
    },
    /// 无窗口执行固定输入序列回放，比对业务状态与像素基线（不会覆写基线）
    Replay {
        /// 回放用例名称（默认读取 mio-ui.toml 中的模板名，如 dashboard）
        case: Option<String>,
        /// 以带版本号的 JSON 文档输出结果
        #[arg(long)]
        json: bool,
        /// 按确定时间戳清单逐帧对比参考 PPM 图像（无窗口 CI 可用）
        #[arg(long)]
        diff_manifest: Option<PathBuf>,
        /// 发现首个差异帧时写入高亮差异图（PPM）的目录
        #[arg(long)]
        diff_out: Option<PathBuf>,
        /// 逐帧像素对比格式（默认使用清单配置；rgb565 使用高位截断与位复制展开）
        #[arg(long, value_enum)]
        pixel_format: Option<replay_diff::PixelFormat>,
    },
    /// 使用超采样抗锯齿（SSAA）预烘焙矢量图标为 8-bpp `<Name><Size>.mask` 文件
    BakeIcons {
        /// 输出目录（不存在时自动创建）
        #[arg(long)]
        out: PathBuf,
        /// 超采样倍率（1..=8，默认 8）
        #[arg(long, default_value_t = 8)]
        ss: u8,
        /// Alpha Gamma 曲线（如 0.85 用于浅底笔画增强，1.0 表示线性）
        #[arg(long, default_value_t = 0.85)]
        gamma: f32,
        /// 图标规格列表，格式 `<IconName>:<Size>`（例如 `Bluetooth:18 ChevronUp:16`）
        #[arg(required = true)]
        specs: Vec<String>,
    },
    /// 为旋转图标烘焙可选离线离散角度图集 `<Name><Size>_<Steps>.atlas` 并输出对比报告
    BakeAngleAtlas {
        /// 输出目录（不存在时自动创建）
        #[arg(long)]
        out: PathBuf,
        /// 图标规格，格式 `<IconName>:<Size>`（例如 `ChevronUp:16`）
        #[arg(long)]
        icon: String,
        /// 离散方向数（可多次指定或逗号分隔，默认 16,32,64）
        #[arg(long, value_delimiter = ',', default_values_t = vec![16, 32, 64])]
        steps: Vec<usize>,
        /// 超采样倍率（1..=8，默认 8）
        #[arg(long, default_value_t = 8)]
        ss: u8,
        /// Alpha Gamma 曲线（如 0.85 用于浅底笔画增强，1.0 表示线性）
        #[arg(long, default_value_t = 0.85)]
        gamma: f32,
        /// 以 JSON 数组输出指标报告
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug)]
struct GuidedError {
    summary: String,
    details: Vec<String>,
    hint: Option<String>,
}

impl std::fmt::Display for GuidedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.summary)
    }
}

impl std::error::Error for GuidedError {}

#[derive(Debug)]
struct SilentExit;

impl std::fmt::Display for SilentExit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "command failed")
    }
}

impl std::error::Error for SilentExit {}

#[derive(Debug, Clone, Serialize)]
struct FrameMismatch {
    frame: usize,
    step: String,
    field: &'static str,
    expected: String,
    actual: String,
}

#[derive(Debug, Clone, Serialize)]
struct ReplayReport {
    schema_version: u32,
    command: &'static str,
    status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    project: Option<String>,
    case: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    display: Option<String>,
    frames_checked: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    stage: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    first_mismatch: Option<FrameMismatch>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

fn load_config_guided(root: &Path) -> Result<ProjectConfig> {
    ProjectConfig::load_from(root).map_err(|err| {
        if !root.join("mio-ui.toml").is_file() {
            anyhow!(GuidedError {
                summary: "未找到 mio-ui.toml：当前目录不是 Mio UI 项目根目录".into(),
                details: vec![format!("{err:#}")],
                hint: Some("先进入项目目录，或执行 `mio-ui new panel` 创建新界面项目".into()),
            })
        } else {
            anyhow!(GuidedError {
                summary: format!("mio-ui.toml 配置无效：{err:#}"),
                details: vec![],
                hint: Some("检查 mio-ui.toml 中的 display、template、font 与 sources 字段".into()),
            })
        }
    })
}

fn print_created_summary(dir: &Path, cfg_template: TemplateKind, cfg_display: DisplayProfile) {
    if !terminal::is_interactive() {
        return;
    }
    let budget = cfg_display.buffer_budget();
    terminal::print_confirmed(
        "已生成配置",
        &format!(
            "{} · {} · 单缓冲静态预算 {} B",
            cfg_template.label(),
            cfg_display.as_str(),
            budget.single_buffer_bytes
        ),
    );
    terminal::print_confirmed(
        "下一步",
        &format!(
            "cd {}\nmio-ui check\nmio-ui preview",
            dir.display()
        ),
    );
    terminal::print_outro("创建完成。预览、检查与回放均不需要连接设备。");
}

fn run_new_wizard(
    cli_template: Option<TemplateKind>,
    cli_display: Option<DisplayProfile>,
) -> Result<()> {
    if !terminal::is_interactive() {
        return Err(anyhow!(GuidedError {
            summary: "非交互模式缺少项目目录参数 <PATH>".into(),
            details: vec!["当前终端处于管道、重定向或 CI 环境，已禁用交互问答。".into()],
            hint: Some(
                "用法：mio-ui new <path> [--template dashboard|blank] [--display oled|rgb565|desktop]".into(),
            ),
        }));
    }

    terminal::print_intro("Mio · 创建界面");
    if let Some(t) = cli_template {
        terminal::print_confirmed("界面模板", t.label());
    }
    if let Some(d) = cli_display {
        terminal::print_confirmed("显示档位", d.label());
    }

    #[derive(Clone, Copy)]
    enum Step {
        Dir,
        Template,
        Display,
        Confirm,
    }

    let mut steps = vec![Step::Dir];
    if cli_template.is_none() {
        steps.push(Step::Template);
    }
    if cli_display.is_none() {
        steps.push(Step::Display);
    }
    steps.push(Step::Confirm);

    let mut dir_buf = String::new();
    let mut tmpl_idx: usize = 0; // 默认控制面板
    let mut disp_idx: usize = 1; // 默认 284x240 RGB565
    let mut cursor: usize = 0;

    loop {
        match steps[cursor] {
            Step::Dir => {
                let res = terminal::prompt_text(
                    "项目目录",
                    "./panel",
                    &mut dir_buf,
                    false,
                    |candidate| {
                        let p = PathBuf::from(candidate);
                        validate_project_dir(&p)
                            .map(|_| p)
                            .map_err(|e| format!("{e:#}"))
                    },
                )?;
                match res {
                    StepOutcome::Confirmed(_) => cursor += 1,
                    StepOutcome::Back | StepOutcome::Cancelled => bail!(SilentExit),
                }
            }
            Step::Template => {
                let opts = [
                    SelectOption {
                        label: "控制面板",
                        hint: "电量、连接状态、亮度草稿与断连提示",
                    },
                    SelectOption {
                        label: "基础页面",
                        hint: "最小可预览与回放的起始界面",
                    },
                ];
                match terminal::prompt_select("选择界面模板", &opts, &mut tmpl_idx, true)? {
                    StepOutcome::Confirmed(_) => cursor += 1,
                    StepOutcome::Back => cursor = cursor.saturating_sub(1),
                    StepOutcome::Cancelled => bail!(SilentExit),
                }
            }
            Step::Display => {
                let opts = [
                    SelectOption {
                        label: "128 × 64    OLED",
                        hint: "Mono1 按键导航（128 B 页缓冲）",
                    },
                    SelectOption {
                        label: "284 × 240   RGB565",
                        hint: "触摸控制面板（2,272 B 四行条带）",
                    },
                    SelectOption {
                        label: "480 × 320   Desktop",
                        hint: "XRGB8888 宽屏预览",
                    },
                ];
                match terminal::prompt_select("先看哪块屏上的效果？", &opts, &mut disp_idx, true)? {
                    StepOutcome::Confirmed(_) => cursor += 1,
                    StepOutcome::Back => cursor = cursor.saturating_sub(1),
                    StepOutcome::Cancelled => bail!(SilentExit),
                }
            }
            Step::Confirm => {
                let chosen_template = cli_template.unwrap_or(if tmpl_idx == 0 {
                    TemplateKind::Dashboard
                } else {
                    TemplateKind::Blank
                });
                let chosen_display = cli_display.unwrap_or(match disp_idx {
                    0 => DisplayProfile::Oled,
                    1 => DisplayProfile::Rgb565,
                    _ => DisplayProfile::Desktop,
                });
                let summary = format!(
                    "确认创建：{dir_buf} · {} · {}？",
                    chosen_template.label(),
                    chosen_display.as_str().to_uppercase()
                );
                let opts = [
                    SelectOption {
                        label: "确认创建",
                        hint: "生成视图、模型、自包含运行时与像素基线",
                    },
                    SelectOption {
                        label: "返回修改",
                        hint: "回到上一步调整选项",
                    },
                ];
                let mut confirm_idx = 0usize;
                match terminal::prompt_select(&summary, &opts, &mut confirm_idx, true)? {
                    StepOutcome::Confirmed(0) => {
                        let target = PathBuf::from(dir_buf.trim());
                        terminal::run_task("检查目标目录", true, || {
                            validate_project_dir(&target).map(|_| ())
                        })?;
                        terminal::run_task("生成视图、状态模型、自包含运行时与回归基线", true, || {
                            scaffold_project(&target, chosen_template, chosen_display)
                        })?;
                        terminal::run_task("核对内置字形与资源许可清单", true, || {
                            let cfg = ProjectConfig::load_from(&target)?;
                            let rep = check::run_static_check(&target, &cfg)?;
                            ensure!(
                                rep.status == "ok",
                                "模板内置字形或资源自检未通过"
                            );
                            Ok(())
                        })?;
                        print_created_summary(&target, chosen_template, chosen_display);
                        return Ok(());
                    }
                    StepOutcome::Confirmed(_) | StepOutcome::Back => {
                        cursor = cursor.saturating_sub(1);
                    }
                    StepOutcome::Cancelled => bail!(SilentExit),
                }
            }
        }
    }
}

fn run_check(json: bool) -> Result<()> {
    let cwd = env::current_dir()?;
    let cfg = match ProjectConfig::load_from(&cwd) {
        Ok(c) => c,
        Err(err) => {
            if json {
                let doc = serde_json::json!({
                    "schema_version": 1,
                    "command": "check",
                    "status": "error",
                    "stage": "config",
                    "error": format!("{err:#}"),
                });
                println!("{}", serde_json::to_string(&doc)?);
                bail!(SilentExit);
            }
            return Err(load_config_guided(&cwd).unwrap_err());
        }
    };

    let report = check::run_static_check(&cwd, &cfg)?;
    if json {
        println!("{}", serde_json::to_string(&report)?);
        if report.status == "ok" {
            return Ok(());
        }
        bail!(SilentExit);
    }

    let b = &report.buffer_budget;
    println!(
        "project: {} (display: {}, font: {}, glyphs: {})",
        report.project, report.display, report.font, report.font_glyph_count
    );
    println!(
        "buffer_budget ({}): {}x{} {} -> single={} B, full_frame_payload={} B ({})",
        b.estimate_kind,
        b.width,
        b.height,
        b.pixel_format,
        b.single_buffer_bytes,
        b.full_frame_payload_bytes,
        b.note
    );

    if report.status == "ok" {
        println!("resources: OK ({} source files checked, 0 missing glyphs)", report.scanned_files.len());
        return Ok(());
    }

    let mut details = Vec::new();
    for res in &report.missing_resources {
        details.push(format!("缺少资源或清单文件：{res}"));
    }
    for mg in &report.missing_glyphs {
        details.push(format!(
            "{}:{}:{} 缺少字形“{}”({}) → {}",
            mg.file, mg.line, mg.column, mg.ch, mg.codepoint, mg.remedy
        ));
    }
    Err(anyhow!(GuidedError {
        summary: format!(
            "静态资源检查未通过：发现 {} 处缺字、{} 项缺失资源",
            report.missing_glyphs.len(),
            report.missing_resources.len()
        ),
        details,
        hint: Some("补齐字库子集字符或移除未收录字符后重新运行 `mio-ui check`".into()),
    }))
}

fn parse_replay_frames(stdout: &str) -> Result<Vec<BaselineFrame>> {
    let mut frames = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let parts: Vec<&str> = trimmed.split('\t').collect();
        ensure!(
            parts.len() == 14 && parts[0] == "FRAME",
            "无法解析回放帧输出：{trimmed}"
        );
        frames.push(BaselineFrame {
            frame: parts[1].parse()?,
            step: parts[2].to_owned(),
            battery_pct: parts[3].parse()?,
            connected: parts[4] != "0",
            alert_open: parts[5] != "0",
            focus_id: parts[6].to_owned(),
            saved_brightness: parts[7].parse()?,
            draft_brightness: parts[8].parse()?,
            commit_count: parts[9].parse()?,
            flushes: parts[10].parse()?,
            bytes: parts[11].parse()?,
            mismatched_pixels: parts[12].parse()?,
            pixel_hash: parts[13].to_owned(),
        });
    }
    ensure!(!frames.is_empty(), "回放未输出任何逻辑帧");
    Ok(frames)
}

fn compare_frames(expected: &[BaselineFrame], actual: &[BaselineFrame]) -> Option<FrameMismatch> {
    let common = expected.len().min(actual.len());
    for i in 0..common {
        let e = &expected[i];
        let a = &actual[i];
        if a.mismatched_pixels != 0 {
            return Some(FrameMismatch {
                frame: a.frame,
                step: a.step.clone(),
                field: "partial_vs_full_mismatched_pixels",
                expected: "0".into(),
                actual: a.mismatched_pixels.to_string(),
            });
        }
        macro_rules! check_field {
            ($field:ident, $name:literal) => {
                if e.$field != a.$field {
                    return Some(FrameMismatch {
                        frame: e.frame,
                        step: e.step.clone(),
                        field: $name,
                        expected: format!("{}", e.$field),
                        actual: format!("{}", a.$field),
                    });
                }
            };
        }
        check_field!(step, "step");
        check_field!(battery_pct, "battery_pct");
        check_field!(connected, "connected");
        check_field!(alert_open, "alert_open");
        check_field!(focus_id, "focus_id");
        check_field!(saved_brightness, "saved_brightness");
        check_field!(draft_brightness, "draft_brightness");
        check_field!(commit_count, "commit_count");
        check_field!(flushes, "flushes");
        check_field!(bytes, "bytes");
        check_field!(pixel_hash, "pixel_hash");
    }
    if expected.len() != actual.len() {
        return Some(FrameMismatch {
            frame: common,
            step: "frame_count".into(),
            field: "frame_count",
            expected: expected.len().to_string(),
            actual: actual.len().to_string(),
        });
    }
    None
}

fn execute_project_replay(root: &Path, case: &str) -> std::result::Result<String, String> {
    for offline in [true, false] {
        let mut cmd = Command::new("cargo");
        cmd.current_dir(root).arg("run").arg("--quiet");
        if offline {
            cmd.arg("--offline");
        }
        cmd.args(["--", "--replay", case]);
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        match cmd.output() {
            Ok(out) if out.status.success() => {
                return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
            }
            Ok(out) => {
                let err_text = String::from_utf8_lossy(&out.stderr).trim().to_owned();
                if offline
                    && (err_text.contains("--offline")
                        || err_text.contains("no matching package")
                        || err_text.contains("attempting to make an HTTP request"))
                {
                    continue;
                }
                return Err(if err_text.is_empty() {
                    format!("回放子进程退出状态：{}", out.status)
                } else {
                    err_text
                });
            }
            Err(e) => return Err(format!("无法启动 Cargo：{e}")),
        }
    }
    Err("回放执行失败".into())
}

fn run_replay_diff(
    manifest: &Path,
    diff_out: Option<&Path>,
    pixel_format: Option<replay_diff::PixelFormat>,
    json: bool,
) -> Result<()> {
    let (case, frames_checked, format, failure) =
        replay_diff::run_manifest_diff(manifest, pixel_format, diff_out)?;
    if let Some(diff) = failure {
        if json {
            let doc = serde_json::json!({
                "schema_version": 1,
                "command": "replay",
                "mode": "frame_diff",
                "status": "error",
                "case": case,
                "pixel_format": format.as_str(),
                "frames_checked": frames_checked,
                "stage": "pixel_diff",
                "first_mismatch": diff,
            });
            println!("{}", serde_json::to_string(&doc)?);
            bail!(SilentExit);
        }
        let mut details = vec![
            format!("量化格式：{}", diff.pixel_format),
            format!(
                "首个差异像素：({}, {})，期望 {:?}，实际 {:?}",
                diff.first_x, diff.first_y, diff.expected_rgb, diff.actual_rgb
            ),
            format!(
                "差异包围盒：({}, {})..=({}, {})",
                diff.bbox.min_x, diff.bbox.min_y, diff.bbox.max_x, diff.bbox.max_y
            ),
            format!(
                "差异像素数：{} / {}",
                diff.diff_pixels, diff.total_pixels
            ),
        ];
        if let Some(path) = &diff.diff_image {
            details.push(format!("差异图：{path}"));
        }
        return Err(anyhow!(GuidedError {
            summary: format!(
                "逐帧像素差异：用例 `{case}` 第 {} 帧 (t={}ms, {}) 与参考图不一致",
                diff.frame, diff.timestamp_ms, diff.label
            ),
            details,
            hint: Some("检查动画中间帧渲染逻辑或参考图基准".into()),
        }));
    }

    if json {
        let doc = serde_json::json!({
            "schema_version": 1,
            "command": "replay",
            "mode": "frame_diff",
            "status": "ok",
            "case": case,
            "pixel_format": format.as_str(),
            "frames_checked": frames_checked,
        });
        println!("{}", serde_json::to_string(&doc)?);
    } else {
        println!(
            "replay diff `{case}` ({}): OK ({frames_checked} frames verified, 0 pixel mismatches)",
            format.as_str()
        );
    }
    Ok(())
}

fn run_replay(case_arg: Option<String>, json: bool) -> Result<()> {
    let cwd = env::current_dir()?;
    let cfg = match ProjectConfig::load_from(&cwd) {
        Ok(c) => c,
        Err(err) => {
            if json {
                let rep = ReplayReport {
                    schema_version: 1,
                    command: "replay",
                    status: "error",
                    project: None,
                    case: case_arg.unwrap_or_else(|| "dashboard".into()),
                    display: None,
                    frames_checked: 0,
                    stage: Some("config"),
                    first_mismatch: None,
                    error: Some(format!("{err:#}")),
                };
                println!("{}", serde_json::to_string(&rep)?);
                bail!(SilentExit);
            }
            return Err(load_config_guided(&cwd).unwrap_err());
        }
    };

    let case = case_arg.unwrap_or_else(|| cfg.template.as_str().to_owned());
    let baseline_path = cwd.join("tests/baseline.toml");
    let baseline_raw = match fs::read_to_string(&baseline_path) {
        Ok(s) => s,
        Err(err) => {
            let msg = format!("无法读取基线文件 {}：{err}", baseline_path.display());
            if json {
                let rep = ReplayReport {
                    schema_version: 1,
                    command: "replay",
                    status: "error",
                    project: Some(cfg.name),
                    case,
                    display: Some(cfg.display.as_str().into()),
                    frames_checked: 0,
                    stage: Some("baseline_load"),
                    first_mismatch: None,
                    error: Some(msg),
                };
                println!("{}", serde_json::to_string(&rep)?);
                bail!(SilentExit);
            }
            bail!("{msg}");
        }
    };
    let suite: BaselineSuite = toml::from_str(&baseline_raw).context("tests/baseline.toml 格式无效")?;
    if suite.case != case {
        let msg = format!(
            "回放用例 `{case}` 与 tests/baseline.toml 中的基线用例 `{}` 不一致",
            suite.case
        );
        if json {
            let rep = ReplayReport {
                schema_version: 1,
                command: "replay",
                status: "error",
                project: Some(cfg.name),
                case,
                display: Some(cfg.display.as_str().into()),
                frames_checked: 0,
                stage: Some("case_mismatch"),
                first_mismatch: None,
                error: Some(msg),
            };
            println!("{}", serde_json::to_string(&rep)?);
            bail!(SilentExit);
        }
        return Err(anyhow!(GuidedError {
            summary: msg,
            details: vec!["基线文件未被修改。".into()],
            hint: Some(format!("请使用 `mio-ui replay {}` 运行当前工程的基线用例", suite.case)),
        }));
    }

    let stdout = match execute_project_replay(&cwd, &case) {
        Ok(s) => s,
        Err(err) => {
            if json {
                let rep = ReplayReport {
                    schema_version: 1,
                    command: "replay",
                    status: "error",
                    project: Some(cfg.name),
                    case,
                    display: Some(cfg.display.as_str().into()),
                    frames_checked: 0,
                    stage: Some("execution"),
                    first_mismatch: None,
                    error: Some(err),
                };
                println!("{}", serde_json::to_string(&rep)?);
                bail!(SilentExit);
            }
            return Err(anyhow!(GuidedError {
                summary: "无窗口回放编译或运行失败".into(),
                details: vec![err],
                hint: Some("修复编译或用例错误后重新运行 `mio-ui replay`".into()),
            }));
        }
    };

    let actual_frames = parse_replay_frames(&stdout)?;
    if let Some(diff) = compare_frames(&suite.frames, &actual_frames) {
        if json {
            let rep = ReplayReport {
                schema_version: 1,
                command: "replay",
                status: "error",
                project: Some(cfg.name),
                case,
                display: Some(cfg.display.as_str().into()),
                frames_checked: actual_frames.len(),
                stage: Some("comparison"),
                first_mismatch: Some(diff),
                error: Some("回放结果与基线不一致（tests/baseline.toml 未被改写）".into()),
            };
            println!("{}", serde_json::to_string(&rep)?);
            bail!(SilentExit);
        }
        return Err(anyhow!(GuidedError {
            summary: format!(
                "回放不匹配：用例 `{case}` 在第 {} 帧 ({}) 字段 `{}` 出现差异",
                diff.frame, diff.step, diff.field
            ),
            details: vec![
                format!("期望值：{}", diff.expected),
                format!("实际值：{}", diff.actual),
                "参考基线 tests/baseline.toml 未被自动改写。".into(),
            ],
            hint: Some("检查业务状态或视图变更是否符合预期".into()),
        }));
    }

    if json {
        let rep = ReplayReport {
            schema_version: 1,
            command: "replay",
            status: "ok",
            project: Some(cfg.name),
            case,
            display: Some(cfg.display.as_str().into()),
            frames_checked: actual_frames.len(),
            stage: None,
            first_mismatch: None,
            error: None,
        };
        println!("{}", serde_json::to_string(&rep)?);
    } else {
        println!(
            "replay `{}` ({}): OK ({} frames verified, 0 pixel/state mismatches)",
            case,
            cfg.display.as_str(),
            actual_frames.len()
        );
    }
    Ok(())
}

fn run_preview() -> Result<()> {
    let cwd = env::current_dir()?;
    let _cfg = load_config_guided(&cwd)?;

    #[cfg(target_os = "linux")]
    if env::var_os("DISPLAY").is_none() && env::var_os("WAYLAND_DISPLAY").is_none() {
        return Err(anyhow!(GuidedError {
            summary: "无法打开桌面预览窗口：当前环境未检测到图形会话（DISPLAY / WAYLAND_DISPLAY 为空）"
                .into(),
            details: vec![format!(
                "当前工程 `{}` 配置档位为 `{}`，无需窗口即可完成静态检查与像素回放。",
                _cfg.name,
                _cfg.display.as_str()
            )],
            hint: Some("请改用 `mio-ui check` 检查字形与缓冲预算，或运行 `mio-ui replay` 执行无窗口回归".into()),
        }));
    }

    let status = Command::new("cargo")
        .current_dir(&cwd)
        .args(["run", "--features", "desktop-window"])
        .status()
        .context("无法启动 Cargo 运行桌面预览")?;
    ensure!(status.success(), "桌面预览进程退出非零：{status}");
    Ok(())
}

fn parse_icon_spec(spec: &str) -> Result<(mio_embedded::IconName, i32)> {
    let (name, size_str) = spec
        .split_once(':')
        .ok_or_else(|| anyhow!("图标规格 `{spec}` 格式无效，应为 `<IconName>:<Size>`（如 `Bluetooth:18`）"))?;
    let size: i32 = size_str
        .parse()
        .with_context(|| format!("图标规格 `{spec}` 中的尺寸 `{size_str}` 不是有效整数"))?;
    ensure!(size > 0, "图标规格 `{spec}` 的尺寸必须大于 0（当前为 {size}）");
    let icon = mio_embedded::IconName::ALL
        .iter()
        .copied()
        .find(|candidate| candidate.name() == name)
        .ok_or_else(|| {
            if let Some(suggestion) = mio_embedded::IconName::ALL
                .iter()
                .find(|candidate| candidate.name().eq_ignore_ascii_case(name))
            {
                anyhow!(
                    "未知图标 `{name}`（大小写敏感；你是否想输入 `{}`？）",
                    suggestion.name()
                )
            } else {
                anyhow!("未知图标 `{name}`（请使用 `cpui_icons::IconName` 变体名，如 `Bluetooth`、`ChevronUp`）")
            }
        })?;
    Ok((icon, size))
}

fn run_bake_icons(out: PathBuf, ss: u8, gamma: f32, specs: Vec<String>) -> Result<()> {
    ensure!(
        (1..=8).contains(&ss),
        "超采样倍率 `--ss` 必须在 1..=8 之间（当前为 {ss}）"
    );
    ensure!(
        gamma.is_finite() && gamma > 0.0 && gamma <= 10.0,
        "Gamma 参数 `--gamma` 必须在 (0.0, 10.0] 范围内（当前为 {gamma}）"
    );
    let gamma_x100 = (gamma * 100.0).round().clamp(1.0, u16::MAX as f32) as u16;

    let mut parsed = Vec::with_capacity(specs.len());
    for spec in &specs {
        parsed.push(parse_icon_spec(spec)?);
    }

    fs::create_dir_all(&out)
        .with_context(|| format!("无法创建输出目录 {}", out.display()))?;

    for (icon, size) in &parsed {
        let len = (*size as usize)
            .checked_mul(*size as usize)
            .ok_or_else(|| anyhow!("图标 `{}:{size}` 尺寸过大导致缓冲区溢出", icon.name()))?;
        let mut mask = vec![0u8; len];
        let written = mio_embedded::rasterize_icon_ssaa(*icon, *size, ss, gamma_x100, &mut mask)
            .ok_or_else(|| anyhow!("烘焙图标 `{}:{size}` 失败", icon.name()))?;
        let file_name = format!("{}{}.mask", icon.name(), size);
        let file_path = out.join(&file_name);
        fs::write(&file_path, &mask[..written])
            .with_context(|| format!("写入掩码文件失败：{}", file_path.display()))?;
    }

    println!(
        "baked {} icon mask(s) into {} (ss={}x{}, gamma={:.2})",
        parsed.len(),
        out.display(),
        ss,
        ss,
        f32::from(gamma_x100) / 100.0
    );
    Ok(())
}

fn run_bake_angle_atlas(
    out: PathBuf,
    icon_spec: String,
    steps_list: Vec<usize>,
    ss: u8,
    gamma: f32,
    json: bool,
) -> Result<()> {
    ensure!(
        (1..=8).contains(&ss),
        "超采样倍率 `--ss` 必须在 1..=8 之间（当前为 {ss}）"
    );
    ensure!(
        gamma.is_finite() && gamma > 0.0 && gamma <= 10.0,
        "Gamma 参数 `--gamma` 必须在 (0.0, 10.0] 范围内（当前为 {gamma}）"
    );
    let gamma_x100 = (gamma * 100.0).round().clamp(1.0, u16::MAX as f32) as u16;
    let (icon, size) = parse_icon_spec(&icon_spec)?;

    let mut reports = Vec::with_capacity(steps_list.len());
    for steps in steps_list {
        reports.push(angle_atlas::bake_angle_atlas(
            icon, size, steps, ss, gamma_x100, &out,
        )?);
    }

    if json {
        println!("{}", serde_json::to_string_pretty(&reports)?);
    } else {
        for r in &reports {
            println!(
                "{}:{} steps={} flash={}B max_err={:.2}deg drift={:.3}px wrap=(359.9->{},360.0->{}) lookup={}ns rotate={}ns",
                r.icon,
                r.size,
                r.steps,
                r.flash_bytes,
                r.max_angle_error_deg,
                r.max_center_drift_px,
                r.wrap_index_359_9,
                r.wrap_index_360_0,
                r.atlas_lookup_ns,
                r.runtime_rotate_ns,
            );
        }
    }
    Ok(())
}

fn run_cli() -> Result<()> {
    match Cli::parse().command {
        Action::New {
            path,
            template,
            display,
        } => match path {
            Some(dir) => {
                let chosen_template = template.unwrap_or(TemplateKind::Dashboard);
                let chosen_display = display.unwrap_or(DisplayProfile::Rgb565);
                terminal::run_task(
                    "创建自包含 Mio UI 项目",
                    terminal::is_interactive(),
                    || scaffold_project(&dir, chosen_template, chosen_display),
                )?;
                print_created_summary(&dir, chosen_template, chosen_display);
                Ok(())
            }
            None => run_new_wizard(template, display),
        },
        Action::Preview => run_preview(),
        Action::Check { json } => run_check(json),
        Action::Replay {
            case,
            json,
            diff_manifest,
            diff_out,
            pixel_format,
        } => {
            if let Some(manifest) = diff_manifest {
                run_replay_diff(&manifest, diff_out.as_deref(), pixel_format, json)
            } else {
                run_replay(case, json)
            }
        }
        Action::BakeIcons {
            out,
            ss,
            gamma,
            specs,
        } => run_bake_icons(out, ss, gamma, specs),
        Action::BakeAngleAtlas {
            out,
            icon,
            steps,
            ss,
            gamma,
            json,
        } => run_bake_angle_atlas(out, icon, steps, ss, gamma, json),
    }
}

fn main() -> ExitCode {
    match run_cli() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            if err.downcast_ref::<SilentExit>().is_some() {
                return ExitCode::FAILURE;
            }
            if let Some(guided) = err.downcast_ref::<GuidedError>() {
                terminal::print_error(&guided.summary, &guided.details, guided.hint.as_deref());
            } else {
                terminal::print_error(&format!("{err:#}"), &[], None);
            }
            ExitCode::FAILURE
        }
    }
}
