//! The standard command line arguments of an Ixa model.
//!
//! [`IxaArgs`] is a `clap` argument struct and [`Context::from_args`] creates a context
//! configured from it. A model that adds options flattens `IxaArgs` into its parser:
//!
//! ```no_run
//! use clap::Parser;
//! use ixa::prelude::*;
//!
//! #[derive(Parser)]
//! struct Cli {
//!     #[command(flatten)]
//!     ixa: IxaArgs,
//!     /// Number of people to create
//!     #[arg(long, default_value_t = 1000)]
//!     population: usize,
//! }
//!
//! fn main() -> Result<(), IxaError> {
//!     let cli = Cli::parse();
//!     let mut context = Context::from_args(&cli.ixa)?;
//!     println!("population: {}", cli.population);
//!     context.execute();
//!     Ok(())
//! }
//! ```
//!
//! A model that adds none needs no `clap` dependency:
//! `Context::from_args(IxaArgs::parse())`.

use std::borrow::Borrow;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use clap::{ArgAction, Command, CommandFactory, FromArgMatches, Parser};

use crate::context::Context;
use crate::error::IxaError;
use crate::global_properties::load_global_properties_from_map;
use crate::log::level_to_string_list;
use crate::random::ContextRandomExt;
use crate::report::ContextReportExt;
use crate::{info, set_log_level, set_module_filters, LevelFilter};

/// The standard command line arguments of an Ixa model.
// `about = None` keeps the doc comment above from becoming the description of a parser
// this is flattened into.
#[derive(Parser, Debug, Clone, Default, PartialEq, Eq)]
#[command(about = None)]
pub struct IxaArgs {
    /// Random seed
    #[arg(short, long, default_value = "0")]
    pub random_seed: u64,

    /// Optional path for a global properties config file
    #[arg(short, long, value_name = "CONFIG_FILE")]
    pub config: Option<PathBuf>,

    /// Optional path for report output
    #[arg(short, long = "output")]
    pub output_dir: Option<PathBuf>,

    /// Optional prefix for report files
    #[arg(long = "prefix")]
    pub file_prefix: Option<String>,

    /// Overwrite existing report files?
    #[arg(short, long)]
    pub force_overwrite: bool,

    /// Enable logging
    #[arg(short, long)]
    pub log_level: Option<String>,

    #[arg(
        short,
        long,
        action = ArgAction::Count,
        long_help = r#"Increase logging verbosity (-v, -vv, -vvv, etc.)

| Level   | ERROR | WARN | INFO | DEBUG | TRACE |
|---------|-------|------|------|-------|-------|
| Default |   ✓   |      |      |       |       |
| -v      |   ✓   |  ✓   |  ✓   |       |       |
| -vv     |   ✓   |  ✓   |  ✓   |   ✓   |       |
| -vvv    |   ✓   |  ✓   |  ✓   |   ✓   |   ✓   |
"#)]
    pub verbose: u8,

    /// Set logging to WARN level. Shortcut for `--log-level warn`.
    #[arg(long)]
    pub warn: bool,

    /// Set logging to DEBUG level. Shortcut for `--log-level DEBUG`.
    #[arg(long)]
    pub debug: bool,

    /// Set logging to TRACE level. Shortcut for `--log-level TRACE`.
    #[arg(long)]
    pub trace: bool,

    /// Suppresses the printout of summary statistics at the end of the simulation.
    #[arg(long)]
    pub no_stats: bool,
}

impl IxaArgs {
    /// Parses the process's command line. Prints the message and exits on `--help` or on
    /// invalid arguments, as `clap::Parser::parse` does.
    #[must_use]
    pub fn parse() -> Self {
        let mut command = Self::standalone_command();
        let mut matches = command.get_matches_mut();
        <Self as FromArgMatches>::from_arg_matches_mut(&mut matches)
            .unwrap_or_else(|error| error.format(&mut command).exit())
    }

    fn standalone_command() -> Command {
        <Self as CommandFactory>::command()
            .about("The standard command line arguments of an Ixa model")
    }

    /// The log levels these arguments ask for, without installing them. The global level is
    /// the most verbose of `--log-level`, `-v` and the shortcut flags.
    fn log_levels(&self) -> Result<LogLevels, IxaError> {
        let mut global = crate::log::DEFAULT_LOG_LEVEL;
        let mut modules = Vec::new();

        if let Some(log_level) = self.log_level.as_deref() {
            if log_level.contains('=') {
                modules = parse_module_log_levels(log_level)?;
            } else {
                global = parse_level(log_level)?;
            }
        }

        if self.verbose > 0 {
            let verbose_level = match self.verbose {
                1 => LevelFilter::Info,
                2 => LevelFilter::Debug,
                _ => LevelFilter::Trace,
            };
            global = global.max(verbose_level);
        }
        if self.warn {
            global = global.max(LevelFilter::Warn);
        }
        if self.debug {
            global = global.max(LevelFilter::Debug);
        }
        if self.trace {
            global = LevelFilter::Trace;
        }
        Ok(LogLevels { global, modules })
    }
}

#[derive(Debug, PartialEq)]
struct LogLevels {
    global: LevelFilter,
    modules: Vec<(String, LevelFilter)>,
}

impl LogLevels {
    /// Installs the levels for the whole process. The global level is always set, so the
    /// logger is in place (and errors are logged) when no logging argument was given.
    fn install(&self) {
        if !self.modules.is_empty() {
            let module_filters: Vec<(&String, LevelFilter)> = self
                .modules
                .iter()
                .map(|(module, module_level)| (module, *module_level))
                .collect();
            set_module_filters(module_filters.as_slice());
            for (module, module_level) in &self.modules {
                println!("Logging enabled for {module} at level {module_level}");
            }
        }
        println!(
            "Current log levels enabled: {}",
            level_to_string_list(self.global)
        );
        println!("Run {} --help -v to see more options", binary_name());
        set_log_level(self.global);
    }
}

fn parse_level(level_name: &str) -> Result<LevelFilter, IxaError> {
    let level_name = level_name.trim();
    LevelFilter::from_str(level_name).map_err(|_| IxaError::InvalidLogLevel {
        level: level_name.to_string(),
    })
}

/// Parses `module=level` pairs separated by commas. Spaces around a module or a level are
/// ignored.
fn parse_module_log_levels(pairs: &str) -> Result<Vec<(String, LevelFilter)>, IxaError> {
    let mut module_levels = Vec::new();
    for pair in pairs.split(',') {
        let Some((module, level_name)) = pair.split_once('=') else {
            return Err(IxaError::InvalidLogLevelValue {
                pair: pair.trim().to_string(),
            });
        };
        let module = module.trim();
        if module.is_empty() {
            return Err(IxaError::InvalidLogLevelKey {
                pair: pair.trim().to_string(),
            });
        }
        module_levels.push((module.to_string(), parse_level(level_name)?));
    }
    Ok(module_levels)
}

fn load_config(context: &mut Context, config_path: &Path) -> Result<(), IxaError> {
    println!("Loading global properties from: {config_path:?}");
    let config_file = std::fs::File::open(config_path)?;
    let reader = std::io::BufReader::new(config_file);
    let config: serde_json::Map<String, serde_json::Value> = serde_json::from_reader(reader)?;
    // Until 5.x this key held arguments merged with the command line.
    if config.contains_key("args") {
        return Err(IxaError::InvalidConfigSection {
            section: "args".to_string(),
            message: "arguments are no longer read from the config file; \
                      pass them on the command line and remove `args`"
                .to_string(),
        });
    }
    load_global_properties_from_map(context, config)
}

fn binary_name() -> String {
    let program = std::env::args_os().next();
    program
        .as_deref()
        .map(Path::new)
        .and_then(Path::file_name)
        .and_then(|name| name.to_str())
        .unwrap_or("[model]")
        .to_string()
}

/// Everything `Context::from_args` does except logging, which belongs to the process: the
/// unit tests use this so they do not change the log level under other tests.
fn configure_context(args: &IxaArgs) -> Result<Context, IxaError> {
    let mut context = Context::new();

    if let Some(config_path) = args.config.as_deref() {
        load_config(&mut context, config_path)?;
    }

    let report_options = context.report_options();
    if let Some(output_dir) = args.output_dir.as_ref() {
        report_options.directory(output_dir.clone());
    }
    if let Some(file_prefix) = args.file_prefix.as_ref() {
        report_options.file_prefix(file_prefix.clone());
    }
    if args.force_overwrite {
        report_options.overwrite(true);
    }

    context.init_random(args.random_seed);
    context.print_execution_statistics = !args.no_stats;
    Ok(context)
}

impl Context {
    /// Creates a context configured from command line arguments: global properties loaded
    /// from `--config`, report options, log levels, the random seed and whether execution
    /// statistics are printed. The model then sets itself up and calls
    /// [`execute`](Context::execute). Takes the arguments by value or by reference.
    ///
    /// Log levels belong to the process, not the context, and every call sets them: errors
    /// only when no logging argument is given.
    ///
    /// # Errors
    /// If the config file cannot be read or does not match the model's global properties,
    /// or if `--log-level` is not a level or a list of `module=level` pairs.
    pub fn from_args(args: impl Borrow<IxaArgs>) -> Result<Context, IxaError> {
        let args = args.borrow();
        let log_levels = args.log_levels()?;
        log_levels.install();
        let context = configure_context(args)?;

        if context.print_execution_statistics && cfg!(target_family = "wasm") {
            info!("the print-stats option is enabled; some statistics are not supported for the wasm target family");
        }
        Ok(context)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use clap_markdown::{help_markdown_command_custom, MarkdownOptions};
    use serde::{Deserialize, Serialize};
    use tempfile::tempdir;

    use super::*;
    use crate::global_properties::ContextGlobalPropertiesExt;
    use crate::{define_global_property, define_rng};

    fn fixture_path(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("integration-tests/fixtures/global-properties")
            .join(name)
    }

    /// A description that flattening `IxaArgs` must leave alone
    #[derive(Parser, Debug)]
    struct ModelCli {
        #[command(flatten)]
        ixa: IxaArgs,
        #[arg(short, long, default_value_t = 0)]
        population: u32,
    }

    #[test]
    fn default_args_match_an_empty_command_line() {
        let parsed = <IxaArgs as Parser>::parse_from(["model"]);
        assert_eq!(parsed, IxaArgs::default());
    }

    #[test]
    fn flattened_args_parse_beside_the_models_own() {
        let cli = ModelCli::parse_from([
            "model",
            "--random-seed",
            "7",
            "--population",
            "12",
            "--output",
            "data",
            "-vv",
        ]);
        assert_eq!(cli.population, 12);
        assert_eq!(cli.ixa.random_seed, 7);
        assert_eq!(cli.ixa.output_dir, Some(PathBuf::from("data")));
        assert_eq!(cli.ixa.verbose, 2);
    }

    #[derive(Parser)]
    struct UndescribedCli {
        #[command(flatten)]
        ixa: IxaArgs,
    }

    #[test]
    fn flattening_leaves_the_models_description_alone() {
        let about = ModelCli::command().get_about().map(ToString::to_string);
        assert_eq!(
            about.as_deref(),
            Some("A description that flattening `IxaArgs` must leave alone")
        );
        assert!(UndescribedCli::command().get_about().is_none());
        let _ = UndescribedCli::parse_from(["model"]).ixa;
    }

    #[test]
    fn default_args_give_a_usable_context() {
        let mut context = configure_context(&IxaArgs::default()).unwrap();
        assert!(context.print_execution_statistics);
        context.execute();
    }

    #[test]
    fn random_seed_is_applied() {
        define_rng!(FromArgsRng);
        let args = IxaArgs {
            random_seed: 42,
            ..Default::default()
        };
        let context = configure_context(&args).unwrap();

        let mut expected = Context::new();
        expected.init_random(42);
        assert_eq!(
            context.sample_range(FromArgsRng, 0..100),
            expected.sample_range(FromArgsRng, 0..100)
        );
    }

    #[derive(Serialize, Deserialize)]
    pub struct RunnerPropertyType {
        field_int: u32,
    }
    define_global_property!(RunnerProperty, RunnerPropertyType);

    #[test]
    fn config_loads_global_properties() {
        let args = IxaArgs {
            config: Some(fixture_path("global_properties_runner.json")),
            ..Default::default()
        };
        let context = configure_context(&args).unwrap();
        let property = context.get_global_property_value(RunnerProperty).unwrap();
        assert_eq!(property.field_int, 0);
    }

    #[test]
    fn config_with_an_args_section_is_rejected() {
        let temp_dir = tempdir().unwrap();
        let config_path = temp_dir.path().join("config.json");
        fs::write(
            &config_path,
            r#"{ "args": { "random_seed": 42 }, "ixa.RunnerProperty": { "field_int": 7 } }"#,
        )
        .unwrap();

        let args = IxaArgs {
            config: Some(config_path),
            ..Default::default()
        };
        let error = configure_context(&args).err().unwrap();
        assert!(matches!(
            &error,
            IxaError::InvalidConfigSection { section, .. } if section == "args"
        ));
        assert!(error.to_string().contains("no longer read"));
    }

    #[test]
    fn missing_config_file_is_an_error() {
        let args = IxaArgs {
            config: Some(PathBuf::from("no/such/config.json")),
            ..Default::default()
        };
        assert!(configure_context(&args).is_err());
    }

    #[test]
    fn report_options_are_applied() {
        let args = IxaArgs {
            output_dir: Some(PathBuf::from("data")),
            file_prefix: Some("test".to_string()),
            force_overwrite: true,
            ..Default::default()
        };
        let mut context = configure_context(&args).unwrap();
        let options = context.report_options();
        assert_eq!(options.output_dir, PathBuf::from("data"));
        assert_eq!(options.file_prefix, "test".to_string());
        assert!(options.overwrite);
    }

    #[test]
    fn no_stats_turns_off_execution_statistics() {
        let args = IxaArgs {
            no_stats: true,
            ..Default::default()
        };
        let context = configure_context(&args).unwrap();
        assert!(!context.print_execution_statistics);
    }

    // `log_levels` installs nothing: the log level is global to the test process.
    #[test]
    fn the_most_verbose_logging_flag_wins() {
        let level_for = |argv: &[&str]| {
            let mut full_argv = vec!["model"];
            full_argv.extend_from_slice(argv);
            <IxaArgs as Parser>::parse_from(full_argv)
                .log_levels()
                .unwrap()
                .global
        };
        assert_eq!(level_for(&[]), crate::log::DEFAULT_LOG_LEVEL);
        assert_eq!(level_for(&["--log-level", "info"]), LevelFilter::Info);
        assert_eq!(level_for(&["-v"]), LevelFilter::Info);
        assert_eq!(level_for(&["-vv"]), LevelFilter::Debug);
        assert_eq!(level_for(&["-vvv"]), LevelFilter::Trace);
        assert_eq!(level_for(&["--warn"]), LevelFilter::Warn);
        assert_eq!(level_for(&["--warn", "-vv"]), LevelFilter::Debug);
        assert_eq!(
            level_for(&["--log-level", "trace", "--debug"]),
            LevelFilter::Trace
        );
        assert_eq!(
            level_for(&["--trace", "--log-level", "warn"]),
            LevelFilter::Trace
        );
    }

    #[test]
    fn malformed_log_level_is_an_error() {
        let args = IxaArgs {
            log_level: Some("ixa=loud".to_string()),
            ..Default::default()
        };
        assert!(matches!(
            args.log_levels(),
            Err(IxaError::InvalidLogLevel { level }) if level == "loud"
        ));

        let args = IxaArgs {
            log_level: Some("loud".to_string()),
            ..Default::default()
        };
        assert!(matches!(
            args.log_levels(),
            Err(IxaError::InvalidLogLevel { level }) if level == "loud"
        ));

        let args = IxaArgs {
            log_level: Some("ixa=debug,info".to_string()),
            ..Default::default()
        };
        assert!(matches!(
            args.log_levels(),
            Err(IxaError::InvalidLogLevelValue { pair }) if pair == "info"
        ));

        // An empty module name used to reach the logger and panic there.
        let args = IxaArgs {
            log_level: Some("=trace".to_string()),
            ..Default::default()
        };
        assert!(matches!(
            args.log_levels(),
            Err(IxaError::InvalidLogLevelKey { .. })
        ));

        let args = IxaArgs {
            log_level: Some("ixa=error=bogus".to_string()),
            ..Default::default()
        };
        assert!(matches!(
            args.log_levels(),
            Err(IxaError::InvalidLogLevel { level }) if level == "error=bogus"
        ));
    }

    #[test]
    fn module_log_levels_ignore_spaces() {
        let args = IxaArgs {
            log_level: Some("ixa=debug, my_model = Info".to_string()),
            ..Default::default()
        };
        assert_eq!(
            args.log_levels().unwrap(),
            LogLevels {
                global: crate::log::DEFAULT_LOG_LEVEL,
                modules: vec![
                    ("ixa".to_string(), LevelFilter::Debug),
                    ("my_model".to_string(), LevelFilter::Info),
                ],
            }
        );
    }

    /// `docs/book/src/cli-usage.md` is generated from the help text, and is part of the
    /// crate docs. Run this test with `IXA_WRITE_CLI_USAGE=1` to rewrite it.
    #[test]
    fn cli_usage_page_matches_the_help_text() {
        let options = MarkdownOptions::new()
            .show_footer(false)
            .show_aliases(true)
            .show_table_of_contents(false)
            .title("Command Line Usage".to_string());
        let command = IxaArgs::standalone_command();
        let generated = help_markdown_command_custom(&command, &options);

        let page_path =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("docs/book/src/cli-usage.md");
        if std::env::var_os("IXA_WRITE_CLI_USAGE").is_some_and(|value| value == "1") {
            fs::write(&page_path, generated).unwrap();
            return;
        }
        let page = fs::read_to_string(&page_path)
            .unwrap()
            .replace("\r\n", "\n");
        assert_eq!(
            page, generated,
            "docs/book/src/cli-usage.md is out of date: rerun this test with IXA_WRITE_CLI_USAGE=1"
        );
    }
}
