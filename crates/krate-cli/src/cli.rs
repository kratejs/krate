//! What every command starts with: the parsed arguments, the project's
//! config and, when `logs` is on, the log of the run.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use krate_config::Config;
use krate_config::cli::{Flags, Invocation, load_command, parse_flags};
use krate_config::native::check_native_renderer;
use krate_dev::devlog::RunLog;

pub const C_RED: &str = "\x1b[31m";
pub const C_GREEN: &str = "\x1b[32m";
pub const C_YELLOW: &str = "\x1b[33m";
pub const C_CYAN: &str = "\x1b[36m";
pub const C_GRAY: &str = "\x1b[90m";
pub const C_BOLD: &str = "\x1b[1m";
pub const C_RESET: &str = "\x1b[0m";

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Prints `<label>: <message>` and gives the exit code of a failed command.
pub fn fail(label: &str, message: impl std::fmt::Display) -> ExitCode {
    krate_diag::errln!("{C_RED}{label}:{C_RESET} {message}");
    ExitCode::FAILURE
}

/// Prints diagnostics.
pub fn report(root: &Path, diags: &[krate_diag::Diagnostic]) {
    if !diags.is_empty() {
        krate_diag::err!("{}", krate_diag::report::for_terminal(root, diags));
    }
}

/// The parsed command line. As in Go, flags may stand anywhere, every
/// command accepts all of them and an unknown one is an error.
pub struct Cli {
    pub flags: Flags,
    /// The command and its arguments.
    pub args: Vec<String>,
    argv: Vec<String>,
}

impl Cli {
    /// Err is the message to print.
    pub fn parse(argv: Vec<String>) -> Result<Cli, String> {
        let (flags, args) = parse_flags(&argv)?;
        Ok(Cli { flags, args, argv })
    }

    pub fn command(&self) -> &str {
        self.args.first().map_or("", String::as_str)
    }

    /// The arguments as the config loader reads them.
    pub fn invocation(&self) -> Invocation {
        Invocation::from_process(self.argv.clone())
    }

    /// The project directory argument.
    pub fn dir(&self) -> &str {
        self.args.get(1).map_or(".", String::as_str)
    }

    /// The project directory, for the commands that work without a config
    /// that loads. A `--config` that does not exist is an error for them too.
    pub fn project_dir(&self) -> Result<PathBuf, ExitCode> {
        self.project_dir_at(self.dir(), "Error")
    }

    pub fn project_dir_at(&self, dir: &str, label: &str) -> Result<PathBuf, ExitCode> {
        let root = project_dir(dir).map_err(|e| fail(label, e))?;
        krate_config::load::check_explicit_config(&root.to_string_lossy(), &self.flags.config_path)
            .map_err(|e| fail("Config error", e))?;
        Ok(root)
    }

    /// Loads the project's config and prints its warnings, or what is wrong.
    pub fn load(&self) -> Result<Project, ExitCode> {
        self.load_with(&self.invocation())
    }

    /// [`Self::load`] for a command whose first argument may be something
    /// else than the project.
    pub fn load_from(&self, dir: &str) -> Result<Project, ExitCode> {
        let mut argv = vec![self.command().to_owned(), dir.to_owned()];
        for (flag, value) in [
            ("--config", &self.flags.config_path),
            ("--mode", &self.flags.mode),
        ] {
            if !value.is_empty() {
                argv.push(format!("{flag}={value}"));
            }
        }
        self.load_with(&Invocation::from_process(argv))
    }

    /// Puts `--renderer` and `--window` in place of what the config says.
    fn choose_renderer(&self, config: &mut Config) -> Result<(), String> {
        let flags = &self.flags.native;
        let (renderer, window) = (&*flags.renderer, &*flags.renderer_window);
        check_native_renderer((renderer, "--renderer"), (window, "--window"))?;
        if renderer.is_empty() && window.is_empty() {
            return Ok(());
        }
        let native = config.native.get_or_insert_default();
        for (own, given) in [
            (&mut native.renderer, renderer),
            (&mut native.renderer_window, window),
        ] {
            if !given.is_empty() {
                *own = given.to_owned();
            }
        }
        Ok(())
    }

    fn load_with(&self, invocation: &Invocation) -> Result<Project, ExitCode> {
        let mut loaded = load_command(invocation).map_err(|msg| {
            krate_diag::err!("{msg}");
            ExitCode::FAILURE
        })?;
        krate_diag::err!("{}", loaded.stderr);
        self.choose_renderer(&mut loaded.config)
            .map_err(|why| fail("Error", why))?;
        crate::notify::start(&loaded.config, self.command(), self.flags.json);
        Ok(Project {
            root: PathBuf::from(&loaded.root),
            config: loaded.config,
            env_mode: self.flags.mode.clone(),
            verbose: self.flags.verbose,
            simple: self.flags.simple,
        })
    }
}

/// A command's project.
pub struct Project {
    pub root: PathBuf,
    pub config: Config,
    /// `--mode`, which picks the .env files.
    pub env_mode: String,
    pub verbose: bool,
    pub simple: bool,
}

impl Project {
    pub fn builder(&self) -> krate_build::Builder {
        let mut b = krate_build::Builder::for_project(&self.root, self.config.clone());
        b.env_mode = Some(self.env_mode.clone());
        b.verbose = self.verbose;
        b
    }

    /// Builds for the web, with a progress display on the terminal. Marks for
    /// host code are an error: nothing would run it.
    pub fn build(
        &self,
        builder: &krate_build::Builder,
        opts: &krate_build::BuildOptions,
    ) -> Result<krate_build::BuildReport, krate_build::BuildFailure> {
        let sources = krate_native::Project::read(&self.root, &self.config);
        let marks = krate_native::target::check_web_build(&sources);
        if !marks.is_empty() {
            return Err(marks.into());
        }
        let _progress = crate::display::start(self.simple);
        builder.build(opts)
    }

    /// Copies what the command prints to a file while the result is held,
    /// when the config asks for logs.
    pub fn log(&self, command: &str) -> Log {
        let log = RunLog::start(&self.root, &self.config.logs, command).unwrap_or_else(|e| {
            krate_diag::errln!("  {C_YELLOW}! logs:{C_RESET} {e}");
            None
        });
        Log {
            log,
            root: self.root.clone(),
        }
    }
}

pub struct Log {
    log: Option<RunLog>,
    root: PathBuf,
}

impl Drop for Log {
    fn drop(&mut self) {
        if let Some(log) = self.log.take() {
            let path = log.finish();
            krate_diag::outln!(
                "  {C_GRAY}-{C_RESET} log saved to {}",
                rel_path(&self.root, &path)
            );
        }
    }
}

/// `p` relative to the project, with `/`; as it is when outside it.
pub fn rel_path(root: &Path, p: &Path) -> String {
    p.strip_prefix(root)
        .map_or_else(|_| p.display().to_string(), krate_build::check::site_rel)
}

/// An existing directory as an absolute path.
pub fn project_dir(dir: &str) -> Result<PathBuf, String> {
    let abs = PathBuf::from(krate_config::paths::abs(dir));
    match std::fs::metadata(&abs) {
        Ok(m) if m.is_dir() => Ok(abs),
        Ok(_) => Err(format!("project path {} is not a directory", abs.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(format!(
            "project directory {} does not exist (check the path; `krate init` creates a new project)",
            abs.display()
        )),
        Err(e) => Err(format!(
            "cannot read project directory {}: {e}",
            abs.display()
        )),
    }
}
