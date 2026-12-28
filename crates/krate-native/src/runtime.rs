//! The commands that run host code and workers outside of the shell.

use crate::app::Target;

/// The script, as the shell knows it.
const ENTRY: &str = "{entry}";
/// The directory of the sockets of the shell.
const SOCKETS: &str = "{sockdir}";

/// Whether host code for a runtime runs in a process of its own while an app
/// is developed.
pub fn is_child(runtime: &str) -> bool {
    ["node", "bun", "deno"].contains(&runtime)
}

/// The command that runs a script. The shell finds its program in PATH.
/// `inspect` is where a debugger can attach.
pub fn command(runtime: &str, permissions: &[String], inspect: Option<&str>) -> Vec<String> {
    let mut words: Vec<String> = match runtime {
        "bun" | "deno" => vec![runtime.into(), "run".into()],
        _ => vec!["node".into()],
    };
    words.extend(inspect.map(|at| format!("--inspect={at}")));
    match runtime {
        "bun" => {}
        "deno" => words.extend(deno_flags(permissions)),
        _ => words.push("--enable-source-maps".into()),
    }
    words.push(ENTRY.into());
    words
}

/// The flags of a Deno host in one program. It is compiled before anybody knows
/// its socket, so the ways to the shell are open wider: any file, and the
/// network where sockets count as that.
pub fn deno_flags_of_a_program(permissions: &[String], target: &Target) -> Vec<String> {
    let flags = deno_flags(permissions).into_iter();
    flags
        .map(|flag| match flag.split_once('=') {
            Some(("--allow-net", _)) if target.os == "windows" => "--allow-net=127.0.0.1".into(),
            Some((name, _)) => name.into(),
            None => flag,
        })
        .collect()
}

/// What Deno lets the script do. The permissions that are not here belong to
/// areas of the SDK, which the shell serves.
fn deno_flags(permissions: &[String]) -> Vec<String> {
    let has = |name: &str| permissions.iter().any(|p| p == name);
    let access = |all: bool, flag: &str| {
        if all {
            flag.to_owned()
        } else {
            format!("{flag}={SOCKETS}")
        }
    };
    let mut flags = vec!["--no-prompt".into(), "--allow-env".into()];
    flags.push(access(has("fs") || has("fs:read"), "--allow-read"));
    flags.push(access(has("fs"), "--allow-write"));
    // The way to the shell: loopback on Windows, a socket elsewhere, which
    // newer versions count as network.
    flags.push(if has("net") {
        "--allow-net".into()
    } else {
        "--allow-net=127.0.0.1,unix:{socket}".into()
    });
    if has("os:info") {
        flags.push("--allow-sys".into());
    }
    flags
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(runtime: &str, permissions: &[&str], inspect: Option<&str>) -> String {
        let permissions: Vec<String> = permissions.iter().map(|p| (*p).to_owned()).collect();
        command(runtime, &permissions, inspect).join(" ")
    }

    #[test]
    fn commands_of_the_runtimes() {
        assert_eq!(line("node", &[], None), "node --enable-source-maps {entry}");
        assert_eq!(line("bun", &["fs"], None), "bun run {entry}");
        assert_eq!(
            line("deno", &["clipboard"], None),
            "deno run --no-prompt --allow-env --allow-read={sockdir} --allow-write={sockdir} --allow-net=127.0.0.1,unix:{socket} {entry}"
        );
        assert_eq!(
            line("deno", &["fs", "net", "os:info"], None),
            "deno run --no-prompt --allow-env --allow-read --allow-write --allow-net --allow-sys {entry}"
        );
        assert!(line("deno", &["fs:read"], None).contains("--allow-read --allow-write={sockdir}"));
    }

    #[test]
    fn a_program_of_deno_has_no_socket_yet() {
        let flags = |permissions: &[String], target| {
            let target = Target::parse(target).expect("a target");
            deno_flags_of_a_program(permissions, &target).join(" ")
        };
        let least = "--no-prompt --allow-env --allow-read --allow-write --allow-net";
        assert_eq!(flags(&[], "linux/amd64"), least);
        assert_eq!(flags(&[], "windows/amd64"), format!("{least}=127.0.0.1"));
        assert_eq!(flags(&["net".into()], "windows/amd64"), least);
    }

    #[test]
    fn a_debugger_attaches_before_the_script() {
        let at = Some("127.0.0.1:9229");
        assert_eq!(
            line("node", &[], at),
            "node --inspect=127.0.0.1:9229 --enable-source-maps {entry}"
        );
        assert_eq!(
            line("bun", &[], at),
            "bun run --inspect=127.0.0.1:9229 {entry}"
        );
    }
}
