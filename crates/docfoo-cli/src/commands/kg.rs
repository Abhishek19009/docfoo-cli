use docfoo_kg::build::Progress;
use docfoo_kg::llm::Reasoning;
use docfoo_kg::store::{KgStore, OpenMode};
use serde_json::{json, Value};
use std::cell::RefCell;

use crate::cli::{Cli, KgArgs};
use crate::config::ModelPreferences;
use crate::error::{CliError, Result};
use crate::kg::{self, paths};
use crate::output::{self, OutputFormat};
use crate::render::{self, SlackOptions};
use crate::sidecar::Sidecar;
use crate::workspace::Workspace;

pub fn run(cli: &Cli, format: OutputFormat, workspace: &Workspace, args: &KgArgs) -> Result<()> {
    if args.snapshot && (args.query.is_none() || !matches!(format, OutputFormat::Json)) {
        return Err(CliError::Usage(
            "--snapshot requires --query and --json or --format json".into(),
        ));
    }
    if args.progress && args.query.is_none() {
        return Err(CliError::Usage("--progress requires --query".into()));
    }
    if (args.hermes_final
        || args.plain_tables
        || args.no_sources
        || args.quote_sources
        || args.max_chars.is_some())
        && format != OutputFormat::Slack
    {
        return Err(CliError::Usage(
            "Slack rendering options require --format slack".into(),
        ));
    }
    let scope = paths::normalize_scope(&args.scope)?;
    crate::util::ensure_no_symlinks(
        &workspace.resources_dir(),
        &workspace.resources_dir().join(&scope),
    )?;
    crate::util::ensure_no_symlinks(
        &workspace.graphs_dir(),
        &paths::graph_path(workspace, &scope),
    )?;
    if args.index {
        return run_index(cli, format, workspace, args, &scope);
    }
    if args.status {
        return run_status(format, workspace, &scope);
    }
    if let Some(query) = &args.query {
        return run_query(cli, format, workspace, args, &scope, query);
    }
    Err(CliError::Usage(
        "kg needs --query, --index or --status".to_string(),
    ))
}

fn run_index(
    cli: &Cli,
    format: OutputFormat,
    workspace: &Workspace,
    args: &KgArgs,
    scope: &str,
) -> Result<()> {
    let _lock = crate::util::workspace_activity(&workspace.root, "graph indexing")?;
    let graph_path = paths::graph_path(workspace, scope);
    let mut lease_path = graph_path.as_os_str().to_os_string();
    lease_path.push(".index.lock");
    let lease_path = std::path::PathBuf::from(lease_path);
    crate::util::ensure_no_symlinks(&workspace.graphs_dir(), &lease_path)?;
    let _graph_lock = crate::util::ExclusiveLock::acquire(&lease_path, "this graph's indexing")?;
    let model = resolve_model(workspace, args)?;
    let settings = kg::settings::load_settings(workspace);
    let reasoning = resolve_reasoning(args, settings.query.reasoning);
    let cancel = crate::interrupt::install()?;
    let mut sidecar = Sidecar::locate(workspace)?;
    let client = sidecar.client()?;
    workspace.ensure_scaffold()?;

    let quiet = cli.quiet;
    let progress = move |event: Progress| {
        if let Progress::Warn(message) = &event {
            crate::terminal::warning(message);
            return;
        }
        if quiet {
            return;
        }
        match event {
            Progress::Started {
                docs,
                total_sections,
            } => crate::terminal::progress(format!(
                "indexing {docs} document(s), {total_sections} section(s)…"
            )),
            Progress::Sync {
                added,
                changed,
                removed,
                unchanged,
            } => crate::terminal::progress(format!(
                "sync: +{added} ~{changed} -{removed} ={unchanged}"
            )),
            Progress::SectionDone {
                done,
                total,
                title,
                entities,
                relations,
            } => crate::terminal::progress(format!(
                "[{done}/{total}] {title}: {entities} entities, {relations} relations"
            )),
            Progress::Warn(_) => {}
            Progress::Phase(phase) => crate::terminal::progress(phase),
        }
    };

    let report = kg::index::run_index(
        workspace, scope, &model, reasoning, args.fresh, client, &cancel, progress,
    )?;

    let target = if scope.is_empty() {
        "Resources (top level)".to_string()
    } else {
        scope.to_string()
    };
    let message = format!(
        "indexed {} document(s) into {target}: {} entities, {} relations, {} sections in {:.1}s",
        report.docs,
        report.stats.entities,
        report.stats.relations,
        report.stats.sections,
        report.stats.elapsed_secs
    );
    let data = json!({
        "scope": scope,
        "graphPath": report.graph_path.display().to_string(),
        "docs": report.docs,
        "entities": report.stats.entities,
        "relations": report.stats.relations,
        "sections": report.stats.sections,
        "topics": report.stats.topics,
        "extracted": report.stats.extracted_this_run,
        "skipped": report.stats.skipped_resume,
        "crossDocMerges": report.stats.cross_doc_merges,
        "typeMerges": report.stats.type_merges,
        "noiseFloor": report.stats.noise_floor,
        "elapsedSecs": report.stats.elapsed_secs,
        "fresh": report.fresh,
        "vocabChanged": report.vocab_changed,
        "message": message,
    });
    output::success(
        format,
        "kg.index",
        &workspace.root.display().to_string(),
        data,
    )
}

fn run_status(format: OutputFormat, workspace: &Workspace, scope: &str) -> Result<()> {
    let graph_path = paths::graph_path(workspace, scope);
    let exists = graph_path.is_file();
    let built = paths::list_built(workspace);
    let (entities, relations, sections) = if exists {
        let store = KgStore::open(&graph_path, OpenMode::ReadOnly).map_err(|error| {
            CliError::Message(format!("could not open the knowledge graph: {error}"))
        })?;
        let counts = store.counts().map_err(|error| {
            CliError::Message(format!("could not read the knowledge graph: {error}"))
        })?;
        (counts.entities, counts.relations, counts.sections)
    } else {
        (0, 0, 0)
    };
    let target = if scope.is_empty() {
        "Resources (top level)".to_string()
    } else {
        format!("\"{scope}\"")
    };
    let message = if exists {
        format!("{target}: {entities} entities, {relations} relations, {sections} sections")
    } else {
        let command = if scope.is_empty() {
            "docfoo kg --index".to_string()
        } else {
            format!("docfoo kg --index --scope {scope:?}")
        };
        format!("{target} is not indexed. Run `{command}`")
    };
    let data = json!({
        "scope": scope,
        "exists": exists,
        "graphPath": graph_path.display().to_string(),
        "built": built,
        "entities": entities,
        "relations": relations,
        "sections": sections,
        "capabilities": [kg::snapshot::CAPABILITY, kg::progress::CAPABILITY, kg::decision::CAPABILITY],
        "message": message,
    });
    output::success(
        format,
        "kg.status",
        &workspace.root.display().to_string(),
        data,
    )
}

fn run_query(
    cli: &Cli,
    format: OutputFormat,
    workspace: &Workspace,
    args: &KgArgs,
    scope: &str,
    query: &str,
) -> Result<()> {
    let query = query.trim();
    if query.is_empty() {
        return Err(CliError::Usage("--query needs a question".to_string()));
    }
    if args.decision_model.as_ref().is_some_and(|model| {
        model.trim().is_empty()
            || model.len() > 200
            || model.chars().any(|c| c.is_whitespace() || c.is_control())
    }) {
        return Err(CliError::Usage("--decision-model requires a nonempty model ID without whitespace (up to 200 characters)".into()));
    }
    let decision_override = kg::decision::DecisionOverride {
        provider: args.decision_provider.clone(),
        model: args.decision_model.clone(),
        disabled: args.no_decision_routing,
    };
    let _lock = if args.save {
        Some(crate::util::workspace_lock(
            &workspace.root,
            "saved graph query",
        )?)
    } else {
        None
    };
    kg::query::ensure_graph(workspace, scope)?;
    let model = resolve_model(workspace, args)?;
    let settings = kg::settings::load_settings(workspace);
    let reasoning = resolve_reasoning(args, settings.query.reasoning);
    let cancel = crate::interrupt::install()?;
    let progress = RefCell::new(kg::progress::QueryProgress::new(
        std::io::stderr(),
        args.progress && !cli.quiet,
    ));
    progress.borrow_mut().starting();
    let mut sidecar = Sidecar::locate(workspace)?;
    let client = sidecar.client()?;

    let stream = args.stream && !cli.quiet;
    let mut on_stage = |_pass: u8, event: docfoo_kg::query::StageEvent| {
        progress.borrow_mut().stage(&event);
    };
    let mut on_delta = |delta: &str| {
        progress.borrow_mut().text_delta(delta);
        if stream {
            crate::terminal::stream(delta);
        }
    };
    let report = kg::query::run_query(
        workspace,
        scope,
        query,
        &model,
        reasoning,
        client,
        &cancel,
        args.snapshot,
        &decision_override,
        &mut on_stage,
        &mut on_delta,
    )?;
    if stream {
        crate::terminal::stream("\n");
    }

    let saved = if args.save {
        let sources = kg::query::sources_value(&report.trace);
        let routing = kg::query::routing_value(&report.trace);
        let saved = kg::chats::save_query(
            workspace,
            query,
            &report.answer,
            &Value::Array(sources),
            &routing,
            report.trace.total_seconds,
        )?;
        Some(saved.id)
    } else {
        None
    };

    let data = kg::query::result_data(workspace, scope, query, &model, &report, saved.as_deref());

    match format {
        OutputFormat::Json => output::success(
            format,
            "kg.query",
            &workspace.root.display().to_string(),
            data,
        ),
        OutputFormat::Markdown => output::text(&report.answer),
        OutputFormat::Slack => {
            let options = SlackOptions {
                plain_tables: args.plain_tables,
                include_sources: !args.no_sources,
                quote_sources: args.quote_sources,
                max_chars: args.max_chars,
                hermes_final: args.hermes_final,
                resources_dir: &workspace.resources_dir(),
            };
            let sources = kg::query::sources_value(&report.trace);
            let rendered = render::render_slack(&report.answer, &sources, &options);
            output::text(&rendered)
        }
    }
}

fn resolve_model(workspace: &Workspace, args: &KgArgs) -> Result<String> {
    if let Some(model) = &args.model {
        if !model.trim().is_empty() {
            return Ok(model.trim().to_string());
        }
    }
    let prefs = ModelPreferences::load(workspace)?;
    if let Some(key) = prefs.get("kg")? {
        return Ok(key.to_string());
    }
    if let Some(key) = prefs.get("chat")? {
        return Ok(key.to_string());
    }
    Err(CliError::Message(
        "no model selected. Use --model provider/model or run `docfoo model --set kg provider/model`"
            .to_string(),
    ))
}

fn resolve_reasoning(args: &KgArgs, tunables_reasoning: bool) -> Reasoning {
    match args.reasoning.as_deref() {
        Some("off") => Reasoning::Off,
        Some("default") => Reasoning::Default,
        Some(level) if !level.trim().is_empty() => Reasoning::Level(level.trim().to_string()),
        _ => {
            if tunables_reasoning {
                Reasoning::Default
            } else {
                Reasoning::Off
            }
        }
    }
}
