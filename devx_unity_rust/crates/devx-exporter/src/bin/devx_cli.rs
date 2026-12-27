//! CLI tool for fast `.ab` bundle extraction, workspace inspection, batch unpacking
//! (including `Texture2D` ASTC/ETC/PVRTC/BCn), and ShaderLab / CG / SPIR-V / DXBC decompilation.

use devx_codecs::gltf_scene::GltfSceneOptions;
use devx_codecs::material_extras::ShaderRules;
use devx_core::AssetCatalog;
use devx_exporter::bevy_export::{BevyExportOptions, export_bevy_project};
use devx_exporter::cdn_download::{
    CdnDownloadMode, CdnDownloadOptions, execute_cdn_download, plan_cdn_download,
};
use devx_exporter::pipeline::Profile;
use devx_exporter::sceneinfo::{self, SceneinfoOptions, decode_sceneinfo};
use devx_exporter::hierarchy::{
    HierarchyExportFormat, derive_bundle_stem, discover_hierarchy_groups,
    export_all_hierarchies_with_format, export_hierarchy_with_format, select_animation_clips,
};
use devx_exporter::prefab::{
    PrefabExportOptions, export_prefab_to_dir, export_prefab_unitypackage,
};
use devx_exporter::unity_project::{UnityProjectExportOptions, export_unity_project};
use devx_exporter::{
    ExportAssetOptions, decompile_shaders_to_dir, export_batch_directory, extract_ab_bundles,
};
use devx_plugin_api::{AssetRef, InMemoryHostContext};
use devx_plugins_builtin::default_plugin_registry;
use devx_scripts::{
    ScriptsIndex,
    il2cpp::{
        Il2CppDisasmOptions, Il2CppDumpReport, Il2CppExportConfig, Il2CppMethodEntry,
        Il2CppRecoveredType, parse_rva_hex,
    },
};
use devx_unity_io::{WorkspaceLoadOptions, load_path_with_options, read_object, unity_value_to_json};
use std::collections::BTreeMap;
use std::env;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Instant;

fn print_usage() {
    eprintln!(
        "\
Usage:
  devx_cli script-ir <input> [--type <name> [--asm <assembly>]] [--panel <file>]... [--view ir|pseudo-c|csharp|rust]
  devx_cli script-ir --api
  devx_cli ui-routes <input> --panels <dir> --out <ui_routes.json> [--asm <assembly>]
  devx_cli script-index build <input> [--cache <dir>]
  devx_cli script-index query <input> (--callees <m> | --callers <m> | --refs <Class.Method> | --readers <Class.field> | --writers <Class.field> | --type-users <type> | --strings <substr>) [--cache <dir>]
      <m> is 0x<RVA>, Namespace.Class.Method, or a generic instantiation as listings name it,
      such as List<object>.Add (no namespace; a shared body carries one name)
      --readers/--writers know fields reached through `this` or a class's statics in the
      same method, so a missing method is not evidence that it does not touch the field
  devx_cli port plan <input> --game <dir> [--dir <ledger>] [--cache <dir>] [--asm <assembly>]
  devx_cli port brief <id> <input> --game <dir> [--dir <ledger>] [--cache <dir>] [--max-bytes <N>]
  devx_cli port install <id> <input> --game <dir> [--dir <ledger>] [--dry-run] [--accept-removed]
  devx_cli port cfg <Table>... <input> --game <dir> [--dir <ledger>]
  devx_cli port verify <id> --game <dir> [--dir <ledger>]
  devx_cli port accept <id> --game <dir> [--dir <ledger>]
  devx_cli port scaffold <id> <input> --game <dir> [--dir <ledger>]
  devx_cli port (next | status | show <id> | done <id> | block <id> --note <reason>) [--dir <ledger>]
  devx_cli pipeline run --profile <file> --out <dir> [--jobs <N>] [--max-memory-mb <M>] [--replace-profile]
  devx_cli pipeline run --resume --out <dir> [--profile <file>] [--jobs <N>] [--max-memory-mb <M>] [--replace-profile]
  devx_cli pipeline status --out <dir>
  devx_cli validate <assets_dir> [--strict]
  devx_cli coverage <assets_dir>
  devx_cli diff <expected> <actual> [--tolerance <absolute>]
  devx_cli inspect <input> [--filter <substr|a|b>]... [--dump <name_or_pathid>] [--list-bundles] [--limit <N>] [--with-deps] [--all-bundles]
  devx_cli extract-ab <input> <out_dir> [--filter <substr>]
  devx_cli unpack <input> <out_dir> [--class <ClassName>] [--bundle-filter <substr>] [--with-deps] [--all-bundles] [--tex png|jpg|webp|bmp|tga|dds] [--mesh obj|fbx|glb|dae|ply|stl] [--limit <N>]
  devx_cli decompile-shaders <input> <out_dir> [--bundle-filter <substr>] [--all-bundles]
  devx_cli export-glb <input> <out.glb> [--bundle-filter <substr>] [--anim-bundle <substr|a|b>]... [--anim-clip <substr|=exact>]... [--root-name <name>] [--skeleton-only] [--with-deps] [--all-bundles] [--max-tex <px>] [--zero-root] [--skip-secondary-lods] [--profile <file>]
  devx_cli export-fbx <input> <out.fbx> [--bundle-filter <substr>] [--with-deps] [--all-bundles] [--max-tex <px>]
  devx_cli export-gltf <input> <out.gltf> [--bundle-filter <substr>] [--with-deps] [--all-bundles] [--max-tex <px>] [--profile <file>]
  devx_cli export-dae <input> <out.dae> [--bundle-filter <substr>] [--with-deps] [--all-bundles] [--max-tex <px>]
  devx_cli export-hierarchy <input> <out_dir> [--format glb|gltf|fbx|dae|obj] [--bundle-filter <substr>] [--with-deps] [--all-bundles] [--limit <N>] [--max-tex <px>] [--profile <file>]
  devx_cli export-prefab <input> <out_dir_or_pkg> [--name <stem>] [--bundle-filter <substr>] [--with-deps] [--all-bundles] [--unitypackage] [--no-companions]
  devx_cli export-scene <input> <out_dir_or_pkg> [--name <stem>] [--bundle-filter <substr>] [--with-deps] [--all-bundles] [--unitypackage] [--no-companions]
  devx_cli export-bevy <input> <out_dir> [--name <pkg>] [--scene <substr>]... [--char <substr>]... [--prop <substr>]... [--anim <substr>]... [--audio <substr>]... [--ui-sprite <substr>]... [--ui-panel <substr>]... [--max-scenes <N>] [--max-chars <N>] [--max-props <N>] [--max-audio <N>] [--max-fonts <N>] [--max-ui-sprites <N>] [--max-ui-panels <N>] [--max-tex <px>] [--ui-sprite-subdirs] [--assets-only] [--all] [--profile <file>]
  devx_cli export-unity-project <input> <out_dir> [--bundle-filter <substr>] [--all-bundles] [--max-scenes <N>] [--max-prefabs <N>] [--no-scripts]
  devx_cli dump-il2cpp <input> <out_dir> [--disasm] [--pseudo-c] [--fold-ifix] [--full-dump] [--body-mode <off|assembly|csharp|both>] [--max-method-bytes <N>] [--dummy-dll] [--max-insns <N>] [--no-hex] [--no-cfg] [--no-annotations] [--no-field-names] [--filter-asm <name>]... [--filter-type <name>]...
  devx_cli disasm-il2cpp <input> (--rva <0xHEX> | --type <TypeName>... | --search <substr>) [--method <MethodName>] [--asm <Assembly>] [--all] [--limit <N>] [--disasm] [--pseudo-c] [--fold-ifix] [--body-mode <off|assembly|csharp|both>] [--max-method-bytes <N>] [--max-insns <N>] [--no-hex] [--no-cfg] [--no-annotations] [--no-field-names]
  devx_cli decode-oc <input> <out_dir> [--filter <substr>]... [--raw <substr>]... [--compact] [--summary] [--strict]
  devx_cli decode-sceneinfo <sceneinfo_dir>... <out_dir> --config <dir> --bounds <prefab_bounds.json> [--maps 1,2,3,4,5,6]
  devx_cli download-cdn <input> [out_dir] [--mode our-version|all-missing|full] [--vehicles] [--filter <substr|a|b>]... [--pkg-type <N>] [--jobs <N>] [--limit <N>] [--list-only] [--address-config <path>]"
    );
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() || matches!(args[0].as_str(), "-h" | "--help" | "help") {
        print_usage();
        return ExitCode::SUCCESS;
    }

    let res = match args[0].as_str() {
        "script-ir" => cmd_script_ir(&args[1..]),
        "ui-routes" => cmd_ui_routes(&args[1..]),
        "script-index" => cmd_script_index(&args[1..]),
        "port" => cmd_port(&args[1..]),
        "pipeline" => cmd_pipeline(&args[1..]),
        "validate" | "coverage" | "diff" => cmd_report(&args),
        "inspect" => cmd_inspect(&args[1..]),
        "extract-ab" => cmd_extract_ab(&args[1..]),
        "unpack" => cmd_unpack(&args[1..]),
        "decompile-shaders" => cmd_decompile_shaders(&args[1..]),
        "export-glb" => cmd_export_single_hierarchy(&args[1..], HierarchyExportFormat::Glb),
        "export-fbx" => cmd_export_single_hierarchy(&args[1..], HierarchyExportFormat::Fbx),
        "export-gltf" => cmd_export_single_hierarchy(&args[1..], HierarchyExportFormat::Gltf),
        "export-dae" => cmd_export_single_hierarchy(&args[1..], HierarchyExportFormat::Dae),
        "export-hierarchy" => cmd_export_hierarchy(&args[1..]),
        "export-prefab" => cmd_export_prefab_or_scene(&args[1..], false),
        "export-scene" => cmd_export_prefab_or_scene(&args[1..], true),
        "export-bevy" => cmd_export_bevy(&args[1..]),
        "export-unity-project" => cmd_export_unity_project(&args[1..]),
        "dump-il2cpp" => cmd_dump_il2cpp(&args[1..]),
        "disasm-il2cpp" => cmd_disasm_il2cpp(&args[1..]),
        "decode-oc" => cmd_decode_oc(&args[1..]),
        "decode-sceneinfo" => cmd_decode_sceneinfo(&args[1..]),
        "download-cdn" => cmd_download_cdn(&args[1..]),
        other => Err(format!("unknown subcommand `{other}`")),
    };

    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn flag_value(args: &[String], flag: &str) -> Result<Option<String>, String> {
    let mut i = 0;
    while i < args.len() {
        if args[i] == flag {
            let val = args
                .get(i + 1)
                .ok_or_else(|| format!("missing value for `{flag}`"))?;
            return Ok(Some(val.clone()));
        }
        i += 1;
    }
    Ok(None)
}

fn flag_values(args: &[String], flag: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if args[i] == flag {
            let val = args
                .get(i + 1)
                .ok_or_else(|| format!("missing value for `{flag}`"))?;
            out.push(val.clone());
            i += 2;
            continue;
        }
        i += 1;
    }
    Ok(out)
}

fn has_flag(args: &[String], flag: &str) -> bool {
    args.iter().any(|a| a == flag)
}

fn positional_args(args: &[String], value_flags: &[&str], bool_flags: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if value_flags.contains(&a) {
            i += 2;
            continue;
        }
        if bool_flags.contains(&a) {
            i += 1;
            continue;
        }
        out.push(args[i].clone());
        i += 1;
    }
    out
}

fn matches_pipe_filter(haystack: &str, filters: &[String]) -> bool {
    if filters.is_empty() {
        return true;
    }
    let low = haystack.to_ascii_lowercase();
    filters.iter().any(|f| {
        f.split('|')
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .any(|alt| low.contains(&alt))
    })
}

fn expand_pipe_filters(filters: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for f in filters {
        for part in f.split('|') {
            let trimmed = part.trim();
            if !trimmed.is_empty() {
                out.push(trimmed.to_owned());
            }
        }
    }
    out
}

fn cmd_pipeline(args: &[String]) -> Result<(), String> {
    use devx_exporter::pipeline::{self, RunOptions, Runner};
    let values = ["--profile", "--out", "--jobs", "--max-memory-mb"];
    let flags = ["--resume", "--replace-profile"];
    let pos = positional_args(args, &values, &flags);
    let text = |e: pipeline::PipelineError| e.to_string();
    // A job of a run, started by it. The pipe to the run closes when the run ends or is
    // killed, and then the job has nothing to work for.
    if let [action, spec] = pos.as_slice()
        && action == "job"
    {
        std::thread::spawn(|| {
            let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
            std::process::exit(3);
        });
        return pipeline::run_job(Path::new(spec)).map_err(text);
    }
    let [action] = pos.as_slice() else {
        return Err("pipeline requires `run` or `status`".into());
    };
    if let Some(unknown) = unknown_option(args, &values, &flags) {
        return Err(format!("unknown option `{unknown}`"));
    }
    let out = flag_value(args, "--out")?.ok_or("pipeline requires --out <dir>")?;
    let number = |flag: &str, default: u64| -> Result<u64, String> {
        match flag_value(args, flag)? {
            None => Ok(default),
            Some(value) => value
                .parse()
                .ok()
                .filter(|&n| n > 0)
                .ok_or_else(|| format!("invalid {flag} value `{value}`")),
        }
    };
    match action.as_str() {
        "run" => {
            let exe = env::current_exe().map_err(|e| e.to_string())?;
            let options = RunOptions {
                profile: flag_value(args, "--profile")?.map(PathBuf::from),
                out: PathBuf::from(&out),
                jobs: usize::try_from(number("--jobs", 2)?).map_err(|e| e.to_string())?,
                max_memory_mb: number("--max-memory-mb", 4096)?,
                resume: has_flag(args, "--resume"),
                replace_profile: has_flag(args, "--replace-profile"),
                runner: Runner::Process(vec![exe.into(), "pipeline".into(), "job".into()]),
            };
            let started = Instant::now();
            let report = pipeline::run(&options, &mut |line| println!("{line}")).map_err(text)?;
            if report.surveys > 0 {
                println!(
                    "clip surveys: {} | {} cached",
                    report.surveys, report.surveys_cached
                );
            }
            println!(
                "jobs: {} | {} cached | {} exported | {} failed in {:.2?}",
                report.planned,
                report.cached,
                report.exported,
                report.failed.len(),
                started.elapsed()
            );
            let synced = &report.synced;
            if report.held {
                println!("published: nothing; {out} is as the last publish left it");
            } else {
                println!(
                    "published: {} files | {} written | {} stale removed -> {out}",
                    synced.files, synced.written, synced.removed
                );
            }
            println!(
                "memory: {} MB at most sampled while jobs ran, {} MB for one job, \
                 {} MB for this process (limit {} MB)",
                report.usage.peak_total >> 20,
                report.usage.peak_job >> 20,
                report.usage.peak_self >> 20,
                options.max_memory_mb
            );
            if report.usage.peak_self >> 20 > options.max_memory_mb {
                eprintln!("  warn: planning or publishing alone took more than the limit");
            }
            for path in synced.kept.iter().take(10) {
                eprintln!("  kept: {path} is stale, but has changed since it was published");
            }
            for warning in report.warnings.iter().take(10) {
                eprintln!("  warn: {warning}");
            }
            for (what, reason) in report.failed.iter().take(20) {
                eprintln!("  failed: {what}: {reason}");
            }
            if report.failed.len() > 20 {
                eprintln!("  and {} more: see `pipeline status`", report.failed.len() - 20);
            }
            if report.failed.is_empty() {
                Ok(())
            } else {
                let published = if report.held {
                    "nothing was published"
                } else {
                    "what the other jobs made was published"
                };
                let replace = if options.replace_profile {
                    " --replace-profile"
                } else {
                    ""
                };
                Err(format!(
                    "{} failure(s); {published}. Run again with --resume{replace}",
                    report.failed.len()
                ))
            }
        }
        "status" => {
            let status = pipeline::status(Path::new(&out)).map_err(text)?;
            let state = match status.running {
                Some(pid) => format!("running (process {pid})"),
                None if status.complete => "complete".to_owned(),
                None => "unfinished; --resume goes on".to_owned(),
            };
            println!("profile: {}\nstate: {state}", status.profile.display());
            for (name, step) in &status.steps {
                println!(
                    "  {name}: {} jobs | {} done | {} failed | {} pending",
                    step.planned,
                    step.done,
                    step.failed,
                    step.planned - step.done - step.failed
                );
            }
            println!(
                "published: {} files, {} of them changed or gone",
                status.published,
                status.changed.len()
            );
            for (what, reason) in status.failed.iter().take(20) {
                println!("  failed: {what}: {reason}");
            }
            for path in status.changed.iter().take(10) {
                println!("  changed: {path}");
            }
            Ok(())
        }
        other => Err(format!("unknown pipeline action `{other}`")),
    }
}

/// The first `--option` that is neither in `value_flags` nor in `bool_flags`.
fn unknown_option<'a>(args: &'a [String], value_flags: &[&str], bool_flags: &[&str]) -> Option<&'a str> {
    let known = |a: &str| value_flags.contains(&a) || bool_flags.contains(&a);
    args.iter()
        .map(String::as_str)
        .find(|a| a.starts_with("--") && !known(a))
}

fn cmd_inspect(args: &[String]) -> Result<(), String> {
    let pos = positional_args(
        args,
        &["--filter", "--dump", "--limit"],
        &["--all-bundles", "--with-deps", "--list-bundles"],
    );
    let input = pos.first().ok_or("inspect requires <input>")?;
    let filters = flag_values(args, "--filter")?;
    let dump_query = flag_value(args, "--dump")?;
    let all_bundles = has_flag(args, "--all-bundles");
    let with_deps = has_flag(args, "--with-deps");
    let list_bundles = has_flag(args, "--list-bundles");
    let list_limit = match flag_value(args, "--limit")? {
        Some(raw) => raw
            .parse::<usize>()
            .map_err(|_| format!("invalid --limit value `{raw}`"))?
            .max(1),
        None => usize::MAX,
    };

    let t0 = Instant::now();
    let mut ws = load_path_with_options(input, WorkspaceLoadOptions::default())
        .map_err(|e| format!("failed to open `{input}`: {e}"))?;

    if list_bundles && !all_bundles && !with_deps && dump_query.is_none() {
        let mut matching_deferred: Vec<_> = ws
            .deferred_bundles
            .iter()
            .filter(|d| matches_pipe_filter(&d.virtual_path, &filters))
            .collect();
        matching_deferred.sort_by(|a, b| a.virtual_path.cmp(&b.virtual_path));
        let matching_raw: Vec<_> = ws
            .raw_artifacts
            .iter()
            .filter(|r| matches_pipe_filter(&r.virtual_path, &filters))
            .collect();
        println!(
            "Opened `{input}` in {:.2?} | deferred bundles matching: {} (of {}) | raw artifacts matching: {} (of {})",
            t0.elapsed(),
            matching_deferred.len(),
            ws.deferred_bundles.len(),
            matching_raw.len(),
            ws.raw_artifacts.len(),
        );
        for d in matching_deferred.iter().take(list_limit) {
            println!(
                "  [ab] {} (compressed: {} B, uncompressed: {} B, loaded: {})",
                d.virtual_path, d.compressed_size, d.uncompressed_size, d.loaded
            );
        }
        if matching_deferred.len() > list_limit {
            println!("  ... {} more deferred bundle(s) omitted (pass larger --limit)", matching_deferred.len() - list_limit);
        }
        for r in matching_raw.iter().take(list_limit) {
            println!("  [raw] {} ({} B)", r.virtual_path, r.bytes.len());
        }
        return Ok(());
    }

    let expanded = expand_pipe_filters(&filters);
    if all_bundles {
        if expanded.is_empty() {
            let loaded = ws.load_deferred_bundles_filtered(None).map_err(|e| e.to_string())?;
            println!("Loaded {loaded} deferred bundle(s)");
        } else {
            let mut total_loaded = 0usize;
            for f in &expanded {
                total_loaded += ws
                    .load_deferred_bundles_filtered(Some(f))
                    .map_err(|e| e.to_string())?;
            }
            println!("Loaded {total_loaded} deferred bundle(s)");
        }
    } else if !expanded.is_empty() && !ws.deferred_bundles.is_empty() {
        if with_deps {
            let mut primary_sum = 0usize;
            let mut deps_sum = 0usize;
            for f in &expanded {
                let (primary, rep) = ws
                    .load_deferred_bundles_with_deps(Some(f))
                    .map_err(|e| e.to_string())?;
                primary_sum += primary;
                deps_sum += rep.newly_loaded_bundles;
            }
            println!(
                "Loaded {primary_sum} bundle(s) matching {:?} + {deps_sum} dependency bundle(s)",
                filters
            );
        } else {
            let mut total_loaded = 0usize;
            for f in &expanded {
                total_loaded += ws
                    .load_deferred_bundles_filtered(Some(f))
                    .map_err(|e| e.to_string())?;
            }
            println!("Loaded {total_loaded} deferred bundle(s) matching {:?}", filters);
        }
    }

    let catalog = AssetCatalog::from_workspace(Arc::new(ws));
    let deferred_count = catalog.workspace.deferred_bundles.len();
    let unloaded_deferred: Vec<_> = catalog
        .workspace
        .deferred_bundles
        .iter()
        .filter(|d| !d.loaded)
        .filter(|d| matches_pipe_filter(&d.virtual_path, &filters))
        .collect();
    println!("Opened `{input}` in {:.2?}", t0.elapsed());
    println!(
        "Loaded SerializedFiles: {} | Streams: {} | Scripts: {} | Indexed deferred .ab: {} (unloaded matching: {})",
        catalog.workspace.files.len(),
        catalog.workspace.streams.len(),
        catalog.workspace.script_artifacts.len(),
        deferred_count,
        unloaded_deferred.len(),
    );
    println!("Total indexed objects: {}", catalog.entries.len());
    for ((cid, cname), count) in &catalog.class_counts {
        println!("  class {cid:>4} {cname:<22} : {count}");
    }
    if !unloaded_deferred.is_empty() {
        let cap = if list_bundles { list_limit } else { 15.min(list_limit) };
        println!("Deferred bundles matching (up to {cap}):");
        for d in unloaded_deferred.iter().take(cap) {
            println!(
                "  - {} ({} bytes uncompressed)",
                d.virtual_path, d.uncompressed_size
            );
        }
    }
    if let Some(ref q) = dump_query {
        let q_lower = q.to_ascii_lowercase();
        let mut shown = 0usize;
        for entry in &catalog.entries {
            let pid_str = entry.asset_ref.path_id.to_string();
            let matches = pid_str == *q
                || entry.summary.name.to_ascii_lowercase().contains(&q_lower)
                || entry.summary.class_name.eq_ignore_ascii_case(q);
            if !matches {
                continue;
            }
            if let Some((loaded, info)) = catalog
                .workspace
                .object_info(entry.asset_ref.file_index, entry.asset_ref.path_id)
                && let Ok(obj) = read_object(loaded, info)
            {
                let json = unity_value_to_json(
                    &unity_asset_core::UnityValue::Object(obj.class.properties().clone()),
                    Some(256),
                );
                println!(
                    "\n=== {} ({}) #{}:{} ===",
                    entry.summary.name,
                    entry.summary.class_name,
                    entry.asset_ref.file_index,
                    entry.asset_ref.path_id
                );
                if let Ok(pretty) = serde_json::to_string_pretty(&json) {
                    println!("{pretty}");
                }
                shown += 1;
                if shown >= 5 {
                    break;
                }
            }
        }
    }
    Ok(())
}

fn cmd_extract_ab(args: &[String]) -> Result<(), String> {
    let pos = positional_args(args, &["--filter"], &[]);
    let input = pos.first().ok_or("extract-ab requires <input> <out_dir>")?;
    let out_dir = pos.get(1).ok_or("extract-ab requires <out_dir>")?;
    let filter = flag_value(args, "--filter")?;

    let t0 = Instant::now();
    let report = extract_ab_bundles(Path::new(input), Path::new(out_dir), filter.as_deref())
        .map_err(|e| e.to_string())?;
    let secs = t0.elapsed().as_secs_f64().max(0.0001);
    let mb = report.total_bytes as f64 / (1024.0 * 1024.0);
    println!(
        "Extracted {} bundle(s) ({:.2} MiB) to `{out_dir}` in {:.2?} ({:.1} MiB/s)",
        report.extracted_files,
        mb,
        t0.elapsed(),
        mb / secs
    );
    for p in report.output_paths.iter().take(10) {
        println!("  -> {}", p.display());
    }
    Ok(())
}

fn cmd_unpack(args: &[String]) -> Result<(), String> {
    let pos = positional_args(
        args,
        &["--class", "--bundle-filter", "--tex", "--mesh", "--limit"],
        &["--all-bundles", "--with-deps"],
    );
    let input = pos.first().ok_or("unpack requires <input> <out_dir>")?;
    let out_dir = pos.get(1).ok_or("unpack requires <out_dir>")?;
    let class_filter = flag_value(args, "--class")?;
    let bundle_filter = flag_value(args, "--bundle-filter")?;
    let tex_fmt = flag_value(args, "--tex")?.unwrap_or_else(|| "png".to_owned());
    let mesh_fmt = flag_value(args, "--mesh")?.unwrap_or_else(|| "obj".to_owned());
    let limit = flag_value(args, "--limit")?
        .map(|s| s.parse::<usize>().map_err(|e| e.to_string()))
        .transpose()?;
    let all_bundles = has_flag(args, "--all-bundles");
    let with_deps = has_flag(args, "--with-deps");

    let mut ws = load_path_with_options(input, WorkspaceLoadOptions::default())
        .map_err(|e| e.to_string())?;
    if !ws.deferred_bundles.is_empty() {
        if all_bundles {
            ws.load_deferred_bundles_filtered(None)
                .map_err(|e| e.to_string())?;
        } else if let Some(ref bf) = bundle_filter {
            if with_deps {
                let (n, rep) = ws
                    .load_deferred_bundles_with_deps(Some(bf))
                    .map_err(|e| e.to_string())?;
                println!(
                    "Loaded {n} deferred bundle(s) matching `{bf}` (+ {} dependency bundles)",
                    rep.newly_loaded_bundles
                );
            } else {
                let n = ws
                    .load_deferred_bundles_filtered(Some(bf))
                    .map_err(|e| e.to_string())?;
                println!("Loaded {n} deferred bundle(s) matching `{bf}`");
            }
        }
    }

    let catalog = AssetCatalog::from_workspace(Arc::new(ws));
    let refs: Vec<AssetRef> = catalog
        .entries
        .iter()
        .filter(|e| {
            class_filter
                .as_deref()
                .is_none_or(|c| e.summary.class_name.eq_ignore_ascii_case(c))
        })
        .take(limit.unwrap_or(usize::MAX))
        .map(|e| e.asset_ref)
        .collect();

    let opts = ExportAssetOptions {
        texture_exporter_id: match tex_fmt.to_ascii_lowercase().as_str() {
            "jpg" | "jpeg" => "builtin.jpg".to_owned(),
            "webp" => "builtin.webp".to_owned(),
            "bmp" => "builtin.bmp".to_owned(),
            "dds" => "builtin.dds".to_owned(),
            "tga" => "builtin.tga".to_owned(),
            _ => "builtin.png".to_owned(),
        },
        mesh_exporter_id: match mesh_fmt.to_ascii_lowercase().as_str() {
            "fbx" => "builtin.fbx".to_owned(),
            "glb" => "builtin.glb".to_owned(),
            "dae" | "collada" => "builtin.dae".to_owned(),
            "ply" => "builtin.ply".to_owned(),
            "stl" => "builtin.stl".to_owned(),
            _ => "builtin.obj".to_owned(),
        },
        ..Default::default()
    };

    let registry = default_plugin_registry();
    let mut host = InMemoryHostContext::with_assets(
        catalog.entries.iter().map(|e| e.summary.clone()).collect(),
    );
    let t0 = Instant::now();
    let report = export_batch_directory(
        &catalog,
        &refs,
        Path::new(out_dir),
        &registry,
        &mut host,
        &opts,
        |_, _| {},
    )
    .map_err(|e| e.to_string())?;

    println!(
        "Exported {} asset(s), skipped {} (errors: {}) in {:.2?}",
        report.exported_files.len(),
        report.skipped,
        report.errors.len(),
        t0.elapsed()
    );
    for p in report.exported_files.iter().take(12) {
        println!("  -> {}", p.display());
    }
    for err in report.errors.iter().take(8) {
        eprintln!("  skip: {err}");
    }
    Ok(())
}

fn cmd_decompile_shaders(args: &[String]) -> Result<(), String> {
    let pos = positional_args(args, &["--bundle-filter"], &["--all-bundles"]);
    let input = pos
        .first()
        .ok_or("decompile-shaders requires <input> <out_dir>")?;
    let out_dir = pos
        .get(1)
        .ok_or("decompile-shaders requires <out_dir>")?;
    let bundle_filter = flag_value(args, "--bundle-filter")?;
    let all_bundles = has_flag(args, "--all-bundles");

    let mut ws = load_path_with_options(input, WorkspaceLoadOptions::default())
        .map_err(|e| e.to_string())?;
    if !ws.deferred_bundles.is_empty() {
        if all_bundles {
            ws.load_deferred_bundles_filtered(None)
                .map_err(|e| e.to_string())?;
        } else if let Some(ref bf) = bundle_filter {
            ws.load_deferred_bundles_filtered(Some(bf))
                .map_err(|e| e.to_string())?;
        } else {
            let shader_bundles = ws
                .deferred_bundles
                .iter()
                .filter(|d| d.virtual_path.to_ascii_lowercase().contains("shader"))
                .count();
            if shader_bundles > 0 {
                let n = ws
                    .load_deferred_bundles_filtered(Some("shader"))
                    .map_err(|e| e.to_string())?;
                println!("Auto-loaded {n} deferred shader bundle(s)");
            }
        }
    }

    let catalog = AssetCatalog::from_workspace(Arc::new(ws));
    let t0 = Instant::now();
    let (written, subprograms, errors) =
        decompile_shaders_to_dir(&catalog, Path::new(out_dir)).map_err(|e| e.to_string())?;
    println!(
        "Decompiled {written} Shader asset(s) ({subprograms} subprogram(s), {} error(s)) to `{out_dir}` in {:.2?}",
        errors.len(),
        t0.elapsed()
    );
    for err in errors.iter().take(8) {
        eprintln!("  err: {err}");
    }
    Ok(())
}

fn load_workspace_for_hierarchy(
    input: &str,
    bundle_filter: Option<&str>,
    all_bundles: bool,
    with_deps: bool,
) -> Result<devx_unity_io::UnityWorkspaceData, String> {
    let mut ws = load_path_with_options(input, WorkspaceLoadOptions::default())
        .map_err(|e| e.to_string())?;
    if !ws.deferred_bundles.is_empty() {
        if all_bundles {
            ws.load_deferred_bundles_filtered(None)
                .map_err(|e| e.to_string())?;
        } else if let Some(bf) = bundle_filter {
            if with_deps {
                let (n, rep) = ws
                    .load_deferred_bundles_with_deps(Some(bf))
                    .map_err(|e| e.to_string())?;
                println!(
                    "Loaded {n} bundle(s) matching `{bf}` + {} transitive dependency bundle(s)",
                    rep.newly_loaded_bundles
                );
                if !rep.unresolved_dependencies.is_empty() {
                    eprintln!(
                        "  note: {} unresolved dep(s): {:?}",
                        rep.unresolved_dependencies.len(),
                        &rep.unresolved_dependencies[..rep.unresolved_dependencies.len().min(5)]
                    );
                }
            } else {
                let n = ws
                    .load_deferred_bundles_filtered(Some(bf))
                    .map_err(|e| e.to_string())?;
                println!("Loaded {n} bundle(s) matching `{bf}`");
            }
        }
    }
    Ok(ws)
}

fn cmd_export_single_hierarchy(args: &[String], format: HierarchyExportFormat) -> Result<(), String> {
    let pos = positional_args(
        args,
        &["--bundle-filter", "--max-tex", "--anim-bundle", "--anim-clip", "--root-name", "--profile"],
        &["--all-bundles", "--with-deps", "--zero-root", "--skip-secondary-lods", "--skeleton-only"],
    );
    let ext = format.extension();
    let input = pos
        .first()
        .ok_or_else(|| format!("export-{ext} requires <input> <out.{ext}>"))?;
    let out_file = pos
        .get(1)
        .ok_or_else(|| format!("export-{ext} requires <out.{ext}>"))?;
    let bundle_filter = flag_value(args, "--bundle-filter")?;
    let anim_bundles = expand_pipe_filters(&flag_values(args, "--anim-bundle")?);
    let root_name_override = flag_value(args, "--root-name")?;
    let skeleton_only = has_flag(args, "--skeleton-only");
    let anim_clip_filters: Vec<String> = flag_values(args, "--anim-clip")?
        .into_iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    let max_tex = flag_value(args, "--max-tex")?
        .map(|s| s.parse::<u32>().map_err(|e| e.to_string()))
        .transpose()?;
    let all_bundles = has_flag(args, "--all-bundles");
    let with_deps = has_flag(args, "--with-deps") || !all_bundles;

    let t0 = Instant::now();
    let mut ws = load_workspace_for_hierarchy(
        input,
        bundle_filter.as_deref(),
        all_bundles,
        with_deps,
    )?;

    let groups = discover_hierarchy_groups(&ws, bundle_filter.as_deref());
    if groups.is_empty() {
        return Err(
            "no GameObject/Transform/Mesh hierarchy found matching selection (try --bundle-filter <substr>)"
                .to_owned(),
        );
    }

    let roots: Vec<AssetRef> = groups.into_iter().flat_map(|g| g.roots).collect();
    let pre_anim_files = ws.files.len();
    if !anim_bundles.is_empty() && !ws.deferred_bundles.is_empty() {
        let mut loaded_sum = 0usize;
        for ab in &anim_bundles {
            loaded_sum += ws
                .load_deferred_bundles_filtered(Some(ab))
                .map_err(|e| e.to_string())?;
        }
        println!(
            "Loaded {loaded_sum} extra animation bundle(s) matching {:?}",
            anim_bundles
        );
    }

    let extra_clips = select_animation_clips(
        &ws,
        &anim_clip_filters,
        !anim_bundles.is_empty(),
        |file_index| file_index >= pre_anim_files,
    );
    let opts = GltfSceneOptions {
        max_texture_dim: max_tex,
        zero_root_transform: has_flag(args, "--zero-root"),
        skip_secondary_lods: has_flag(args, "--skip-secondary-lods"),
        skeleton_only,
        root_name_override,
        shader_rules: profile_shader_rules(args)?,
        ..Default::default()
    };

    let rep = export_hierarchy_with_format(
        &ws,
        &roots,
        &extra_clips,
        Path::new(out_file),
        format,
        &opts,
    )
    .map_err(|e| e.to_string())?;
    let s = &rep.summary;
    println!(
        "Exported {} `{}` in {:.2?}: {} nodes, {} meshes, {} tris, {} materials, {} textures, {} skins, {} animations",
        format.label(),
        rep.output_path.display(),
        t0.elapsed(),
        s.node_count,
        s.mesh_count,
        s.triangle_count,
        s.material_count,
        s.texture_count,
        s.skin_count,
        s.animation_count,
    );
    if !s.bone_names.is_empty() {
        println!(
            "  bones ({}): {:?}",
            s.bone_names.len(),
            &s.bone_names[..s.bone_names.len().min(10)]
        );
    }
    if !s.animation_names.is_empty() {
        println!("  animations: {:?}", s.animation_names);
    }
    Ok(())
}

fn cmd_export_hierarchy(args: &[String]) -> Result<(), String> {
    let pos = positional_args(
        args,
        &["--format", "--bundle-filter", "--limit", "--max-tex", "--profile"],
        &["--all-bundles", "--with-deps"],
    );
    let input = pos
        .first()
        .ok_or("export-hierarchy requires <input> <out_dir>")?;
    let out_dir = pos.get(1).ok_or("export-hierarchy requires <out_dir>")?;
    let format_str = flag_value(args, "--format")?.unwrap_or_else(|| "glb".to_owned());
    let format = HierarchyExportFormat::parse(&format_str)
        .ok_or_else(|| format!("unknown hierarchy format `{format_str}` (expected glb|gltf|fbx|dae|obj)"))?;
    let bundle_filter = flag_value(args, "--bundle-filter")?;
    let limit = flag_value(args, "--limit")?
        .map(|s| s.parse::<usize>().map_err(|e| e.to_string()))
        .transpose()?;
    let max_tex = flag_value(args, "--max-tex")?
        .map(|s| s.parse::<u32>().map_err(|e| e.to_string()))
        .transpose()?;
    let all_bundles = has_flag(args, "--all-bundles");
    let with_deps = has_flag(args, "--with-deps") || !all_bundles;

    let t0 = Instant::now();
    let ws = load_workspace_for_hierarchy(
        input,
        bundle_filter.as_deref(),
        all_bundles,
        with_deps,
    )?;

    let opts = GltfSceneOptions {
        max_texture_dim: max_tex,
        zero_root_transform: has_flag(args, "--zero-root"),
        skip_secondary_lods: has_flag(args, "--skip-secondary-lods"),
        shader_rules: profile_shader_rules(args)?,
        ..Default::default()
    };
    let reports = export_all_hierarchies_with_format(
        &ws,
        Path::new(out_dir),
        format,
        bundle_filter.as_deref(),
        limit,
        true,
        &opts,
    )
    .map_err(|e| e.to_string())?;
    println!(
        "Exported {} hierarchy {} target(s) to `{out_dir}` in {:.2?}",
        reports.len(),
        format.label(),
        t0.elapsed()
    );
    for r in reports.iter().take(15) {
        println!(
            "  -> {} ({} tris, {} mats, {} skins, {} anims)",
            r.output_path.display(),
            r.summary.triangle_count,
            r.summary.material_count,
            r.summary.skin_count,
            r.summary.animation_count
        );
    }
    Ok(())
}

fn cmd_export_prefab_or_scene(args: &[String], is_scene: bool) -> Result<(), String> {
    let subcmd = if is_scene { "export-scene" } else { "export-prefab" };
    let pos = positional_args(
        args,
        &["--name", "--bundle-filter"],
        &["--all-bundles", "--with-deps", "--unitypackage", "--no-companions"],
    );
    let input = pos
        .first()
        .ok_or_else(|| format!("{subcmd} requires <input> <out_dir_or_pkg>"))?;
    let out_target = pos
        .get(1)
        .ok_or_else(|| format!("{subcmd} requires <out_dir_or_pkg>"))?;
    let custom_name = flag_value(args, "--name")?;
    let bundle_filter = flag_value(args, "--bundle-filter")?;
    let all_bundles = has_flag(args, "--all-bundles");
    let with_deps = has_flag(args, "--with-deps") || !all_bundles;
    let as_unitypackage = has_flag(args, "--unitypackage") || out_target.ends_with(".unitypackage");
    let include_companions = !has_flag(args, "--no-companions");

    let t0 = Instant::now();
    let ws = load_workspace_for_hierarchy(
        input,
        bundle_filter.as_deref(),
        all_bundles,
        with_deps,
    )?;

    let groups = discover_hierarchy_groups(&ws, bundle_filter.as_deref());
    let mut roots: Vec<AssetRef> = groups.iter().flat_map(|g| g.roots.iter().copied()).collect();
    if roots.is_empty() {
        // Fallback: look for root Transform/RectTransform objects even without Meshes (UI/logic prefabs)
        for (fi, f) in ws.files.iter().enumerate() {
            for info in &f.file.objects {
                if matches!(info.type_id, 4 | 224)
                    && let Ok(obj) = read_object(f, info)
                    && obj
                        .class
                        .properties()
                        .get("m_Father")
                        .and_then(|v| v.as_object())
                        .and_then(|m| m.get("m_PathID"))
                        .and_then(devx_unity_io::extract_i64_field)
                        .unwrap_or(0)
                        == 0
                {
                    roots.push(AssetRef {
                        file_index: fi,
                        path_id: info.path_id,
                    });
                }
            }
        }
    }
    if roots.is_empty() {
        return Err("no root GameObject/Transform hierarchy found for prefab/scene export".to_owned());
    }

    let stem = custom_name.unwrap_or_else(|| {
        groups
            .first()
            .map(|g| g.stem.clone())
            .unwrap_or_else(|| {
                let src = roots
                    .first()
                    .and_then(|r| ws.get_file(r.file_index))
                    .map(|f| f.virtual_path.as_str())
                    .unwrap_or("Exported");
                derive_bundle_stem(src, 0)
            })
    });

    let opts = PrefabExportOptions {
        is_scene,
        include_companion_assets: include_companions,
        ..Default::default()
    };
    let out_path = Path::new(out_target);
    let rep = if as_unitypackage {
        let pkg_path = if out_path.extension().is_some() {
            out_path.to_path_buf()
        } else {
            out_path.with_extension("unitypackage")
        };
        let b = export_prefab_unitypackage(&ws, &roots, &stem, &pkg_path, &opts)
            .map_err(|e| e.to_string())?;
        println!(
            "Exported `.unitypackage` `{}` ({} YAML objects, {} GameObjects, {} materials, {} textures, {} meshes) in {:.2?}",
            pkg_path.display(),
            b.object_count,
            b.game_object_count,
            b.material_count,
            b.texture_count,
            b.mesh_count,
            t0.elapsed(),
        );
        b
    } else {
        let b = export_prefab_to_dir(&ws, &roots, &stem, out_path, &opts)
            .map_err(|e| e.to_string())?;
        println!(
            "Exported `{}` to `{}` ({} YAML objects, {} GameObjects, {} materials, {} textures, {} meshes) in {:.2?}",
            b.root_file_name,
            out_path.display(),
            b.object_count,
            b.game_object_count,
            b.material_count,
            b.texture_count,
            b.mesh_count,
            t0.elapsed(),
        );
        b
    };
    let _ = rep;
    Ok(())
}

/// The shader names of the game profile that `--profile` names; none without the flag.
fn profile_shader_rules(args: &[String]) -> Result<ShaderRules, String> {
    match flag_value(args, "--profile")? {
        Some(path) => Ok(Profile::read(Path::new(&path))?.shaders),
        None => Ok(ShaderRules::default()),
    }
}

/// The options that the flags of `export-bevy` ask for.
fn bevy_options(args: &[String]) -> Result<BevyExportOptions, String> {
    let mut opts = BevyExportOptions::default();
    if let Some(name) = flag_value(args, "--name")? {
        opts.project_name = name;
    }
    opts.scene_filters = flag_values(args, "--scene")?;
    opts.character_filters = flag_values(args, "--char")?;
    opts.prop_filters = flag_values(args, "--prop")?;
    opts.anim_filters = flag_values(args, "--anim")?;
    opts.audio_filters = flag_values(args, "--audio")?;
    opts.ui_sprite_filters = flag_values(args, "--ui-sprite")?;
    opts.preserve_sprite_bundle_subdir = has_flag(args, "--ui-sprite-subdirs");
    opts.ui_panel_filters = flag_values(args, "--ui-panel")?;
    opts.assets_only = has_flag(args, "--assets-only");
    opts.shader_rules = profile_shader_rules(args)?;
    // Explicit `--max-*` flags below still apply on top of `--all`.
    if has_flag(args, "--all") {
        opts.remove_limits();
    }
    if let Some(v) = flag_value(args, "--max-scenes")? {
        opts.max_scenes = Some(v.parse::<usize>().map_err(|e| e.to_string())?);
    }
    if let Some(v) = flag_value(args, "--max-chars")? {
        opts.max_characters = Some(v.parse::<usize>().map_err(|e| e.to_string())?);
    }
    if let Some(v) = flag_value(args, "--max-props")? {
        opts.max_props = Some(v.parse::<usize>().map_err(|e| e.to_string())?);
    }
    if let Some(v) = flag_value(args, "--max-audio")? {
        opts.max_audio = Some(v.parse::<usize>().map_err(|e| e.to_string())?);
    }
    if let Some(v) = flag_value(args, "--max-fonts")? {
        opts.max_fonts = Some(v.parse::<usize>().map_err(|e| e.to_string())?);
    }
    if let Some(v) = flag_value(args, "--max-ui-sprites")? {
        opts.max_ui_sprites = Some(v.parse::<usize>().map_err(|e| e.to_string())?);
    }
    if let Some(v) = flag_value(args, "--max-ui-panels")? {
        opts.max_ui_panels = Some(v.parse::<usize>().map_err(|e| e.to_string())?);
    }
    if let Some(v) = flag_value(args, "--max-tex")? {
        opts.max_texture_dim = Some(v.parse::<u32>().map_err(|e| e.to_string())?);
    }
    Ok(opts)
}

fn cmd_export_bevy(args: &[String]) -> Result<(), String> {
    let pos = positional_args(
        args,
        &[
            "--name",
            "--scene",
            "--char",
            "--prop",
            "--anim",
            "--audio",
            "--ui-sprite",
            "--ui-panel",
            "--max-scenes",
            "--max-chars",
            "--max-props",
            "--max-audio",
            "--max-fonts",
            "--max-ui-sprites",
            "--max-ui-panels",
            "--max-tex",
            "--profile",
        ],
        &["--all", "--assets-only", "--ui-sprite-subdirs"],
    );
    let input = pos.first().ok_or("export-bevy requires <input> <out_dir>")?;
    let out_dir = pos.get(1).ok_or("export-bevy requires <out_dir>")?;

    let opts = bevy_options(args)?;

    let t0 = Instant::now();
    let mut ws = load_path_with_options(input, WorkspaceLoadOptions::default())
        .map_err(|e| e.to_string())?;
    let rep = export_bevy_project(&mut ws, Path::new(out_dir), &opts).map_err(|e| e.to_string())?;
    let m = &rep.manifest;
    println!(
        "Generated Bevy 0.20 project `{}` at `{}` in {:.2?}",
        m.project_name,
        rep.output_dir.display(),
        t0.elapsed()
    );
    println!(
        "  scenes: {} | runtime_scenes: {} | characters: {} | props: {} | audio: {} | fonts: {} | ui_sprites: {} | ui_panels: {}",
        m.scenes.len(),
        m.runtime_scenes.len(),
        m.characters.len(),
        m.props.len(),
        m.audio.len(),
        m.fonts.len(),
        m.ui_sprites.len(),
        m.ui_panels.len(),
    );
    for (class, count) in &rep.object_counts {
        println!(
            "  {class}: {} discovered | {} written | {} lost",
            count.discovered, count.written, count.lost,
        );
    }
    let lost_groups = rep.losses.iter().filter(|l| l.stage == "group").count();
    println!(
        "  hierarchy groups: {} discovered | {} exported | {lost_groups} lost",
        rep.discovered_groups,
        m.scenes.len() + m.runtime_scenes.len() + m.characters.len() + m.props.len(),
    );
    let mut kinds = BTreeMap::new();
    for loss in &rep.losses {
        *kinds.entry(loss.reason.split(':').next().unwrap_or_default()).or_insert(0_usize) += 1;
    }
    let kinds: Vec<_> = kinds.iter().map(|(kind, n)| format!("{kind} {n}")).collect();
    println!(
        "  losses: {} [{}] -> {}",
        rep.losses.len(),
        kinds.join(", "),
        rep.output_dir.join("assets/losses.json").display(),
    );
    for l in rep.losses.iter().filter(|l| !l.is_cap_or_filter()).take(10) {
        eprintln!("  loss: {} {} {} ({}): {}", l.source_file, l.path_id, l.class, l.stage, l.reason);
    }
    for w in rep.warnings.iter().take(10) {
        eprintln!("  warn: {w}");
    }
    Ok(())
}

const DISASM_VALUE_FLAGS: &[&str] = &["--max-insns"];
const DISASM_BOOL_FLAGS: &[&str] = &[
    "--no-hex",
    "--no-cfg",
    "--no-annotations",
    "--no-field-names",
];

fn il2cpp_report_from_workspace(
    input: &str,
    ws: &devx_unity_io::UnityWorkspaceData,
) -> Result<Il2CppDumpReport, String> {
    let scripts = ScriptsIndex::from_workspace(ws);
    if let Some(report) = scripts.il2cpp_recovered {
        return Ok(report);
    }
    let reason = scripts
        .il2cpp_error
        .as_deref()
        .unwrap_or("no global-metadata.dat + IL2CPP native binary found in workspace");
    Err(format!("IL2CPP recovery failed for `{input}`: {reason}"))
}

fn load_il2cpp_report(input: &str) -> Result<Il2CppDumpReport, String> {
    let ws = load_path_with_options(input, WorkspaceLoadOptions::default())
        .map_err(|e| format!("failed to open `{input}`: {e}"))?;
    il2cpp_report_from_workspace(input, &ws)
}

fn parse_disasm_options(args: &[String]) -> Result<Il2CppDisasmOptions, String> {
    let mut opts = Il2CppDisasmOptions {
        hex_bytes: !has_flag(args, "--no-hex"),
        cfg: !has_flag(args, "--no-cfg"),
        annotations: !has_flag(args, "--no-annotations"),
        field_names: !has_flag(args, "--no-field-names"),
        ..Default::default()
    };
    if let Some(raw) = flag_value(args, "--max-insns")? {
        let parsed = raw
            .parse::<usize>()
            .map_err(|_| format!("invalid --max-insns value `{raw}`"))?;
        if parsed == 0 {
            return Err("--max-insns must be >= 1".to_owned());
        }
        opts.max_instructions = parsed;
    }
    Ok(opts)
}

fn parse_body_mode_flags(args: &[String]) -> Result<(bool, bool), String> {
    let (mut disasm, mut pseudo_c) = if let Some(raw) = flag_value(args, "--body-mode")? {
        match raw.trim().to_ascii_lowercase().as_str() {
            "off" | "none" => (false, false),
            "assembly" | "asm" | "disasm" => (true, false),
            "csharp" | "cs" | "pseudo-c" | "pseudoc" => (false, true),
            "both" | "all" => (true, true),
            other => {
                return Err(format!(
                    "invalid --body-mode `{other}` (expected off, assembly, csharp, or both)"
                ));
            }
        }
    } else {
        (false, false)
    };
    if has_flag(args, "--disasm") || has_flag(args, "--assembly") {
        disasm = true;
    }
    if has_flag(args, "--pseudo-c") {
        pseudo_c = true;
    }
    Ok((disasm, pseudo_c))
}

fn has_explicit_body_mode(args: &[String]) -> bool {
    args.iter().any(|a| {
        matches!(
            a.as_str(),
            "--body-mode" | "--pseudo-c" | "--disasm" | "--assembly"
        )
    })
}

fn parse_max_method_bytes(args: &[String]) -> Result<Option<usize>, String> {
    match flag_value(args, "--max-method-bytes")? {
        Some(raw) => raw
            .parse::<usize>()
            .map(Some)
            .map_err(|_| format!("invalid --max-method-bytes value `{raw}`")),
        None => Ok(None),
    }
}

/// Extracts method declaration + body blocks matching any target RVA from a
/// formatted `TypeDef` C# listing (`// RVA: 0xHEX ...`).
fn extract_method_blocks_by_rva(src: &str, target_rvas: &[u64]) -> Vec<String> {
    if target_rvas.is_empty() {
        return Vec::new();
    }
    let tags: Vec<String> = target_rvas
        .iter()
        .filter(|&&r| r != 0)
        .map(|r| format!("// RVA: 0x{r:X} "))
        .collect();
    if tags.is_empty() {
        return Vec::new();
    }

    let lines: Vec<&str> = src.lines().collect();
    let mut blocks = Vec::new();
    let mut i = 0usize;
    while i < lines.len() {
        if !tags.iter().any(|t| lines[i].contains(t.as_str())) {
            i += 1;
            continue;
        }
        // Pull preceding attribute lines (`\t[Attr]`) immediately attached to this method.
        let mut start = i;
        while start > 0 && lines[start - 1].trim_start().starts_with('[') {
            start -= 1;
        }
        let mut j = i + 1;
        let mut depth: i32 = 0;
        let mut seen_open = false;
        while j < lines.len() {
            let trimmed = lines[j].trim();
            if !seen_open && trimmed.ends_with(';') && !trimmed.starts_with("//") {
                j += 1;
                break;
            }
            for ch in lines[j].chars() {
                if ch == '{' {
                    depth += 1;
                    seen_open = true;
                } else if ch == '}' {
                    depth -= 1;
                }
            }
            j += 1;
            if seen_open && depth <= 0 {
                break;
            }
        }
        blocks.push(lines[start..j].join("\n"));
        i = j;
    }
    blocks
}

fn cmd_dump_il2cpp(args: &[String]) -> Result<(), String> {
    let mut value_flags = vec![
        "--body-mode",
        "--max-method-bytes",
        "--filter-asm",
        "--filter-type",
    ];
    value_flags.extend_from_slice(DISASM_VALUE_FLAGS);
    let mut bool_flags = vec!["--pseudo-c", "--fold-ifix", "--full-dump", "--dummy-dll", "--disasm", "--assembly"];
    bool_flags.extend_from_slice(DISASM_BOOL_FLAGS);

    let pos = positional_args(args, &value_flags, &bool_flags);
    let input = pos.first().ok_or("dump-il2cpp requires <input> <out_dir>")?;
    let out_dir = pos.get(1).ok_or("dump-il2cpp requires <out_dir>")?;

    let (include_disassembly, include_pseudo_c) = parse_body_mode_flags(args)?;
    let max_method_bytes = parse_max_method_bytes(args)?;
    let disasm = parse_disasm_options(args)?;
    let include_assemblies = flag_values(args, "--filter-asm")?;
    let raw_type_filters = flag_values(args, "--filter-type")?;

    let t0 = Instant::now();
    let report = load_il2cpp_report(input)?;
    if include_disassembly && !report.arch_has_native_code {
        eprintln!(
            "  note: {} does not expose native code; skipping disassembly",
            report.arch
        );
    }

    let include_types = if raw_type_filters.is_empty() {
        Vec::new()
    } else {
        resolve_il2cpp_type_filters(&report, &include_assemblies, &raw_type_filters)?
    };
    let full_dump = has_flag(args, "--full-dump");

    let cfg = Il2CppExportConfig {
        write_dummy_dlls: has_flag(args, "--dummy-dll"),
        include_pseudo_c,
        fold_ifix_wrappers: has_flag(args, "--fold-ifix"),
        max_method_bytes,
        include_disassembly,
        disasm,
        include_assemblies,
        include_types,
        filter_headers: !full_dump,
        full_dump,
        ..Il2CppExportConfig::default()
    };
    let written = report
        .write_full_dump(Path::new(out_dir), &cfg, |msg| println!("  {msg}"))
        .map_err(|e| e.to_string())?;
    println!(
        "Dumped IL2CPP ({} | metadata v{} | {} images, {} types, {} methods) to `{}` ({} artifacts) in {:.2?}",
        report.binary_format,
        report.metadata_version,
        report.images.len(),
        report.types.len(),
        report.total_method_count,
        out_dir,
        written.len(),
        t0.elapsed(),
    );
    Ok(())
}

fn cmd_export_unity_project(args: &[String]) -> Result<(), String> {
    let pos = positional_args(
        args,
        &["--bundle-filter", "--max-scenes", "--max-prefabs"],
        &["--all-bundles", "--no-scripts"],
    );
    let input = pos
        .first()
        .ok_or("export-unity-project requires <input> <out_dir>")?;
    let out_dir = pos
        .get(1)
        .ok_or("export-unity-project requires <out_dir>")?;

    let mut opts = UnityProjectExportOptions {
        bundle_filter: flag_value(args, "--bundle-filter")?,
        load_all_bundles: has_flag(args, "--all-bundles"),
        include_scripts: !has_flag(args, "--no-scripts"),
        ..Default::default()
    };
    if let Some(v) = flag_value(args, "--max-scenes")? {
        opts.max_scenes = v.parse::<usize>().map_err(|e| e.to_string())?;
    }
    if let Some(v) = flag_value(args, "--max-prefabs")? {
        opts.max_prefabs = v.parse::<usize>().map_err(|e| e.to_string())?;
    }

    let t0 = Instant::now();
    let mut ws = load_path_with_options(input, WorkspaceLoadOptions::default())
        .map_err(|e| e.to_string())?;
    let report = export_unity_project(&mut ws, Path::new(out_dir), &opts)
        .map_err(|e| e.to_string())?;
    println!("Exported {} to `{out_dir}` in {:.2?}", report.summary_line(), t0.elapsed());
    for w in report.warnings.iter().take(10) {
        println!("  warn: {w}");
    }
    Ok(())
}

fn resolve_il2cpp_type_filters(
    report: &Il2CppDumpReport,
    asm_filters: &[String],
    raw_patterns: &[String],
) -> Result<Vec<String>, String> {
    let patterns = expand_pipe_filters(raw_patterns);
    let mut resolved = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for pat in &patterns {
        let p_low = pat.to_ascii_lowercase();
        let mut matched_for_pat = Vec::new();
        for td in &report.types {
            if !asm_filters.is_empty() && !matches_pipe_filter(&td.assembly_name, asm_filters) {
                continue;
            }
            if td.full_name.eq_ignore_ascii_case(pat) || td.name.eq_ignore_ascii_case(pat) {
                matched_for_pat.push(dumper_name(td));
            }
        }
        if matched_for_pat.is_empty() {
            for td in &report.types {
                if !asm_filters.is_empty() && !matches_pipe_filter(&td.assembly_name, asm_filters) {
                    continue;
                }
                if td.full_name.to_ascii_lowercase().contains(&p_low)
                    || td.name.to_ascii_lowercase().contains(&p_low)
                {
                    matched_for_pat.push(dumper_name(td));
                }
            }
        }
        if matched_for_pat.is_empty() {
            eprintln!("  note: --filter-type `{pat}` matched 0 types");
        }
        for full in matched_for_pat {
            if seen.insert(full.clone()) {
                resolved.push(full);
            }
        }
    }
    if resolved.is_empty() {
        return Err(format!(
            "no IL2CPP types matched --filter-type {:?}; use `disasm-il2cpp --search <substr>` to inspect type names",
            raw_patterns
        ));
    }
    eprintln!(
        "  filter-type resolved {} matching type(s): {:?}",
        resolved.len(),
        resolved.iter().take(10).collect::<Vec<_>>()
    );
    Ok(resolved)
}

/// The spelling the dumper's type filter matches: it has no `Outer/Inner` form.
fn dumper_name(td: &Il2CppRecoveredType) -> String {
    if td.full_name.contains('/') {
        td.name.clone()
    } else {
        td.full_name.clone()
    }
}

/// One of the types whose name is exactly `query`: the only one, or the only
/// one that is not nested. Otherwise an error that lists them.
fn pick_exact<'a>(
    query: &str,
    exact: &[&'a Il2CppRecoveredType],
) -> Result<&'a Il2CppRecoveredType, String> {
    let top_level: Vec<&'a Il2CppRecoveredType> = exact
        .iter()
        .copied()
        .filter(|td| !td.full_name.contains('/'))
        .collect();
    match (exact, top_level.as_slice()) {
        (&[only], _) | (_, &[only]) => Ok(only),
        _ => {
            let preview: Vec<String> = exact
                .iter()
                .take(12)
                .map(|t| format!("{} ({})", t.full_name, t.assembly_name))
                .collect();
            Err(format!(
                "`{query}` names {} types; use the full name, for example: {}",
                exact.len(),
                preview.join(", ")
            ))
        }
    }
}

fn find_il2cpp_type<'a>(
    report: &'a Il2CppDumpReport,
    asm_filter: Option<&str>,
    query: &str,
) -> Result<&'a Il2CppRecoveredType, String> {
    let asm = asm_filter.unwrap_or("");
    if let Some((ns, cls)) = query.rsplit_once('.')
        && let Some(td) = report.find_type(asm, ns, cls)
    {
        return Ok(td);
    }
    if let Some(td) = report.find_type(asm, "", query) {
        return Ok(td);
    }

    let q_lower = query.to_ascii_lowercase();
    let asm_lower = asm_filter.map(|a| a.to_ascii_lowercase());
    let matches_asm = |td: &Il2CppRecoveredType| {
        asm_lower
            .as_deref()
            .is_none_or(|a| td.assembly_name.to_ascii_lowercase().contains(a))
    };

    let exact: Vec<&Il2CppRecoveredType> = report
        .types
        .iter()
        .filter(|td| {
            matches_asm(td)
                && (td.full_name.to_ascii_lowercase() == q_lower
                    || td.name.to_ascii_lowercase() == q_lower)
        })
        .collect();
    if !exact.is_empty() {
        return pick_exact(query, &exact);
    }

    let partial: Vec<&Il2CppRecoveredType> = report
        .types
        .iter()
        .filter(|td| {
            matches_asm(td)
                && (td.full_name.to_ascii_lowercase().contains(&q_lower)
                    || td.name.to_ascii_lowercase().contains(&q_lower))
        })
        .collect();
    match partial.as_slice() {
        [single] => Ok(single),
        [] => Err(format!("no IL2CPP type matching `{query}`")),
        many => {
            let preview: Vec<String> = many
                .iter()
                .take(8)
                .map(|t| format!("{} ({})", t.full_name, t.assembly_name))
                .collect();
            eprintln!(
                "  note: `{query}` matched {} types, picking `{}` (candidates: {})",
                many.len(),
                many[0].full_name,
                preview.join(", ")
            );
            Ok(many[0])
        }
    }
}

fn print_disassembly_report(
    rep: &devx_scripts::il2cpp::DisassembledMethodReport,
    header_hint: Option<&str>,
) {
    let label = rep
        .method_name
        .as_deref()
        .or(header_hint)
        .unwrap_or("<subroutine>");
    let thumb_note = if rep.thumb { " [Thumb]" } else { "" };
    println!(
        "=== {label} | {}{} | RVA 0x{:X} (clean 0x{:X}) | VA 0x{:X} | File 0x{:X} | {} insns / {} bytes ===",
        rep.arch,
        thumb_note,
        rep.rva,
        rep.clean_rva,
        rep.va,
        rep.file_offset,
        rep.instruction_count,
        rep.byte_size
    );
    println!("{}", rep.text);
}

fn format_method_flags(m: &Il2CppMethodEntry) -> String {
    let mut tags = Vec::new();
    if m.is_static {
        tags.push("static");
    }
    if m.is_abstract {
        tags.push("abstract");
    }
    if m.thumb {
        tags.push("thumb");
    }
    if tags.is_empty() {
        String::new()
    } else {
        format!(" [{}]", tags.join(","))
    }
}

fn cmd_disasm_il2cpp(args: &[String]) -> Result<(), String> {
    let mut value_flags = vec![
        "--type",
        "--search",
        "--method",
        "--rva",
        "--asm",
        "--limit",
        "--body-mode",
        "--max-method-bytes",
    ];
    value_flags.extend_from_slice(DISASM_VALUE_FLAGS);
    let mut bool_flags = vec!["--all", "--pseudo-c", "--fold-ifix", "--disasm", "--assembly"];
    bool_flags.extend_from_slice(DISASM_BOOL_FLAGS);

    let pos = positional_args(args, &value_flags, &bool_flags);
    let input = pos.first().ok_or("disasm-il2cpp requires <input>")?;

    let rva_flag = flag_value(args, "--rva")?;
    let type_flags = expand_pipe_filters(&flag_values(args, "--type")?);
    let search_flags = expand_pipe_filters(&flag_values(args, "--search")?);
    let method_flag = flag_value(args, "--method")?;
    let asm_flag = flag_value(args, "--asm")?;
    let disasm_all = has_flag(args, "--all");
    let fold_ifix = has_flag(args, "--fold-ifix");
    let max_method_bytes = parse_max_method_bytes(args)?;
    let explicit_body_mode = has_explicit_body_mode(args);
    let (want_disasm, want_pseudo) = if explicit_body_mode {
        parse_body_mode_flags(args)?
    } else {
        (true, false)
    };
    let explicit_limit = flag_value(args, "--limit")?;
    let limit = match explicit_limit {
        Some(ref raw) => raw
            .parse::<usize>()
            .map_err(|_| format!("invalid --limit value `{raw}`"))?
            .max(1),
        None => 20,
    };

    if rva_flag.is_none() && type_flags.is_empty() && search_flags.is_empty() {
        return Err("disasm-il2cpp requires --rva <0xHEX>, --type <TypeName>, or --search <substr>".to_owned());
    }

    let disasm_opts = parse_disasm_options(args)?;
    let report = load_il2cpp_report(input)?;

    if !search_flags.is_empty() && rva_flag.is_none() && type_flags.is_empty() {
        let search_limit = if explicit_limit.is_some() {
            limit
        } else if disasm_all {
            usize::MAX
        } else {
            100
        };
        let mut matches: Vec<&Il2CppRecoveredType> = report
            .types
            .iter()
            .filter(|td| {
                asm_flag
                    .as_deref()
                    .is_none_or(|a| td.assembly_name.to_ascii_lowercase().contains(&a.to_ascii_lowercase()))
                    && matches_pipe_filter(&td.full_name, &search_flags)
            })
            .collect();
        matches.sort_by(|a, b| a.full_name.cmp(&b.full_name));
        println!(
            "IL2CPP types matching {:?}: {} hit(s) (showing up to {search_limit})",
            search_flags,
            matches.len()
        );
        for td in matches.iter().take(search_limit) {
            println!(
                "  #{} {} {} ({}, {}f, {}m)",
                td.type_def_index, td.kind, td.full_name, td.assembly_name, td.fields.len(), td.method_count
            );
        }
        return Ok(());
    }

    if !report.arch_has_native_code {
        return Err(format!(
            "{} ({}) has no native machine code to disassemble",
            report.binary_format, report.arch
        ));
    }
    report
        .set_max_method_bytes(max_method_bytes)
        .map_err(|e| e.to_string())?;
    report
        .set_fold_ifix_wrappers(fold_ifix)
        .map_err(|e| e.to_string())?;

    let first_type_query = type_flags.first().map(String::as_str);
    let resolved_type = first_type_query
        .map(|q| find_il2cpp_type(&report, asm_flag.as_deref(), q))
        .transpose()?;

    if let Some(rva_raw) = rva_flag {
        let rva = parse_rva_hex(&rva_raw).map_err(|e| e.to_string())?;
        let mut type_hint = resolved_type.map(|t| t.type_def_index);
        let mut method_hint = if let Some(td) = resolved_type {
            report
                .list_type_methods(td.type_def_index)
                .ok()
                .and_then(|ms| {
                    ms.into_iter()
                        .find(|m| m.rva == rva || (m.rva & !1) == (rva & !1))
                })
                .map(|m| m.method_def_index)
        } else {
            None
        };
        if let Some((owner_td, owner_md)) = (type_hint.is_none() || method_hint.is_none())
            .then(|| report.find_method_owner_by_rva(rva).ok().flatten())
            .flatten()
        {
            type_hint.get_or_insert(owner_td);
            method_hint.get_or_insert(owner_md);
        }
        if want_disasm || !want_pseudo {
            let disasm = report
                .disassemble_rva(rva, type_hint, method_hint, &disasm_opts)
                .map_err(|e| e.to_string())?;
            print_disassembly_report(&disasm, resolved_type.map(|t| t.full_name.as_str()));
        }
        if want_pseudo {
            if let Some(td_idx) = type_hint {
                let src = report
                    .format_type_source(td_idx, false, true, &disasm_opts)
                    .map_err(|e| e.to_string())?;
                let blocks = extract_method_blocks_by_rva(&src, &[rva]);
                if blocks.is_empty() {
                    println!("{src}");
                } else {
                    for b in blocks {
                        println!("{b}");
                    }
                }
            } else {
                eprintln!(
                    "note: RVA 0x{rva:X} does not match a managed method start; skipping Pseudo-C output"
                );
            }
        }
        return Ok(());
    }

    let mut target_types: Vec<&Il2CppRecoveredType> = Vec::with_capacity(type_flags.len());
    for q in &type_flags {
        target_types.push(find_il2cpp_type(&report, asm_flag.as_deref(), q)?);
    }

    let method_alts: Vec<String> = method_flag
        .as_deref()
        .map(|s| {
            s.split('|')
                .map(|p| p.trim().to_ascii_lowercase())
                .filter(|p| !p.is_empty())
                .collect()
        })
        .unwrap_or_default();

    for (ti, td) in target_types.iter().enumerate() {
        if ti > 0 {
            println!();
        }
        let methods = report
            .list_type_methods(td.type_def_index)
            .map_err(|e| e.to_string())?;
        println!(
            "Type {} ({}, {}, {} methods):",
            td.full_name,
            td.assembly_name,
            report.arch,
            methods.len()
        );

        let list_only = method_flag.is_none()
            && !disasm_all
            && !want_pseudo
            && !(explicit_body_mode && want_disasm);
        if list_only {
            for (i, m) in methods.iter().enumerate() {
                println!(
                    "  [{i:>2}] RVA 0x{:<8X} | VA 0x{:<10X} | Size {:>5}{} | {}",
                    m.rva,
                    m.va,
                    m.body_size,
                    format_method_flags(m),
                    m.signature
                );
            }
            continue;
        }

        let selected: Vec<&Il2CppMethodEntry> = if !method_alts.is_empty() {
            let exact: Vec<&Il2CppMethodEntry> = methods
                .iter()
                .filter(|m| {
                    let ml = m.name.to_ascii_lowercase();
                    method_alts.contains(&ml)
                })
                .collect();
            if !exact.is_empty() {
                exact
            } else {
                methods
                    .iter()
                    .filter(|m| {
                        let nl = m.name.to_ascii_lowercase();
                        let sl = m.signature.to_ascii_lowercase();
                        method_alts
                            .iter()
                            .any(|alt| nl.contains(alt) || sl.contains(alt))
                    })
                    .collect()
            }
        } else {
            methods.iter().collect()
        };

        if selected.is_empty() {
            return Err(format!(
                "no methods on `{}` matching `{}`",
                td.full_name,
                method_flag.as_deref().unwrap_or("")
            ));
        }

        if want_pseudo {
            let src = report
                .format_type_source(td.type_def_index, want_disasm, true, &disasm_opts)
                .map_err(|e| e.to_string())?;
            if method_flag.is_some() {
                let target_rvas: Vec<u64> = selected.iter().take(limit).map(|m| m.rva).collect();
                let blocks = extract_method_blocks_by_rva(&src, &target_rvas);
                if blocks.is_empty() {
                    println!("{src}");
                } else {
                    for b in blocks {
                        println!("{b}\n");
                    }
                }
            } else {
                println!("{src}");
            }
            continue;
        }

        let mut shown = 0usize;
        for m in selected {
            if m.rva == 0 || m.is_abstract {
                println!(
                    "=== {} :: {} (no native body: RVA 0x{:X}{}) ===",
                    td.full_name,
                    m.signature,
                    m.rva,
                    format_method_flags(m)
                );
                continue;
            }
            if shown >= limit {
                println!("... reached --limit {limit}; pass a larger --limit or --method filter");
                break;
            }
            let disasm = report
                .disassemble_rva(
                    m.rva,
                    Some(td.type_def_index),
                    Some(m.method_def_index),
                    &disasm_opts,
                )
                .map_err(|e| e.to_string())?;
            print_disassembly_report(&disasm, Some(&m.signature));
            shown += 1;
        }
    }
    Ok(())
}

fn cmd_decode_oc(args: &[String]) -> Result<(), String> {
    let pos = positional_args(
        args,
        &["--filter", "--raw"],
        &["--summary", "--strict", "--compact"],
    );
    let input = pos.first().ok_or("decode-oc requires <input> <out_dir>")?;
    let out_dir = pos.get(1).ok_or("decode-oc requires <out_dir>")?;
    let filters: Vec<String> = expand_pipe_filters(&flag_values(args, "--filter")?)
        .into_iter()
        .map(|s| s.to_ascii_lowercase())
        .collect();
    let raw_filters: Vec<String> = expand_pipe_filters(&flag_values(args, "--raw")?)
        .into_iter()
        .map(|s| s.to_ascii_lowercase())
        .collect();
    let print_summary = has_flag(args, "--summary");
    let strict = has_flag(args, "--strict");
    let compact = has_flag(args, "--compact");

    let t0 = Instant::now();
    let ws = load_path_with_options(input, WorkspaceLoadOptions::default())
        .map_err(|e| format!("failed to open `{input}`: {e}"))?;
    let report = il2cpp_report_from_workspace(input, &ws)?;

    let mut oc_items: Vec<&devx_unity_io::RawArtifact> = ws
        .raw_artifacts
        .iter()
        .filter(|art| {
            let low = art.virtual_path.to_ascii_lowercase();
            low.ends_with(".oc")
                && (filters.is_empty() || filters.iter().any(|f| low.contains(f)))
        })
        .collect();
    oc_items.sort_by(|a, b| a.virtual_path.cmp(&b.virtual_path));

    let oc_inputs: Vec<devx_scripts::oc::OcFileInput<'_>> = oc_items
        .iter()
        .map(|art| devx_scripts::oc::OcFileInput {
            virtual_path: &art.virtual_path,
            bytes: &art.bytes,
        })
        .collect();

    let decoded = devx_scripts::oc::decode_oc_batch(
        &report,
        &oc_inputs,
        devx_scripts::oc::OcDecodeOptions {
            strict_pipe_values: strict,
        },
    )
    .map_err(|e| e.to_string())?;

    let out_root = Path::new(out_dir);
    std::fs::create_dir_all(out_root)
        .map_err(|e| format!("failed to create `{out_dir}`: {e}"))?;

    let mut total_records = 0usize;
    let mut dirty_tables = 0usize;
    let mut table_summaries = Vec::with_capacity(decoded.tables.len());
    for table in &decoded.tables {
        total_records += table.records.len();
        if table.dirty_pipe_cells > 0 {
            dirty_tables += 1;
        }
        let payload = serde_json::json!({
            "type": table.type_full_name,
            "source_path": table.source_path,
            "singleton": table.is_singleton,
            "count": table.records.len(),
            "pipe_fields": table.pipe_fields,
            "dirty_pipe_cells": table.dirty_pipe_cells,
            "records": table.records,
        });
        let dest = out_root.join(format!("{}.json", table.file_stem));
        let json_bytes = if compact {
            serde_json::to_vec(&payload)
        } else {
            serde_json::to_vec_pretty(&payload)
        }
        .map_err(|e| e.to_string())?;
        std::fs::write(&dest, json_bytes)
            .map_err(|e| format!("failed to write `{}`: {e}", dest.display()))?;

        if print_summary {
            println!(
                "  {:<36} | {:>5} rec(s) | {:>7} B | pipe={:?}",
                table.file_stem,
                table.records.len(),
                table.byte_len,
                table.pipe_fields
            );
        }
        table_summaries.push(serde_json::json!({
            "file_stem": table.file_stem,
            "type": table.type_full_name,
            "count": table.records.len(),
            "byte_len": table.byte_len,
            "singleton": table.is_singleton,
            "pipe_fields": table.pipe_fields,
            "dirty_pipe_cells": table.dirty_pipe_cells,
        }));
    }

    let summary_payload = serde_json::json!({
        "decoded_count": decoded.tables.len(),
        "total_records": total_records,
        "skipped_unmatched": decoded.skipped_unmatched,
        "errors": decoded.errors,
        "tables": table_summaries,
    });
    // A run over a few tables keeps what earlier runs listed.
    let previous = std::fs::read(out_root.join("_summary.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    let summary_payload = devx_scripts::oc::merge_summary(previous.as_ref(), summary_payload);
    std::fs::write(
        out_root.join("_summary.json"),
        serde_json::to_vec_pretty(&summary_payload).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;

    let mut copied_raw = 0usize;
    if !raw_filters.is_empty() {
        for art in &ws.raw_artifacts {
            let low = art.virtual_path.to_ascii_lowercase();
            if !low.ends_with(".oc") && raw_filters.iter().any(|f| low.contains(f)) {
                let leaf = art.virtual_path.rsplit('/').next().unwrap_or("raw.bin");
                let leaf_low = leaf.to_ascii_lowercase();
                if leaf_low.starts_with("scenecell")
                    && leaf_low.ends_with(".obj")
                    && let Ok(parsed) = serde_json::from_slice::<serde_json::Value>(&art.bytes)
                    && let Some(list) = parsed.get("sceneList").and_then(|v| v.as_array())
                {
                    let non_empty: Vec<&serde_json::Value> = list
                        .iter()
                        .filter(|c| {
                            c.get("smallSceneList")
                                .and_then(|s| s.as_array())
                                .is_some_and(|a| !a.is_empty())
                        })
                        .collect();
                    let compact_json = serde_json::json!({ "cells": non_empty });
                    if let Ok(bytes) = serde_json::to_vec(&compact_json) {
                        let json_stem = leaf.strip_suffix(".obj").unwrap_or(leaf);
                        let _ = std::fs::write(out_root.join(format!("{json_stem}.json")), bytes);
                    }
                }
                let dest = out_root.join(leaf);
                std::fs::write(&dest, &*art.bytes)
                    .map_err(|e| format!("failed to write raw `{}`: {e}", dest.display()))?;
                copied_raw += 1;
            }
        }
    }

    println!(
        "Decoded {} .oc table(s) ({} records, {} raw file(s), {} skipped non-cfg, {} error(s), {} table(s) with non-numeric pipe cells) to `{}` in {:.2?}",
        decoded.tables.len(),
        total_records,
        copied_raw,
        decoded.skipped_unmatched.len(),
        decoded.errors.len(),
        dirty_tables,
        out_dir,
        t0.elapsed()
    );
    for skip in decoded.skipped_unmatched.iter().take(10) {
        eprintln!("  skip (no cfg.* schema): {skip}");
    }
    for err in decoded.errors.iter().take(10) {
        eprintln!("  error: {}: {}", err.source_path, err.message);
    }
    if strict && !decoded.errors.is_empty() {
        return Err(format!("decode-oc failed with {} error(s) in --strict mode", decoded.errors.len()));
    }
    Ok(())
}

fn cmd_decode_sceneinfo(args: &[String]) -> Result<(), String> {
    let mut dirs: Vec<PathBuf> = positional_args(args, &["--config", "--bounds", "--maps"], &[])
        .into_iter()
        .map(PathBuf::from)
        .collect();
    if let Some(flag) = dirs.iter().find(|d| d.to_string_lossy().starts_with("--")) {
        return Err(format!("decode-sceneinfo: unknown flag `{}`", flag.display()));
    }
    let out_dir = dirs.pop().filter(|_| !dirs.is_empty()).ok_or(
        "decode-sceneinfo requires <sceneinfo_dir>... <out_dir>",
    )?;
    let required = |flag: &str| {
        flag_value(args, flag)?
            .map(PathBuf::from)
            .ok_or_else(|| format!("decode-sceneinfo requires `{flag}`"))
    };
    let maps = match flag_value(args, "--maps")? {
        Some(list) => list
            .split(',')
            .map(|m| m.trim().parse().map_err(|_| format!("`{m}` is not a map number")))
            .collect::<Result<_, _>>()?,
        None => sceneinfo::MAPS.to_vec(),
    };
    let options = SceneinfoOptions {
        inputs: dirs,
        config: required("--config")?,
        bounds: required("--bounds")?,
        out_dir,
        maps,
    };
    for map in decode_sceneinfo(&options).map_err(|e| e.to_string())? {
        println!(
            "map{}: {} table(s), {} placements -> {} instances of {} prefabs, tiers {:?}, {} solid, {} walkable, {} loss record(s)",
            map.map_id,
            map.tables,
            map.placements,
            map.instances,
            map.prefabs,
            map.tiers,
            map.solid_walls,
            map.walkable_decks,
            map.losses.len()
        );
    }
    Ok(())
}

fn cmd_download_cdn(args: &[String]) -> Result<(), String> {
    let pos = positional_args(
        args,
        &["--mode", "--filter", "--pkg-type", "--jobs", "--limit", "--address-config"],
        &["--vehicles", "--list-only"],
    );
    let input = pos
        .first()
        .ok_or("download-cdn requires <apk_or_dir> [out_dir]")?;
    let list_only = has_flag(args, "--list-only");
    let out_dir = pos
        .get(1)
        .map(PathBuf::from);
    if !list_only && out_dir.is_none() {
        return Err("download-cdn requires <out_dir> unless --list-only is passed".to_owned());
    }

    let mode = match flag_value(args, "--mode")? {
        Some(raw) => CdnDownloadMode::parse(&raw)?,
        None => CdnDownloadMode::OurVersionMissing,
    };
    let vehicles_only = has_flag(args, "--vehicles");
    let filters = flag_values(args, "--filter")?;
    let pkg_type = match flag_value(args, "--pkg-type")? {
        Some(raw) => Some(
            raw.parse::<i32>()
                .map_err(|_| format!("invalid --pkg-type `{raw}`"))?,
        ),
        None => None,
    };
    let jobs = match flag_value(args, "--jobs")? {
        Some(raw) => raw
            .parse::<usize>()
            .map_err(|_| format!("invalid --jobs `{raw}`"))?
            .clamp(1, 16),
        None => 4,
    };
    let limit = match flag_value(args, "--limit")? {
        Some(raw) => Some(
            raw.parse::<usize>()
                .map_err(|_| format!("invalid --limit `{raw}`"))?,
        ),
        None => None,
    };
    let address_config_override = flag_value(args, "--address-config")?.map(PathBuf::from);

    let opts = CdnDownloadOptions {
        mode,
        filters,
        vehicles_only,
        pkg_type,
        jobs,
        limit,
        address_config_override,
    };

    let t0 = Instant::now();
    let plan = plan_cdn_download(Path::new(input), &opts).map_err(|e| e.to_string())?;
    println!("Official CDN base: {}", plan.res_base_url);
    println!("CDN FileList URL : {}", plan.filelist_url);
    if let Some(upd) = &plan.address_config.upd_server_address {
        let lan_note = if plan.address_config.upd_server_is_private_lan {
            " (internal private LAN IP — non-public; using public HTTP AndroidResAddr CDN)"
        } else {
            ""
        };
        println!("UpdServerAddress : {upd}{lan_note}");
    }
    if let Some(lv) = &plan.local_version {
        println!(
            "Local Version    : strV={} code={} codeVersion={}",
            lv.str_v, lv.code, lv.code_version
        );
    }
    if let Some(sv) = &plan.server_version {
        println!(
            "Server Version   : strV={} code={} codeVersion={}",
            sv.str_v, sv.code, sv.code_version
        );
    }
    println!(
        "Inventory        : in_apk={} .ab | apk_filelist={} | cdn_filelist={} | apk_res_divide={} | matched={} ({:.2} MB, mode={})",
        plan.local_asset_count,
        plan.local_filelist_count,
        plan.server_filelist_count,
        plan.version_dlc_path_count,
        plan.items.len(),
        plan.total_bytes as f64 / 1_000_000.0,
        mode.as_str(),
    );

    if list_only {
        println!("Category breakdown:");
        for (cat, (count, bytes)) in &plan.category_counts {
            println!("  {cat:<20} {count:>5} files  ({:>7.2} MB)", *bytes as f64 / 1_000_000.0);
        }
        println!("Sample items (up to 40):");
        for item in plan.items.iter().take(40) {
            println!(
                "  {:<52} {:>8.2} MB  pkgType={}  url={}",
                item.entry.path,
                item.entry.size as f64 / 1_000_000.0,
                item.entry.packege_type,
                item.url
            );
        }
        return Ok(());
    }

    let target_dir = out_dir.expect("checked above");
    let report = execute_cdn_download(
        &plan,
        &target_dir,
        jobs,
        Some(|ev: devx_exporter::cdn_download::CdnProgressEvent| {
            let tag = if ev.cached { "CACHED" } else { "OK" };
            println!(
                "[{}/{}] {tag:<6} {} ({:.2} MB)",
                ev.completed,
                ev.total,
                ev.path,
                ev.bytes as f64 / 1_000_000.0
            );
        }),
    )
    .map_err(|e| e.to_string())?;

    println!(
        "CDN download done in {:.2?}: downloaded={}, skipped_cached={}, failed={}, net_bytes={:.2} MB -> `{}`",
        t0.elapsed(),
        report.downloaded,
        report.skipped_existing,
        report.failed,
        report.bytes_downloaded as f64 / 1_000_000.0,
        report.output_dir.display()
    );
    for err in &report.errors {
        eprintln!("  error: {err}");
    }
    if report.failed > 0 {
        return Err(format!("download-cdn finished with {} failed file(s)", report.failed));
    }
    Ok(())
}

fn cmd_report(args: &[String]) -> Result<(), String> {
    if args[0] == "diff" {
        if args.iter().filter(|arg| arg.as_str() == "--tolerance").count() > 1 {
            return Err("expected a single --tolerance".into());
        }
        let pos = positional_args(&args[1..], &["--tolerance"], &[]);
        if pos.len() != 2 {
            return Err("diff requires expected and actual files".into());
        }
        let tolerance = flag_value(args, "--tolerance")?
            .unwrap_or_else(|| "0".into())
            .parse()
            .map_err(|_| "invalid tolerance")?;
        let diff =
            devx_validation::diff::compare(Path::new(&pos[0]), Path::new(&pos[1]), tolerance)?;
        println!(
            "{}",
            serde_json::to_string_pretty(&diff).map_err(|e| e.to_string())?
        );
        if diff.changed > 0 {
            return Err("differences exceed tolerance".into());
        }
    } else {
        let coverage = args[0] == "coverage";
        if coverage && has_flag(args, "--strict") {
            return Err("--strict is only supported by validate".into());
        }
        let pos = positional_args(&args[1..], &[], &["--strict"]);
        if pos.len() != 1 {
            return Err("expected one assets directory".into());
        }
        let report = devx_validation::audit(Path::new(&pos[0]))?;
        println!(
            "{}",
            if coverage {
                serde_json::to_string_pretty(&report.coverage)
            } else {
                serde_json::to_string_pretty(&report)
            }
            .map_err(|e| e.to_string())?
        );
        if !coverage
            && (report.failed()
                || has_flag(args, "--strict")
                    && (!report.warnings.is_empty()
                        || !report.unlisted_panels.is_empty()
                        || report.has_damage_losses()))
        {
            return Err("validation failed".into());
        }
    }
    Ok(())
}

/// The index in `dir`, built from the report and stored there when absent.
fn cached_index<R: std::borrow::Borrow<Il2CppDumpReport>>(
    dir: &Path,
    report: impl FnOnce() -> Result<R, String>,
) -> Result<devx_scripts::index::ScriptIndex, String> {
    if let Some(index) = devx_exporter::index_cache::load(dir)? {
        return Ok(index);
    }
    let index = devx_scripts::index::ScriptIndex::build(report()?.borrow())
        .map_err(|e| e.to_string())?;
    index
        .write_dir(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    Ok(index)
}

fn cmd_port(args: &[String]) -> Result<(), String> {
    use devx_exporter::port::{self, Ledger, Status};
    let flags = [
        "--game",
        "--dir",
        "--asm",
        "--cache",
        "--note",
        "--max-bytes",
    ];
    let pos = positional_args(args, &flags, &["--dry-run", "--accept-removed"]);
    let root = PathBuf::from(flag_value(args, "--dir")?.unwrap_or_else(|| "port".into()));
    let ledger = Ledger::new(&root);
    let io = |e: std::io::Error| e.to_string();
    // Checked files are recorded relative to the ledger's parent.
    let base = || {
        root.canonicalize()
            .ok()
            .and_then(|r| r.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| PathBuf::from("."))
    };
    match pos.as_slice() {
        [action, id] if action.as_str() == "verify" => port_verify(args, &ledger, &root, id),
        [action, tables @ .., input] if action.as_str() == "cfg" && !tables.is_empty() => {
            port_cfg(args, &ledger, tables, input)
        }
        [action, id] if action.as_str() == "accept" => {
            let (mut feature, paths) = port_checked(args, &ledger, &root, id)?;
            let captures = port::verify::accept(&mut feature, &paths)?;
            ledger.save(&feature).map_err(io)?;
            println!("{id}: accepted {}", captures.join(", "));
            Ok(())
        }
        [action, input] if action.as_str() == "plan" => port_plan(args, &ledger, input),
        [action, id, input] if action.as_str() == "brief" => port_brief(args, &ledger, id, input),
        [action, id, input] if action.as_str() == "install" => {
            port_install(args, &ledger, &root, id, input)
        }
        [action, id, input] if action.as_str() == "scaffold" => {
            port_scaffold(args, &ledger, &root, id, input)
        }
        [action] if action.as_str() == "next" => {
            let all = ledger.load_all().map_err(io)?;
            let feature = port::next(&all).ok_or("nothing is left that can be started")?;
            println!("{}", feature.id);
            Ok(())
        }
        [action] if action.as_str() == "status" => {
            let all = ledger.load_all().map_err(io)?;
            for (status, name) in Status::ALL {
                let count = all.values().filter(|f| f.status == status).count();
                println!("{name:<12}{count}");
            }
            println!("{:<12}{}", "total", all.len());
            let base = base();
            for feature in all.values().filter(|f| f.stale(&base)) {
                println!("stale: {}", feature.id);
            }
            Ok(())
        }
        [action, id] if action.as_str() == "show" => {
            let feature = ledger.load(id).map_err(io)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&feature).map_err(|e| e.to_string())?
            );
            for missing in feature.missing(&base()) {
                eprintln!("not done: {missing}");
            }
            Ok(())
        }
        [action, id] if action.as_str() == "done" => {
            let mut feature = ledger.load(id).map_err(io)?;
            let missing = feature.missing(&base());
            if !missing.is_empty() {
                return Err(format!("{id} is not done:\n  {}", missing.join("\n  ")));
            }
            feature.status = Status::Verified;
            ledger.save(&feature).map_err(io)?;
            Ok(())
        }
        [action, id] if action.as_str() == "block" => {
            let reason = flag_value(args, "--note")?.ok_or("port block requires --note <reason>")?;
            let mut feature = ledger.load(id).map_err(io)?;
            feature.status = Status::Blocked;
            feature.blocked = reason;
            ledger.save(&feature).map_err(io)?;
            Ok(())
        }
        _ => Err("port requires `plan <input>`, `install <id> <input>`, `brief <id> <input>`, `scaffold <id> <input>`, `verify <id>`, `accept <id>`, `cfg <Table>... <input>`, `next`, `status`, `show <id>`, `done <id>` or `block <id>`".into()),
    }
}

/// The feature and the directories `verify` and `accept` work in.
fn port_checked(
    args: &[String],
    ledger: &devx_exporter::port::Ledger,
    root: &Path,
    id: &str,
) -> Result<(devx_exporter::port::Feature, devx_exporter::port::verify::Paths), String> {
    let feature = ledger.load(id).map_err(|e| e.to_string())?;
    let game = PathBuf::from(flag_value(args, "--game")?.ok_or("this requires --game <dir>")?);
    Ok((
        feature,
        devx_exporter::port::verify::Paths::new(root, &game)?,
    ))
}

fn port_verify(
    args: &[String],
    ledger: &devx_exporter::port::Ledger,
    root: &Path,
    id: &str,
) -> Result<(), String> {
    let (mut feature, paths) = port_checked(args, ledger, root, id)?;
    let summary = devx_exporter::port::verify::verify(&mut feature, &paths, &mut |name, log| {
        eprintln!("--- {name}\n{log}");
    });
    ledger.save(&feature).map_err(|e| e.to_string())?;
    println!(
        "{}",
        serde_json::to_string_pretty(&summary).map_err(|e| e.to_string())?
    );
    if summary["ok"] == true {
        Ok(())
    } else {
        Err(format!("{id} failed verification"))
    }
}

fn port_brief(
    args: &[String],
    ledger: &devx_exporter::port::Ledger,
    id: &str,
    input: &str,
) -> Result<(), String> {
    use devx_exporter::{index_cache, port};
    use sha2::{Digest, Sha256};
    let io = |e: std::io::Error| e.to_string();
    let mut feature = ledger.load(id).map_err(io)?;
    let game =
        PathBuf::from(flag_value(args, "--game")?.ok_or("port brief requires --game <dir>")?);
    let budget = match flag_value(args, "--max-bytes")? {
        Some(raw) => raw
            .parse()
            .map_err(|_| format!("invalid --max-bytes value `{raw}`"))?,
        None => port::brief::PSEUDO_C_BYTES,
    };
    let apk = Path::new(input);
    let read = |e: std::io::Error| format!("{input}: {e}");
    let sha = index_cache::file_digest(apk).map_err(read)?;
    if sha != feature.source.apk_sha256 {
        return Err(format!(
            "{input} is not the file {id} was planned from; run port plan"
        ));
    }
    let cache = match flag_value(args, "--cache")? {
        Some(dir) => PathBuf::from(dir),
        None => index_cache::default_root().map_err(|e| e.to_string())?,
    };
    let dir = index_cache::directory_of(&cache, &sha).map_err(read)?;
    let panel_file = game.join("assets/ui_panels").join(format!("{id}.json"));
    let panel = std::fs::read(&panel_file).ok();
    // Everything besides the APK and the tool that the text depends on.
    let mut key = Sha256::new();
    key.update(panel.as_deref().unwrap_or_default());
    key.update(feature.source_sha256());
    key.update(serde_json::to_vec(&feature.unknowns).map_err(|e| e.to_string())?);
    key.update(budget.to_le_bytes());
    let key: String = key.finalize()[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let file = dir.join("brief").join(format!("{id}-{key}.md"));
    let text = match std::fs::read_to_string(&file) {
        Ok(text) => text,
        Err(_) => {
            let panel = panel
                .map(|bytes| serde_json::from_slice(&bytes))
                .transpose()
                .map_err(|e| format!("{}: {e}", panel_file.display()))?;
            let report = load_il2cpp_report(input)?;
            let index = cached_index(&dir, || Ok(&report))?;
            let text = port::brief::brief(&report, &index, &feature, panel.as_ref(), budget)?;
            let write = |e: std::io::Error| format!("{}: {e}", file.display());
            std::fs::create_dir_all(dir.join("brief")).map_err(write)?;
            std::fs::write(&file, &text).map_err(write)?;
            text
        }
    };
    print!("{text}");
    if feature.status == port::Status::Todo {
        feature.status = port::Status::Briefed;
        ledger.save(&feature).map_err(io)?;
    }
    Ok(())
}

fn port_install(
    args: &[String],
    ledger: &devx_exporter::port::Ledger,
    root: &Path,
    id: &str,
    input: &str,
) -> Result<(), String> {
    use devx_exporter::{index_cache, port, port::install};
    // More than any name filter matches, so truncation is worth reporting.
    const PANELS: usize = 64;
    let io = |e: std::io::Error| e.to_string();
    let mut feature = ledger.load(id).map_err(io)?;
    let game =
        PathBuf::from(flag_value(args, "--game")?.ok_or("port install requires --game <dir>")?);
    let read = |e: std::io::Error| format!("{input}: {e}");
    let sha = index_cache::file_digest(Path::new(input)).map_err(read)?;
    if sha != feature.source.apk_sha256 {
        return Err(format!(
            "{input} is not the file {id} was planned from; run port plan"
        ));
    }
    let cache = match flag_value(args, "--cache")? {
        Some(dir) => PathBuf::from(dir),
        None => index_cache::default_root().map_err(|e| e.to_string())?,
    };
    let fresh = index_cache::directory_of(&cache, &sha)
        .map_err(read)?
        .join("install")
        .join(id);
    if fresh.exists() {
        std::fs::remove_dir_all(&fresh).map_err(io)?;
    }
    let opts = BevyExportOptions {
        ui_panel_filters: vec![id.to_owned()],
        max_scenes: Some(0),
        max_characters: Some(0),
        max_props: Some(0),
        max_audio: Some(0),
        max_fonts: Some(0),
        max_ui_sprites: Some(0),
        max_ui_panels: Some(PANELS),
        assets_only: true,
        ..Default::default()
    };
    let mut ws = load_path_with_options(input, WorkspaceLoadOptions::default())
        .map_err(|e| e.to_string())?;
    let exported = export_bevy_project(&mut ws, &fresh, &opts).map_err(|e| e.to_string())?;
    if exported.manifest.ui_panels.len() >= PANELS {
        eprintln!("warning: the export stopped at {PANELS} panels; {id} may be missing");
    }
    for warning in exported.warnings.iter().filter(|w| w.contains(id)) {
        eprintln!("warning: {warning}");
    }
    let assets = fresh.join("assets");
    if !assets.join(format!("ui_panels/{id}.json")).is_file() {
        return Err(format!("the export has no panel named {id}"));
    }
    let options = install::Options {
        dry_run: has_flag(args, "--dry-run"),
        accept_removed: has_flag(args, "--accept-removed"),
    };
    let report = install::install(
        &assets,
        &game.join("assets"),
        &root.join(".backup").join(id),
        id,
        options,
    )?;
    for (label, list) in [
        ("added", &report.added_nodes),
        ("removed", &report.removed_nodes),
        ("removed and bound", &report.removed_bound),
        ("moved", &report.moved_nodes),
        ("binding", &report.changed_bindings),
        ("new image", &report.new_images),
    ] {
        for item in list.iter().take(20) {
            println!("{label}: {item}");
        }
        if list.len() > 20 {
            println!("{label}: and {} more", list.len() - 20);
        }
    }
    let verdict = match (report.changed, options.dry_run) {
        (false, _) => "no changes",
        (true, true) => "would change (dry run, nothing written)",
        (true, false) if report.new_panel => "installed",
        (true, false) => "updated",
    };
    println!("{id}: {verdict}; {} images reused", report.reused_images);
    if !options.dry_run {
        feature.installed_sha256 = Some(report.installed_sha256);
        if feature.status < port::Status::Installed {
            feature.status = port::Status::Installed;
        }
        ledger.save(&feature).map_err(io)?;
    }
    Ok(())
}

/// `src/ported/mod.rs`: every panel with a generated file, and the cfg tables.
fn write_ported_modules(ledger: &devx_exporter::port::Ledger, dir: &Path) -> Result<(), String> {
    use devx_exporter::port::scaffold;
    let mut panels = std::collections::BTreeMap::new();
    for feature in ledger.load_all().map_err(|e| e.to_string())?.values() {
        let name = scaffold::module_name(feature);
        if dir.join(format!("{name}_gen.rs")).is_file() {
            panels.insert(name.to_owned(), feature.target.plugin.clone());
        }
    }
    let text = scaffold::module_list(&panels, dir.join("cfg/mod.rs").is_file());
    let path = dir.join("mod.rs");
    std::fs::write(&path, formatted(text)).map_err(|e| format!("{}: {e}", path.display()))
}

fn port_cfg(
    args: &[String],
    ledger: &devx_exporter::port::Ledger,
    tables: &[String],
    input: &str,
) -> Result<(), String> {
    use devx_exporter::port::cfg;
    let io = |e: std::io::Error| e.to_string();
    let game = PathBuf::from(flag_value(args, "--game")?.ok_or("port cfg requires --game <dir>")?);
    let report = load_il2cpp_report(input)?;
    let mut sources = Vec::new();
    for table in tables {
        let name = table.strip_prefix("cfg.").unwrap_or(table);
        let ty = report
            .find_type("Assembly-CSharp", "cfg", name)
            .ok_or_else(|| format!("no class cfg.{name} in {input}"))?;
        let schema = devx_scripts::oc::build_oc_schema(&report, ty)?;
        let decoded = game.join(format!("assets/config/cfg.{name}.json"));
        let decoded = std::fs::read(&decoded)
            .map_err(|e| format!("{}: {e} (run decode-oc first)", decoded.display()))?;
        let decoded = serde_json::from_slice(&decoded).map_err(|e| format!("cfg.{name}: {e}"))?;
        sources.push((cfg::module_name(name), cfg::generate(&schema, &decoded)?));
    }

    let ported = game.join("src/ported");
    let dir = ported.join("cfg");
    std::fs::create_dir_all(&dir).map_err(io)?;
    for (module, source) in &sources {
        let path = dir.join(format!("{module}.rs"));
        std::fs::write(&path, formatted(source.clone())).map_err(io)?;
        println!("{}", path.display());
    }
    let mut modules = std::collections::BTreeSet::new();
    for entry in std::fs::read_dir(&dir).map_err(io)? {
        let path = entry.map_err(io)?.path();
        if path.extension().is_some_and(|e| e == "rs")
            && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
            && stem != "mod"
        {
            modules.insert(stem.to_owned());
        }
    }
    std::fs::write(dir.join("mod.rs"), formatted(cfg::module_list(&modules))).map_err(io)?;
    write_ported_modules(ledger, &ported)
}

/// Rust source as rustfmt lays it out, or unchanged without rustfmt.
fn formatted(source: String) -> String {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let run = || -> std::io::Result<Option<String>> {
        let mut child = Command::new("rustfmt")
            .args(["--edition", "2024", "--emit", "stdout"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(source.as_bytes())?;
        }
        let out = child.wait_with_output()?;
        Ok(out
            .status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).into_owned()))
    };
    match run() {
        Ok(Some(text)) => text,
        _ => source,
    }
}

fn port_scaffold(
    args: &[String],
    ledger: &devx_exporter::port::Ledger,
    root: &Path,
    id: &str,
    input: &str,
) -> Result<(), String> {
    use devx_exporter::{index_cache, port, port::scaffold};
    let io = |e: std::io::Error| e.to_string();
    let mut feature = ledger.load(id).map_err(io)?;
    let game =
        PathBuf::from(flag_value(args, "--game")?.ok_or("port scaffold requires --game <dir>")?);
    let panel_file = game.join("assets/ui_panels").join(format!("{id}.json"));
    let panel = std::fs::read(&panel_file)
        .map_err(|e| format!("{}: {e} (install the panel first)", panel_file.display()))?;
    let panel =
        serde_json::from_slice(&panel).map_err(|e| format!("{}: {e}", panel_file.display()))?;
    let read = |e: std::io::Error| format!("{input}: {e}");
    if index_cache::file_digest(Path::new(input)).map_err(read)? != feature.source.apk_sha256 {
        return Err(format!(
            "{input} is not the file {id} was planned from; run port plan"
        ));
    }
    let report = load_il2cpp_report(input)?;
    let ty = report
        .type_named(&feature.source.class)
        .ok_or_else(|| format!("no type `{}` in {input}", feature.source.class))?;
    let mut script = report
        .script_ir(ty.type_def_index)
        .map_err(|e| e.to_string())?;
    script.bind_panel(&panel);

    let dir = game.join("src/ported");
    let put = |name: String, text: String| {
        let path = dir.join(name);
        std::fs::write(&path, formatted(text)).map_err(|e| format!("{}: {e}", path.display()))
    };
    std::fs::create_dir_all(&dir).map_err(io)?;
    let module = scaffold::module_name(&feature).to_owned();
    put(
        format!("{module}_gen.rs"),
        scaffold::generated(&feature, &script),
    )?;
    let by_hand = format!("{module}.rs");
    if !dir.join(&by_hand).exists() {
        put(by_hand, scaffold::plugin(&feature, &script))?;
    }
    write_ported_modules(ledger, &dir)?;
    let scenario = root.join("scenarios").join(format!("{id}.json"));
    if !scenario.exists() {
        std::fs::create_dir_all(root.join("scenarios")).map_err(io)?;
        std::fs::write(&scenario, scaffold::scenario(id)).map_err(io)?;
    }
    if feature.status < port::Status::Scaffolded {
        feature.status = port::Status::Scaffolded;
        ledger.save(&feature).map_err(io)?;
    }
    println!("{}", dir.join(format!("{module}.rs")).display());
    Ok(())
}

fn port_plan(
    args: &[String],
    ledger: &devx_exporter::port::Ledger,
    input: &str,
) -> Result<(), String> {
    use devx_exporter::{index_cache, port::plan};
    let game = PathBuf::from(flag_value(args, "--game")?.ok_or("port plan requires --game <dir>")?);
    let panels = game.join("assets/ui_panels");
    if !panels.is_dir() {
        return Err(format!("{} is not a directory", panels.display()));
    }
    let cache = match flag_value(args, "--cache")? {
        Some(dir) => PathBuf::from(dir),
        None => index_cache::default_root().map_err(|e| e.to_string())?,
    };
    let apk = Path::new(input);
    let read = |e: std::io::Error| format!("{input}: {e}");
    let sha = index_cache::file_digest(apk).map_err(read)?;
    let dir = index_cache::directory_of(&cache, &sha).map_err(read)?;
    let report = load_il2cpp_report(input)?;
    let index = cached_index(&dir, || Ok(&report))?;
    let asm = flag_value(args, "--asm")?.unwrap_or_else(|| "Assembly-CSharp.dll".into());
    let mut classes = plan::panel_classes(&report, &asm);
    if classes.is_empty() {
        return Err(format!("no panel classes in {asm}"));
    }
    for panel in &mut classes {
        let path = panels.join(format!("{}.json", panel.id));
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let doc: serde_json::Value = serde_json::from_slice(&bytes)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        panel.installed = true;
        panel.bundle = doc["source_bundle"].as_str().map(str::to_owned);
    }
    let io = |e: std::io::Error| e.to_string();
    let features = plan::plan(&index, &classes, &sha, ledger.load_all().map_err(io)?);
    let mut written = 0;
    for feature in features.values() {
        written += usize::from(ledger.save(feature).map_err(io)?);
    }
    println!("{} features, {written} written", features.len());
    Ok(())
}

const INDEX_QUERIES: [&str; 7] = [
    "--callees",
    "--callers",
    "--refs",
    "--readers",
    "--writers",
    "--type-users",
    "--strings",
];

fn cmd_script_index(args: &[String]) -> Result<(), String> {
    use devx_exporter::index_cache;
    use devx_scripts::index::UseKind;
    let flags: Vec<&str> = INDEX_QUERIES.iter().copied().chain(["--cache"]).collect();
    let pos = positional_args(args, &flags, &[]);
    let [action, input] = pos.as_slice() else {
        return Err("script-index requires `build` or `query`, then an input file".into());
    };
    let mut asked = Vec::new();
    for flag in INDEX_QUERIES {
        asked.extend(flag_value(args, flag)?.map(|value| (flag, value)));
    }
    match (action.as_str(), asked.len()) {
        ("build", 0) | ("query", 1) => {}
        _ => return Err("`build` takes no query and `query` takes exactly one".into()),
    }
    let root = match flag_value(args, "--cache")? {
        Some(dir) => PathBuf::from(dir),
        None => index_cache::default_root().map_err(|e| e.to_string())?,
    };
    let dir =
        index_cache::directory(&root, Path::new(input)).map_err(|e| format!("{input}: {e}"))?;
    let index = cached_index(&dir, || load_il2cpp_report(input))?;
    let Some((flag, value)) = asked.first() else {
        println!(
            "{} methods, {} direct call edges, {} references in {}",
            index.methods.len(),
            index.calls.len(),
            index.uses.len(),
            dir.display()
        );
        return Ok(());
    };
    let line = |rva: u64| {
        let names = index.names(rva);
        let more = names.len().saturating_sub(4);
        let shown = names[..names.len() - more].join(", ");
        match more {
            0 => println!("0x{rva:X}  {shown}"),
            _ => println!("0x{rva:X}  {shown} (+{more} sharing this body)"),
        }
    };
    let entries = || {
        let found = index.resolve(value);
        if found.is_empty() {
            Err(format!("no method named `{value}`"))
        } else {
            Ok(found)
        }
    };
    let used = |kind: UseKind, matches: &dyn Fn(&str) -> bool| {
        for (rva, _, text) in index.uses.iter().filter(|u| u.1 == kind && matches(&u.2)) {
            if kind == UseKind::String {
                print!("{text:?}  ");
            }
            line(*rva);
        }
    };
    match *flag {
        "--callees" => {
            let from = entries()?;
            let to: std::collections::BTreeSet<u64> = index
                .calls
                .iter()
                .filter(|call| from.contains(&call.0))
                .map(|call| call.1)
                .collect();
            to.into_iter().for_each(line);
        }
        "--callers" => {
            let to = entries()?;
            index
                .calls
                .iter()
                .filter(|call| to.contains(&call.1))
                .for_each(|call| line(call.0));
        }
        "--refs" => used(UseKind::Method, &|text| text == value),
        "--readers" => used(UseKind::Read, &|text| text == value),
        "--writers" => used(UseKind::Write, &|text| text == value),
        "--type-users" => used(UseKind::Type, &|text| text == value),
        _ => used(UseKind::String, &|text| text.contains(value.as_str())),
    }
    Ok(())
}

fn cmd_ui_routes(args: &[String]) -> Result<(), String> {
    let pos = positional_args(args, &["--panels", "--out", "--asm"], &[]);
    let [input] = pos.as_slice() else {
        return Err("ui-routes requires one input".into());
    };
    let dir = flag_value(args, "--panels")?.ok_or("ui-routes requires --panels <dir>")?;
    let out = flag_value(args, "--out")?.ok_or("ui-routes requires --out <file>")?;
    let mut panels = std::collections::BTreeMap::new();
    for entry in std::fs::read_dir(&dir).map_err(|e| format!("{dir}: {e}"))? {
        let path = entry.map_err(|e| format!("{dir}: {e}"))?.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let doc: devx_unity_schema::ui::UiPanelDoc = std::fs::read(&path)
            .map_err(|e| e.to_string())
            .and_then(|bytes| serde_json::from_slice(&bytes).map_err(|e| e.to_string()))
            .map_err(|e| format!("{}: {e}", path.display()))?;
        panels.insert(doc.name.clone(), doc);
    }
    let report = load_il2cpp_report(input)?;
    let asm = flag_value(args, "--asm")?.unwrap_or_else(|| "Assembly-CSharp.dll".into());
    let routes = devx_exporter::ui_routes::ui_routes(&report, &asm, &panels)?;
    let json = serde_json::to_vec_pretty(&routes).map_err(|e| e.to_string())?;
    std::fs::write(&out, json).map_err(|e| format!("{out}: {e}"))?;
    println!(
        "{} controllers, {} routes ({} with a body), slots: {} from ARM64, {} by name",
        routes.controllers.len(),
        routes.routes,
        routes.resolved_callbacks,
        routes.slots_from_arm64,
        routes.slots_by_name
    );
    Ok(())
}

fn cmd_script_ir(args: &[String]) -> Result<(), String> {
    if has_flag(args, "--api") {
        println!(
            "{}",
            serde_json::to_string_pretty(devx_script_ir::API).map_err(|e| e.to_string())?
        );
        return Ok(());
    }
    let pos = positional_args(args, &["--asm", "--type", "--view", "--panel"], &[]);
    let [input] = pos.as_slice() else {
        return Err("script-ir requires one workspace or IR file".into());
    };
    let mut script = if let Some(name) = flag_value(args, "--type")? {
        let report = load_il2cpp_report(input)?;
        let td = find_il2cpp_type(&report, flag_value(args, "--asm")?.as_deref(), &name)?;
        report
            .script_ir(td.type_def_index)
            .map_err(|e| e.to_string())?
    } else {
        let mut script: devx_script_ir::Script =
            serde_json::from_slice(&std::fs::read(input).map_err(|e| e.to_string())?)
                .map_err(|e| format!("expected script IR or --type: {e}"))?;
        if script.links.is_empty() {
            script.index()
        }
        script
    };
    for file in flag_values(args, "--panel")? {
        let doc = serde_json::from_slice(&std::fs::read(&file).map_err(|e| e.to_string())?)
            .map_err(|e| format!("{file}: {e}"))?;
        script.bind_panel(&doc);
    }
    println!(
        "{}",
        script.render(flag_value(args, "--view")?.as_deref().unwrap_or("ir"))?
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{expand_pipe_filters, extract_method_blocks_by_rva, matches_pipe_filter};

    #[test]
    fn extract_method_blocks_by_rva_selects_only_target_method() {
        let src = "\
public class Main : MonoBehaviour
{
\t// RVA: 0x1DE053C Offset: 0x1DD053C VA: 0x1DE053C
\tprivate void Awake()
\t{
\t\tif (true) { }
\t}

\t[CompilerGenerated]
\t// RVA: 0x1DE0900 Offset: 0x1DD0900 VA: 0x1DE0900
\tpublic void OnUserLogOut()
\t{
\t\treturn;
\t}
}";
        let blocks = extract_method_blocks_by_rva(src, &[0x1DE0900]);
        assert_eq!(blocks.len(), 1);
        assert!(blocks[0].contains("[CompilerGenerated]"));
        assert!(blocks[0].contains("OnUserLogOut"));
        assert!(!blocks[0].contains("Awake"));
    }

    #[test]
    fn export_bevy_all_lifts_every_limit() {
        use super::{BevyExportOptions, bevy_options};
        let args = |flags: &[&str]| -> Vec<String> {
            let all = ["game.apk", "out"].iter().chain(flags);
            all.map(|&arg| arg.to_owned()).collect()
        };
        // Every field is named, so a new limit cannot be left out of this test.
        let BevyExportOptions {
            all,
            max_scenes,
            max_characters,
            max_props,
            max_audio,
            max_fonts,
            max_ui_sprites,
            max_ui_panels,
            max_ui_nodes,
            max_texture_dim,
            project_name: _,
            scene_filters: _,
            character_filters: _,
            prop_filters: _,
            anim_filters: _,
            audio_filters: _,
            ui_sprite_filters: _,
            preserve_sprite_bundle_subdir: _,
            ui_panel_filters: _,
            assets_only: _,
            include_inactive: _,
            shader_rules: _,
        } = bevy_options(&args(&["--all"])).unwrap();
        assert!(all);
        let counts = [
            max_scenes,
            max_characters,
            max_props,
            max_audio,
            max_fonts,
            max_ui_sprites,
            max_ui_panels,
            max_ui_nodes,
        ];
        assert_eq!(counts, [None; 8]);
        assert_eq!(max_texture_dim, None);

        let capped = bevy_options(&args(&["--all", "--max-props", "3"])).unwrap();
        assert_eq!((capped.max_props, capped.max_scenes), (Some(3), None));
        let plain = bevy_options(&args(&[])).unwrap();
        assert!(!plain.all && plain.max_props == Some(10) && plain.max_ui_nodes == Some(4096));
    }

    #[test]
    fn export_bevy_takes_the_shader_names_of_its_profile() {
        use super::{Path, Profile, ShaderRules, bevy_options};
        let profile = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../bevy_zero_game/tools/pipeline.yaml"
        );
        let args = ["game.apk", "out", "--profile", profile].map(str::to_owned);
        let rules = bevy_options(&args).unwrap().shader_rules;
        assert_eq!(rules, Profile::read(Path::new(profile)).unwrap().shaders);
        assert_ne!(rules, ShaderRules::default());
        let plain = bevy_options(&args[..2]).unwrap().shader_rules;
        assert_eq!(plain, ShaderRules::default());
    }

    #[test]
    fn pipe_filter_expands_and_matches_case_insensitively() {
        let raw = vec!["man_hair | woman_hair".to_owned(), "head1".to_owned()];
        assert_eq!(
            expand_pipe_filters(&raw),
            vec!["man_hair", "woman_hair", "head1"]
        );
        assert!(matches_pipe_filter("assets/role/WOMAN_HAIR_02.ab", &raw));
        assert!(matches_pipe_filter("icon/head1/man_tou_1_1.ab", &raw));
        assert!(!matches_pipe_filter("sound/bgm.ab", &raw));
    }

    #[test]
    fn an_ambiguous_type_name_lists_its_candidates() {
        use super::{Il2CppRecoveredType, pick_exact};
        let named = |full_name: &str| Il2CppRecoveredType {
            type_def_index: 0,
            image_index: 0,
            assembly_name: "Assembly-CSharp.dll".to_owned(),
            namespace: String::new(),
            name: "Handler".to_owned(),
            full_name: full_name.to_owned(),
            kind: "class".to_owned(),
            is_public: true,
            parent: String::new(),
            fields: Vec::new(),
            method_count: 0,
        };
        let (a, b, top) = (named("A/Handler"), named("B/Handler"), named("Handler"));
        let error = pick_exact("Handler", &[&a, &b]).unwrap_err();
        assert!(error.contains("A/Handler") && error.contains("B/Handler"), "{error}");
        assert_eq!(pick_exact("Handler", &[&a]).unwrap().full_name, "A/Handler");
        assert_eq!(pick_exact("Handler", &[&a, &top]).unwrap().full_name, "Handler");
    }
}
