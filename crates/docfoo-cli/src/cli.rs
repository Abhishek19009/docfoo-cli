use std::path::PathBuf;

use clap::{ArgGroup, Args, Parser, Subcommand, ValueEnum};

use crate::output::OutputFormat;

const ROOT_HELP: &str = "{name} {version}\n{about}\n\n{usage-heading} {usage}\n\nDocument library:\n  scan         Scan PDFs and images into Markdown resource cards\n  resources    Browse, read, outline and search the library (read-only)\n  notes        List and read annotations (read-only)\n\nKnowledge graph:\n  kg           Index documents, ask grounded questions and inspect coverage\n\nData management:\n  backup       Export an app-compatible workspace backup\n  restore      Restore a backup with confirmation and rollback protection\n  collections  Discover and install community resources or graphs\n\nConfiguration and health:\n  providers    Browse providers and their login methods\n  models       Browse supported models and capabilities\n  model        Inspect and select models for each task\n  auth         Manage provider credentials\n  setup        Check or provision native scanning dependencies\n  doctor       Run local, read-only health checks (no network or model calls)\n\nApplication:\n  version      Show the version and optional environment details\n  update       Check for or download a verified release\n  completions  Generate shell completions\n  help         Show help for a command\n\nGlobal options:\n{options}\n\nStart here:\n  docfoo doctor\n  docfoo providers\n  docfoo models --provider openai-codex\n  docfoo resources --list\n  docfoo kg --query \"Summarize the key findings\"\n\nRun `docfoo <command> --help` for actions, options and examples.\n";

#[derive(Debug, Parser)]
#[command(
    name = "docfoo",
    bin_name = "docfoo",
    version,
    about = "Scan documents. Organize knowledge. Get grounded answers.",
    help_template = ROOT_HELP,
    propagate_version = true,
    subcommand_required = true,
    arg_required_else_help = true
)]
pub struct Cli {
    /// Workspace directory (default: $DOCFOO_WORKSPACE or ~/.docfoo)
    #[arg(long, global = true, value_name = "DIR", help_heading = "Workspace")]
    pub workspace: Option<PathBuf>,

    /// Auth profile (default: $DOCFOO_PROFILE or default); documents stay shared
    #[arg(long, global = true, value_name = "NAME", help_heading = "Workspace")]
    pub profile: Option<String>,

    /// Print the stable docfoo.cli/1 JSON envelope
    #[arg(long, global = true, help_heading = "Output")]
    pub json: bool,

    /// Output format (--json takes precedence)
    #[arg(long, global = true, value_name = "FORMAT", default_value_t = FormatArg::Markdown, value_enum, help_heading = "Output")]
    pub format: FormatArg,

    /// Suppress progress output, but keep results and errors
    #[arg(long, global = true, help_heading = "Diagnostics")]
    pub quiet: bool,

    /// Show extra diagnostics on stderr (never credentials)
    #[arg(long, global = true, help_heading = "Diagnostics")]
    pub verbose: bool,

    /// Disable ANSI colors (also honors NO_COLOR)
    #[arg(long, global = true, help_heading = "Output")]
    pub no_color: bool,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum FormatArg {
    Markdown,
    Slack,
    Json,
}

impl From<FormatArg> for OutputFormat {
    fn from(value: FormatArg) -> Self {
        match value {
            FormatArg::Markdown => OutputFormat::Markdown,
            FormatArg::Slack => OutputFormat::Slack,
            FormatArg::Json => OutputFormat::Json,
        }
    }
}

impl Cli {
    pub fn output_format(&self) -> OutputFormat {
        if self.json {
            OutputFormat::Json
        } else {
            self.format.into()
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Index documents, query knowledge and inspect graph coverage
    Kg(KgArgs),
    /// Scan PDFs and images into Markdown resource cards
    Scan(ScanArgs),
    /// Browse, read, outline and search the library (read-only)
    Resources(ResourcesArgs),
    /// List and read annotations (read-only)
    Notes(NotesArgs),
    /// Export an app-compatible workspace backup
    Backup(BackupArgs),
    /// Restore a backup with confirmation and rollback protection
    Restore(RestoreArgs),
    /// Discover and install community resources or graphs
    Collections(CollectionsArgs),
    /// Browse all providers, authentication status and login methods
    Providers(ProvidersArgs),
    /// Browse supported models, capabilities and token limits
    Models(ModelsArgs),
    /// Inspect and select models for each task
    Model(ModelArgs),
    /// Manage provider credentials
    Auth(AuthArgs),
    /// Check or provision native scanning dependencies
    Setup(SetupArgs),
    /// Run local health checks without modifying files or calling providers
    Doctor,
    /// Show the version (--verbose includes environment details)
    Version(VersionArgs),
    /// Check for or download a verified release
    Update(UpdateArgs),
    /// Generate shell completions
    Completions(CompletionsArgs),
}

impl Command {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Kg(_) => "kg",
            Self::Scan(_) => "scan",
            Self::Resources(_) => "resources",
            Self::Notes(_) => "notes",
            Self::Backup(_) => "backup",
            Self::Restore(_) => "restore",
            Self::Collections(_) => "collections",
            Self::Providers(_) => "providers",
            Self::Models(_) => "models",
            Self::Model(_) => "model",
            Self::Auth(_) => "auth",
            Self::Setup(_) => "setup",
            Self::Doctor => "doctor",
            Self::Version(_) => "version",
            Self::Update(_) => "update",
            Self::Completions(_) => "completions",
        }
    }
}

#[derive(Debug, Args)]
#[command(
    group = ArgGroup::new("action").required(true).multiple(false).args(["query", "index", "status"]),
    group = ArgGroup::new("model_action").args(["query", "index"]),
    after_help = "Examples:\n  docfoo kg --index --scope papers\n  docfoo kg --status --json\n  docfoo kg --query \"What are the key findings?\" --scope papers\n  docfoo kg --query \"...\" --json --progress"
)]
pub struct KgArgs {
    /// Ask a question; return one grounded final answer
    #[arg(long, value_name = "QUESTION", help_heading = "Actions (choose one)")]
    pub query: Option<String>,
    /// Build or refresh the graph
    #[arg(long, help_heading = "Actions (choose one)")]
    pub index: bool,
    /// Show built graphs and coverage
    #[arg(long, help_heading = "Actions (choose one)")]
    pub status: bool,
    /// Resource folder scope (empty = whole library)
    #[arg(
        long,
        value_name = "DIR",
        default_value = "",
        help_heading = "Scope and model"
    )]
    pub scope: String,
    /// Model key (provider/model)
    #[arg(
        long,
        value_name = "KEY",
        requires = "model_action",
        conflicts_with = "status",
        help_heading = "Scope and model"
    )]
    pub model: Option<String>,
    /// Thinking level (default uses the independent KG settings)
    #[arg(long, value_name = "LEVEL", requires = "model_action", conflicts_with = "status", value_parser = ["off", "default", "minimal", "low", "medium", "high", "xhigh", "max"], help_heading = "Scope and model")]
    pub reasoning: Option<String>,
    /// Decision-routing provider override for this query only
    #[arg(long, requires = "query", conflicts_with_all = ["index", "status"], value_parser = ["openrouter", "opencode", "typesafe"], help_heading = "Query options")]
    pub decision_provider: Option<String>,
    /// Decision model ID (not the generative writer model); never changes saved settings
    #[arg(
        long,
        value_name = "ID",
        requires = "query",
        conflicts_with_all = ["index", "status"],
        help_heading = "Query options"
    )]
    pub decision_model: Option<String>,
    /// Disable decision routing for this query; use the existing retrieval fallback
    #[arg(long, requires = "query", conflicts_with_all = ["index", "status"], help_heading = "Query options")]
    pub no_decision_routing: bool,
    /// Rebuild from scratch instead of resuming
    #[arg(long, requires = "index", conflicts_with_all = ["query", "status"], help_heading = "Index options")]
    pub fresh: bool,
    /// Persist the answer to kg-chats/
    #[arg(long, requires = "query", conflicts_with_all = ["index", "status"], help_heading = "Query options")]
    pub save: bool,
    /// Include a bounded graph/query replay (requires JSON output)
    #[arg(long, requires = "query", conflicts_with_all = ["index", "status"], help_heading = "Query options")]
    pub snapshot: bool,
    /// Emit content-free live status frames to stderr
    #[arg(long, requires = "query", conflicts_with_all = ["index", "status", "stream"], help_heading = "Query options")]
    pub progress: bool,
    /// Stream synthesis text to stderr
    #[arg(long, requires = "query", conflicts_with_all = ["index", "status"], help_heading = "Query options")]
    pub stream: bool,
    /// Prefix Slack output with the [[hermes:final]] sentinel
    #[arg(long, requires = "query", conflicts_with_all = ["index", "status"], help_heading = "Slack rendering")]
    pub hermes_final: bool,
    /// Convert GFM tables to bullet lines in Slack output
    #[arg(long, requires = "query", conflicts_with_all = ["index", "status"], help_heading = "Slack rendering")]
    pub plain_tables: bool,
    /// Omit the Sources section in Slack output
    #[arg(long, requires = "query", conflicts_with_all = ["index", "status"], help_heading = "Slack rendering")]
    pub no_sources: bool,
    /// Quote exact lines under each source in Slack output
    #[arg(long, requires = "query", conflicts_with_all = ["index", "status", "no_sources"], help_heading = "Slack rendering")]
    pub quote_sources: bool,
    /// Bound Slack output length
    #[arg(long, value_name = "N", requires = "query", conflicts_with_all = ["index", "status"], value_parser = positive_usize, help_heading = "Slack rendering")]
    pub max_chars: Option<usize>,
}

#[derive(Debug, Args)]
#[command(
    after_help = "Examples:\n  docfoo scan paper.pdf --output papers\n  docfoo scan a.pdf b.pdf --jobs 2 --parallel 4 --json\n  docfoo scan paper.pdf --no-layout --parallel 4\n  docfoo scan paper.pdf --pages 1,2,3 --no-figures\n\nRun `docfoo setup` first for layout-aware scanning. --no-layout skips the layout model and ONNX Runtime; PDFs still need PDFium, images need no native dependencies. Rerun the same source, destination and layout mode to resume partial work."
)]
pub struct ScanArgs {
    /// PDF or image files
    #[arg(required = true, num_args = 1.., value_name = "FILE")]
    pub files: Vec<PathBuf>,
    /// Documents to scan concurrently (one by default)
    #[arg(long, value_name = "N", default_value_t = 1, value_parser = positive_usize, help_heading = "Concurrency")]
    pub jobs: usize,
    #[arg(long, value_name = "N", value_parser = parallelism, help_heading = "Concurrency")]
    pub parallel: Option<usize>,
    /// OCR full pages without layout detection, asset extraction or figure/table analysis
    #[arg(long, conflicts_with_all = ["figure_model", "analysis_prompt"], help_heading = "Scan mode")]
    pub no_layout: bool,
    /// OCR model key (provider/model)
    #[arg(
        long = "text-model",
        visible_alias = "text_model",
        value_name = "KEY",
        help_heading = "Models and prompts"
    )]
    pub text_model: Option<String>,
    /// Thinking level for OCR and figure/table analysis
    #[arg(long, value_name = "LEVEL", default_value = "off", value_parser = ["off", "default", "minimal", "low", "medium", "high", "xhigh", "max"], help_heading = "Models and prompts")]
    pub reasoning: String,
    /// Figure/table analysis model (defaults to --text-model)
    #[arg(
        long = "figure-model",
        visible_alias = "figure_model",
        value_name = "KEY",
        conflicts_with = "no_figures",
        help_heading = "Models and prompts"
    )]
    pub figure_model: Option<String>,
    /// Destination folder under resources/
    #[arg(long, value_name = "DIR", help_heading = "Destination and pages")]
    pub output: Option<PathBuf>,
    /// 1-based page numbers, comma separated
    #[arg(long, value_name = "PAGES", value_delimiter = ',', value_parser = clap::value_parser!(u32).range(1..), help_heading = "Destination and pages")]
    pub pages: Option<Vec<u32>>,
    /// Override the OCR prompt (regions, or full pages with --no-layout)
    #[arg(long, value_name = "TEXT", help_heading = "Models and prompts")]
    pub prompt: Option<String>,
    /// Override the figure/table analysis prompt
    #[arg(
        long,
        value_name = "TEXT",
        conflicts_with = "no_figures",
        help_heading = "Models and prompts"
    )]
    pub analysis_prompt: Option<String>,
    /// Disable figure/table analysis (still save asset crops)
    #[arg(long, help_heading = "Models and prompts")]
    pub no_figures: bool,
}

#[derive(Debug, Args)]
#[command(
    group = ArgGroup::new("action").required(true).multiple(false).args(["list", "read", "outline", "search"]),
    group = ArgGroup::new("list_or_read").args(["list", "read"]),
    group = ArgGroup::new("list_or_search").args(["list", "search"]),
    group = ArgGroup::new("read_or_search").args(["read", "search"]),
    after_help = "Examples:\n  docfoo resources --list --tree\n  docfoo resources --read Book/content.md --offset 20 --limit 40\n  docfoo resources --read Book/content.md --plain\n  docfoo resources --search \"attention\" --rel papers --context 2\n\nAll resource operations are read-only; paths are relative to resources/."
)]
pub struct ResourcesArgs {
    /// List one level of the resource tree
    #[arg(long, help_heading = "Actions (choose one)")]
    pub list: bool,
    /// Recurse into folders with --list
    #[arg(long, requires = "list", conflicts_with_all = ["read", "outline", "search"], help_heading = "Browse and search")]
    pub tree: bool,
    /// Include figure paths with --list; print only figures with --read
    #[arg(long, requires = "list_or_read", conflicts_with_all = ["outline", "search", "plain", "offset", "limit"], help_heading = "Read options")]
    pub figures: bool,
    /// Folder/file scope for --list or --search
    #[arg(long, value_name = "DIR", requires = "list_or_search", conflicts_with_all = ["read", "outline"], help_heading = "Browse and search")]
    pub rel: Option<String>,
    /// Read a Markdown file
    #[arg(long, value_name = "REL", help_heading = "Actions (choose one)")]
    pub read: Option<String>,
    /// First line to read (1-based)
    #[arg(long, value_name = "N", requires = "read", conflicts_with_all = ["list", "outline", "search"], value_parser = positive_usize, help_heading = "Read options")]
    pub offset: Option<usize>,
    /// Maximum lines to read or search hits to return
    #[arg(long, value_name = "N", requires = "read_or_search", conflicts_with_all = ["list", "outline"], value_parser = positive_usize, help_heading = "Read and search limits")]
    pub limit: Option<usize>,
    /// Print only raw text: no line numbers, headers or footers
    #[arg(long, requires = "read", conflicts_with_all = ["list", "outline", "search"], help_heading = "Read options")]
    pub plain: bool,
    /// Print headings, line numbers and figure/table counts
    #[arg(long, value_name = "REL", help_heading = "Actions (choose one)")]
    pub outline: Option<String>,
    /// Case-insensitive substring search
    #[arg(long, value_name = "QUERY", help_heading = "Actions (choose one)")]
    pub search: Option<String>,
    /// Context lines around a search hit (0-5)
    #[arg(long, value_name = "N", requires = "search", conflicts_with_all = ["list", "read", "outline"], value_parser = context_lines, help_heading = "Browse and search")]
    pub context: Option<usize>,
}

#[derive(Debug, Args)]
#[command(group = ArgGroup::new("action").required(true).multiple(false).args(["list", "read"]), after_help = "Examples:\n  docfoo notes --list --resource Book/content.md\n  docfoo notes --read NOTE_ID --json")]
pub struct NotesArgs {
    /// List notes
    #[arg(long, help_heading = "Actions (choose one)")]
    pub list: bool,
    /// Filter --list to this resource path
    #[arg(
        long,
        value_name = "REL",
        requires = "list",
        conflicts_with = "read",
        help_heading = "Filters"
    )]
    pub resource: Option<String>,
    /// Read a note by ID
    #[arg(long, value_name = "ID", help_heading = "Actions (choose one)")]
    pub read: Option<String>,
}

#[derive(Debug, Args)]
#[command(
    after_help = "Example:\n  docfoo backup --out backups/library.zip\n\nKeep backups outside resources/, chats/ and agent sessions/. Includes supported library/chat data, not graphs, kg-chats, settings, credentials or models."
)]
pub struct BackupArgs {
    /// Output zip path (default: docfoo-backup-<timestamp>.zip)
    #[arg(long, value_name = "FILE", help_heading = "Destination")]
    pub out: Option<PathBuf>,
}

#[derive(Debug, Args)]
#[command(
    after_help = "Example:\n  docfoo restore backups/library.zip --yes\n\nReplaces resources, notes and supported chat data. Non-interactive/JSON use requires --yes. Other settings and credentials are preserved."
)]
pub struct RestoreArgs {
    /// App-compatible backup zip to restore
    pub file: PathBuf,
    /// Confirm replacement without prompting
    #[arg(long, help_heading = "Safety")]
    pub yes: bool,
}

#[derive(Debug, Args)]
#[command(
    group = ArgGroup::new("action").required(true).multiple(false).args(["list", "info", "download"]),
    group = ArgGroup::new("lookup").args(["info", "download"]),
    after_help = "Examples:\n  docfoo collections --list\n  docfoo collections --info ID\n  docfoo collections --download ID --name \"My Book\"\n\nExisting resources are suffixed unless --force is given. Existing graphs require --force."
)]
pub struct CollectionsArgs {
    /// List available collections
    #[arg(long, help_heading = "Actions (choose one)")]
    pub list: bool,
    /// Show details by ID or name
    #[arg(long, value_name = "ID|NAME", help_heading = "Actions (choose one)")]
    pub info: Option<String>,
    /// Download and install by ID or name
    #[arg(long, value_name = "ID|NAME", help_heading = "Actions (choose one)")]
    pub download: Option<String>,
    /// Restrict lookup to this collection type
    #[arg(
        long = "type",
        value_name = "TYPE",
        value_enum,
        requires = "lookup",
        conflicts_with = "list",
        help_heading = "Filters"
    )]
    pub kind: Option<CollectionKind>,
    /// Override a resource collection's installed name
    #[arg(long, value_name = "NAME", requires = "download", conflicts_with_all = ["list", "info"], help_heading = "Install options")]
    pub name: Option<String>,
    /// Allow replacement of an existing install
    #[arg(long, requires = "download", conflicts_with_all = ["list", "info"], help_heading = "Install options")]
    pub force: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CollectionKind {
    Resource,
    Kg,
}

#[derive(Debug, Args)]
pub struct CatalogFilters {
    /// Case-insensitive search by ID or display name
    #[arg(long, value_name = "TEXT", value_parser = non_blank_text, help_heading = "Filters")]
    pub search: Option<String>,
    /// Only providers with configured credentials in the selected auth profile/environment
    #[arg(long, help_heading = "Filters")]
    pub configured: bool,
    /// Refresh known model catalogs over the network (no model completions)
    #[arg(long, help_heading = "Catalog")]
    pub refresh: bool,
}

#[derive(Debug, Args)]
#[command(
    after_help = "Examples:\n  docfoo providers\n  docfoo --profile plus-one providers --configured\n  docfoo providers --search openai\n\nLists all known providers, including those not logged in. Configured means credentials are present, not that account access has been verified. Browse models next with `docfoo models --provider PROVIDER`. ChatGPT subscriptions use openai-codex; OpenAI API keys use openai."
)]
pub struct ProvidersArgs {
    #[command(flatten)]
    pub filters: CatalogFilters,
}

#[derive(Debug, Args)]
#[command(
    after_help = "Examples:\n  docfoo models --provider openai-codex\n  docfoo models --search gemini --vision\n  docfoo --profile plus-one models --configured --vision\n  docfoo models --provider openai-codex --refresh --json\n\nLists known catalog models, not a guarantee of account access. --vision means image input (useful for scanning), not native PDF input or image generation. Missing capability metadata is shown as unknown. Select a model with `docfoo model --set SLOT provider/model`; slots are chat, scan, scan-analysis and kg."
)]
pub struct ModelsArgs {
    #[command(flatten)]
    pub filters: CatalogFilters,
    /// Show models from this exact provider ID (see docfoo providers)
    #[arg(long, value_name = "PROVIDER", value_parser = non_blank_text, help_heading = "Filters")]
    pub provider: Option<String>,
    /// Only models that explicitly advertise image input
    #[arg(long, help_heading = "Filters")]
    pub vision: bool,
}

#[derive(Debug, Args)]
#[command(group = ArgGroup::new("action").required(true).multiple(false).args(["get", "set", "list"]), after_help = "Examples:\n  docfoo model --list --provider openai\n  docfoo model --get kg\n  docfoo model --set scan provider/model\n\nSlots: chat, scan, scan-analysis, kg. Model keys and settings are shared with the desktop app. For guided discovery, use `docfoo providers` and `docfoo models --vision`.")]
pub struct ModelArgs {
    /// Print a selected model (default slot: kg)
    #[arg(long, value_name = "SLOT", num_args = 0..=1, default_missing_value = "kg", help_heading = "Actions (choose one)")]
    pub get: Option<String>,
    /// Select a model: --set SLOT provider/model
    #[arg(long, value_names = ["SLOT", "KEY"], num_args = 2, help_heading = "Actions (choose one)")]
    pub set: Option<Vec<String>>,
    /// List providers and their models
    #[arg(long, help_heading = "Actions (choose one)")]
    pub list: bool,
    /// Restrict --list to this provider
    #[arg(long, value_name = "PROVIDER", requires = "list", conflicts_with_all = ["get", "set"], help_heading = "Catalog options")]
    pub provider: Option<String>,
    /// Refresh model catalogs over the network before --list
    #[arg(long, requires = "list", conflicts_with_all = ["get", "set"], help_heading = "Catalog options")]
    pub refresh: bool,
}

#[derive(Debug, Args)]
#[command(group = ArgGroup::new("action").required(true).multiple(false).args(["status", "set", "login", "logout"]), after_help = "Examples:\n  docfoo auth --status\n  docfoo --profile first auth --login openai-codex\n  docfoo --profile second auth --login openai-codex --no-browser\n  docfoo auth --set PROVIDER\n  secret-command | docfoo auth --set PROVIDER --key-stdin\n\nBrowser login requires an interactive terminal. Use --no-browser to open the URL in another browser profile/private window and choose a different account. Prefer the hidden terminal prompt or --key-stdin for API keys. --key exposes secrets in shell history/process arguments. Status never prints credentials.")]
pub struct AuthArgs {
    /// Show provider authentication status
    #[arg(long, help_heading = "Actions (choose one)")]
    pub status: bool,
    /// Restrict --status to this provider
    #[arg(long, value_name = "PROVIDER", requires = "status", conflicts_with_all = ["set", "login", "logout"], help_heading = "Filters")]
    pub provider: Option<String>,
    /// Store an API key for this provider
    #[arg(long, value_name = "PROVIDER", help_heading = "Actions (choose one)")]
    pub set: Option<String>,
    /// API key (prefer the hidden prompt or --key-stdin)
    #[arg(long, value_name = "KEY", requires = "set", conflicts_with_all = ["status", "login", "logout", "key_stdin"], help_heading = "Credential input")]
    pub key: Option<String>,
    /// Read the API key from piped stdin instead of prompting
    #[arg(long, requires = "set", conflicts_with_all = ["status", "login", "logout"], help_heading = "Credential input")]
    pub key_stdin: bool,
    /// Sign in using the provider's browser/device OAuth flow (ChatGPT: openai-codex)
    #[arg(long, value_name = "PROVIDER", help_heading = "Actions (choose one)")]
    pub login: Option<String>,
    /// Print the login URL without opening the default browser
    #[arg(long, requires = "login", conflicts_with_all = ["status", "set", "logout"], help_heading = "Browser login")]
    pub no_browser: bool,
    /// Remove a stored credential
    #[arg(long, value_name = "PROVIDER", help_heading = "Actions (choose one)")]
    pub logout: Option<String>,
}

#[derive(Debug, Args)]
#[command(
    after_help = "Examples:\n  docfoo setup --check\n  docfoo setup\n  docfoo setup --from /path/to/DocFoo/models\n\nUse `docfoo doctor` for broader, read-only health checks."
)]
pub struct SetupArgs {
    /// Report dependency file availability without changing anything
    #[arg(long, conflicts_with_all = ["from", "force", "layout_model_url"], help_heading = "Check")]
    pub check: bool,
    /// Copy the layout model from a local models directory
    #[arg(
        long,
        value_name = "DIR",
        conflicts_with = "layout_model_url",
        help_heading = "Provisioning"
    )]
    pub from: Option<PathBuf>,
    /// Download a custom layout model URL (no pinned checksum)
    #[arg(long, value_name = "URL", help_heading = "Provisioning")]
    pub layout_model_url: Option<String>,
    /// Re-download/re-copy even when present and valid
    #[arg(long, help_heading = "Provisioning")]
    pub force: bool,
}

#[derive(Debug, Args)]
pub struct VersionArgs {}

#[derive(Debug, Args)]
pub struct UpdateArgs {
    /// Check availability without downloading or changing binaries
    #[arg(long, help_heading = "Safety")]
    pub check: bool,
}

#[derive(Debug, Args)]
pub struct CompletionsArgs {
    /// Shell to generate completions for
    #[arg(value_enum)]
    pub shell: clap_complete::Shell,
}

fn non_blank_text(raw: &str) -> std::result::Result<String, String> {
    let value = raw.trim();
    if value.is_empty() || value.chars().any(char::is_control) {
        return Err("expected nonempty text without control characters".into());
    }
    Ok(value.to_string())
}

fn positive_usize(raw: &str) -> std::result::Result<usize, String> {
    raw.parse::<usize>()
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(|| "expected a positive integer".into())
}

fn parallelism(raw: &str) -> std::result::Result<usize, String> {
    positive_usize(raw).and_then(|n| {
        if n <= 40 {
            Ok(n)
        } else {
            Err("expected an integer from 1 to 40".into())
        }
    })
}

fn context_lines(raw: &str) -> std::result::Result<usize, String> {
    raw.parse::<usize>()
        .ok()
        .filter(|n| *n <= 5)
        .ok_or_else(|| "expected an integer from 0 to 5".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn command_contract_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn root_help_mentions_every_command() {
        let mut command = Cli::command();
        let help = command.render_help().to_string();
        for subcommand in command.get_subcommands() {
            assert!(
                help.contains(subcommand.get_name()),
                "missing {}",
                subcommand.get_name()
            );
        }
    }
}
