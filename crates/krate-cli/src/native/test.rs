//! `krate native test [dir] [patterns...]`.

use std::process::ExitCode;

use krate_native::app::{self, Build, Develop, Lookup};
use krate_native::testing;

use crate::cli::{C_GRAY, C_RESET, C_YELLOW, Cli, fail, report};

const APP: &str = ".krate/native/test";
const TESTS: &str = ".krate/native-test/run";
const CONFIGS: [&str; 4] = [
    "krate.config.ts",
    "krate.config.js",
    "krate.config.mjs",
    "krate.config.json",
];

pub fn run(cli: &Cli) -> ExitCode {
    let flags = &cli.flags.native;
    if flags.browser {
        return fail(
            "Error",
            "krate native test --browser is not available: the tests drive the native shell. Use krate native dev --browser to look at the app in a browser",
        );
    }
    let workers = match flags.workers.as_str() {
        "" => Ok(1),
        n => n.parse::<usize>(),
    };
    let Ok(workers @ 1..) = workers else {
        let given = &flags.workers;
        return fail(
            "Error",
            format!("--workers {given:?} is not a number of files"),
        );
    };
    // The first argument is the project when it is one, and a pattern otherwise.
    let is_project = |dir: &str| {
        let dir = std::path::PathBuf::from(krate_config::paths::abs(dir));
        CONFIGS.iter().any(|c| dir.join(c).is_file())
    };
    let given = cli.args.get(1..).unwrap_or_default();
    let (dir, patterns) = match given {
        [first, rest @ ..] if is_project(first) => (first.as_str(), rest),
        all => (".", all),
    };
    let project = match cli.load_from(dir) {
        Ok(project) => project,
        Err(code) => return code,
    };
    let _log = project.log("native test");
    let mut builder = project.builder();
    let root = builder.root.clone();
    let files = match testing::find(&root, patterns) {
        Ok(files) => files,
        Err(why) => return fail("Error", why),
    };
    if flags.list {
        for file in files {
            krate_diag::outln!("{}", crate::cli::rel_path(&root, &file));
        }
        return ExitCode::SUCCESS;
    }
    let needed = testing::check_display().and_then(|()| {
        let shell = Lookup::for_app(&flags.shell, &project.config).find(&Default::default())?;
        Ok((shell, testing::node()?))
    });
    let (shell, node) = match needed {
        Ok(found) => found,
        Err(why) => return fail("Error", why),
    };
    if !root
        .join("node_modules/@krate/app/dist/driver.js")
        .is_file()
    {
        return fail(
            "Error",
            "@krate/app has no test driver in this project (node_modules/@krate/app/dist/driver.js is missing); install a @krate/app version that ships @krate/app/driver",
        );
    }

    krate_diag::outln!("  Building native app for test...");
    builder.dev_mode = true;
    let options = Build {
        develop: Some(Develop::default()),
        verbose: cli.flags.verbose,
        ..Build::new(&root, APP)
    };
    let to = krate_diag::paths::native(root.join(TESTS));
    let built = {
        let _progress = crate::display::start(project.simple);
        app::build(builder, &options)
            .and_then(|app| Ok((app, testing::bundle(&root, &files, &to)?)))
    };
    let (app, tests) = match built {
        Ok(built) => built,
        Err(errors) => {
            report(&root, &errors);
            return fail("Error", "the app did not build");
        }
    };
    report(&root, &app.warnings);
    for note in &app.notes {
        krate_diag::outln!("  {C_YELLOW}! {note}{C_RESET}");
    }
    krate_diag::outln!(
        "  {C_GRAY}Running {} test file(s)...{C_RESET}\n",
        files.len()
    );
    let run = testing::Run {
        root: &root,
        node: &node,
        shell: &shell,
        app: &app.dir,
        tests: &tests,
        grep: &flags.grep,
        workers,
    };
    match run.start() {
        Ok(status) if status.success() => ExitCode::SUCCESS,
        Ok(status) => {
            let code = status.code().and_then(|c| u8::try_from(c).ok());
            ExitCode::from(code.unwrap_or(1))
        }
        Err(e) => fail("Error", format!("running node: {e}")),
    }
}
