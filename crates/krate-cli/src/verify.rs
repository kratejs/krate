//! Browser checks are opt-in. Never start a build or install a browser here.
use crate::cli::Cli;
use krate_tools::mcp::verify::{self, Report, Request};
use serde_json::json;
use std::collections::BTreeSet;
use std::process::ExitCode;

#[derive(Default)]
struct Args {
    request: Request,
    dir: String,
    json: bool,
    watch: bool,
}

fn parse(args: &[String]) -> Result<Args, String> {
    let mut opts = Args {
        dir: ".".into(),
        ..Default::default()
    };
    let r = &mut opts.request;
    let mut base = None;
    let mut changed = false;
    let mut it = args.iter();
    while let Some(word) = it.next() {
        let (flag, inline) = word
            .split_once('=')
            .map_or((word.as_str(), None), |(a, b)| (a, Some(b)));
        if inline.is_some()
            && matches!(
                flag,
                "--json"
                    | "--ci"
                    | "--strict"
                    | "--changed"
                    | "--watch"
                    | "--visual"
                    | "--overlay"
                    | "--sequential"
            )
        {
            return Err(format!("{flag} does not accept a value"));
        }
        let mut val = || {
            inline
                .or_else(|| it.next().map(String::as_str))
                .filter(|s| !s.is_empty() && !s.starts_with("--"))
                .ok_or_else(|| format!("{flag} needs a value"))
        };
        match flag {
            "--viewport" => {
                let (w, h) = val()?
                    .split_once('x')
                    .ok_or("Expected --viewport WIDTHxHEIGHT")?;
                r.viewports.push((
                    w.parse().map_err(|_| "Invalid width")?,
                    h.parse().map_err(|_| "Invalid height")?,
                ))
            }
            "--from" => r.from = val()?.into(),
            "--base" => base = Some(val()?.to_string()),
            "--dir" => opts.dir = val()?.into(),
            "--engine" => r.engine = val()?.into(),
            "--profile" => r.profile = val()?.into(),
            "--locale" => r.locale = val()?.into(),
            "--state" => r.state = val()?.into(),
            "--sample" => r.sample = Some(val()?.parse().map_err(|_| "Invalid sample size")?),
            "--port" => {
                r.port = Some(
                    val()?
                        .parse()
                        .ok()
                        .filter(|n| *n > 0)
                        .ok_or("Expected a loopback port between 1 and 65535")?,
                )
            }
            "--view" => {
                r.view = val()?.into();
                r.visual = true
            }
            "--selector" => r.selector = val()?.into(),
            "--tile" => r.tile = val()?.parse().map_err(|_| "Invalid tile index")?,
            "--json" => opts.json = true,
            "--ci" => r.ci = true,
            "--strict" => r.strict = true,
            "--changed" => changed = true,
            "--watch" => opts.watch = true,
            "--visual" => r.visual = true,
            "--overlay" => r.overlay = true,
            "--sequential" => r.sequential = true,
            s if s.starts_with('/') => r.routes.push(word.clone()),
            s if !s.starts_with('-') && opts.dir == "." => opts.dir = word.clone(),
            _ => {
                return Err(format!(
                    "Unexpected argument {word}. See krate verify --help."
                ));
            }
        }
    }
    if changed {
        r.changed_base = Some(base.unwrap_or_else(|| "HEAD".into()));
        if !r.routes.is_empty() {
            return Err("Use --changed or explicit routes separately.".into());
        }
    } else if base.is_some() {
        return Err("--base requires --changed".into());
    }
    if opts.watch && r.visual && !opts.json {
        return Err(
            "Use --json for watch captures to avoid writing a file on every change.".into(),
        );
    }
    if opts.watch && r.ci {
        return Err("--watch cannot be combined with --ci".into());
    }
    if r.port.is_some() && !r.from.is_empty() {
        return Err("Choose --port or --from".into());
    }
    if r.visual && changed {
        return Err("Select a single route for --visual".into());
    }
    if r.visual {
        if r.routes.is_empty() {
            r.routes.push("/".into())
        }
    }
    Ok(opts)
}
fn print(report: &Report, r: &Request, json: bool) {
    if json {
        let mut value = serde_json::to_value(report).unwrap();
        if let Some(image) = &report.image {
            value["pngBase64"] = json!(image)
        }
        krate_diag::outln!("{value}");
        return;
    }
    let c = &report.coverage;
    krate_diag::outln!(
        "{} routes · {} layouts checked · {} findings · {} incomplete · {} omitted",
        c["routes"],
        c["executed"],
        report.findings.len(),
        report.incomplete.len(),
        c["omitted"]
    );
    for f in report.findings.iter().take(3) {
        let instances = f["instances"].as_array().unwrap();
        let first = &instances[0];
        let ev = &first["evidence"];
        let routes = instances
            .iter()
            .map(|x| x["route"].as_str())
            .collect::<BTreeSet<_>>();
        let label = if ev["check"] == "overflow" {
            "Root scrolls"
        } else {
            "Centre offset"
        };
        let route = first["route"].as_str().unwrap();
        let route = if route
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"/_-.".contains(&c))
        {
            route.to_owned()
        } else {
            format!("'{}'", route.replace('\'', "'\\''"))
        };
        let mut replay = format!(
            "krate verify {route} --viewport {}x{}",
            first["width"], first["height"]
        );
        for (flag, value) in [
            ("profile", &r.profile),
            ("state", &r.state),
            ("engine", &r.engine),
            ("locale", &r.locale),
            ("from", &r.from),
        ] {
            if !value.is_empty() {
                replay.push_str(&format!(" --{flag} {value}"))
            }
        }
        if let Some(port) = r.port {
            replay.push_str(&format!(" --port {port}"))
        }
        krate_diag::outln!(
            "{}  {label} {}px on {} axis · {} routes, {} layouts\n  {replay}",
            f["target"].as_str().unwrap_or("root"),
            ev["offset"],
            ev["axis"].as_str().unwrap_or("inline"),
            routes.len(),
            instances.len()
        );
    }
    if report.findings.len() > 3 {
        krate_diag::outln!(
            "{} more findings. Use --json for all cases.",
            report.findings.len() - 3
        )
    }
    let mut reasons = BTreeSet::new();
    for i in report
        .incomplete
        .iter()
        .filter(|i| reasons.insert(i["reason"].as_str()))
        .take(3)
    {
        krate_diag::outln!(
            "Incomplete  {} {}",
            i["route"].as_str().unwrap_or(""),
            i["reason"].as_str().unwrap_or("")
        )
    }
    for w in report.warnings.iter().take(3) {
        krate_diag::outln!("{w}")
    }
    if r.strict {
        let n: usize = report
            .cases
            .iter()
            .filter_map(|c| c["review"].as_array())
            .map(Vec::len)
            .sum();
        if n > 0 {
            krate_diag::outln!("{n} observations for review only. Use --json for details.")
        }
    }
}

pub fn run(args: &[String]) -> ExitCode {
    if args.iter().any(|a| a == "--help" || a == "-h") {
        krate_diag::out!("{}", crate::help::command("verify").unwrap());
        return ExitCode::SUCCESS;
    }
    let fail = |e: String| {
        if args.iter().any(|a| a == "--json") {
            krate_diag::outln!("{}", json!({"version":1,"incomplete":[{"reason":e}]}))
        } else {
            krate_diag::errln!("Verification incomplete. {e}")
        };
        ExitCode::from(2)
    };
    let opts = match parse(args) {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    let cli = match Cli::parse(vec!["verify".into(), opts.dir.clone()]) {
        Ok(c) => c,
        Err(e) => return fail(e),
    };
    let Ok(project) = cli.load() else {
        return fail("Cannot load project configuration".into());
    };
    let out = project.root.join(&project.config.out_dir);
    loop {
        let revision = verify::stamp(&project.root, &out).ok();
        let result = if let Some(rev) = revision.filter(|_| opts.watch) {
            verify::watch_once(&project.root, &out, &opts.request, rev)
        } else {
            verify::run(&project.root, &out, &opts.request).map(Some)
        };
        match result {
            Ok(None) => continue,
            Ok(Some(report)) => {
                print(&report, &opts.request, opts.json);
                if !opts.json && report.image.is_some() && report.incomplete.is_empty() {
                    match verify::save_image(&project.root, &report) {
                        Ok(path) => krate_diag::outln!("Image  {}", path.display()),
                        Err(e) => return fail(e),
                    }
                }
                if !opts.watch {
                    return ExitCode::from(report.code());
                }
            }
            Err(e) => return fail(e),
        }
        while verify::stamp(&project.root, &out).ok() == revision {
            std::thread::sleep(std::time::Duration::from_millis(400));
        }
    }
}
