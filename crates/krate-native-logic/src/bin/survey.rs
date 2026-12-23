//! survey <name=dist>...: what the scripts of built sites use, as Markdown.

use krate_native_logic::{site, survey};
use std::collections::{BTreeMap, BTreeSet};

fn table(title: &str, counts: &BTreeMap<String, (usize, usize)>, least: usize) {
    println!("\n### {title}\n\n| name | uses | scripts |\n| --- | ---: | ---: |");
    let mut rows: Vec<_> = counts.iter().filter(|c| c.1.0 >= least).collect();
    rows.sort_by_key(|(k, (n, _))| (std::cmp::Reverse(*n), k.to_string()));
    for (name, (n, files)) in rows {
        println!("| `{name}` | {n} | {files} |");
    }
}

fn main() {
    for arg in std::env::args().skip(1) {
        let (name, dir) = arg.split_once('=').expect("name=dist");
        let root = std::path::Path::new(dir);
        let mut site = site::load(root).expect("a built site");
        let mut uses: BTreeMap<String, survey::Uses> = BTreeMap::new();
        let mut queue: Vec<String> = site.scripts.keys().cloned().collect();
        while let Some(key) = queue.pop() {
            if uses.contains_key(&key) {
                continue;
            }
            if !site.scripts.contains_key(&key) {
                let Ok(source) = std::fs::read_to_string(root.join(&key)) else {
                    println!("missing script {key}");
                    continue;
                };
                site.scripts.insert(
                    key.clone(),
                    site::Script {
                        source,
                        module: true,
                        inline: false,
                    },
                );
            }
            let script = &site.scripts[&key];
            let u = survey::survey(&script.source, script.module);
            for i in u.imports.iter().chain(&u.dynamic) {
                queue.extend(site::resolve(&key, i));
            }
            uses.insert(key, u);
        }
        println!("\n## {name}\n");
        println!(
            "{} pages, {} scripts, {} bytes",
            site.pages.len(),
            uses.len(),
            uses.values().map(|u| u.bytes).sum::<usize>()
        );
        for (k, u) in &uses {
            for e in &u.errors {
                println!("- {k}: does not parse: {e}");
            }
        }
        let mut features = BTreeMap::new();
        let mut globals = BTreeMap::new();
        let mut members = BTreeMap::new();
        for u in uses.values() {
            for (from, to) in [
                (&u.features, &mut features),
                (&u.globals, &mut globals),
                (&u.members, &mut members),
            ] {
                for (k, n) in from {
                    let e: &mut (usize, usize) = to.entry(k.clone()).or_default();
                    e.0 += n;
                    e.1 += 1;
                }
            }
        }
        table("Features", &features, 1);
        table("Globals", &globals, 1);
        table("Members", &members, 1);
        // Pages: what they load at once, and what they may import later.
        println!(
            "\n### Pages\n\n| page | scripts | KB at load | KB with import() | notable |\n| --- | ---: | ---: | ---: | --- |"
        );
        let notable = [
            "eval()",
            "Function()",
            "new Function",
            "with",
            "new Proxy",
            "generator",
            "async generator",
            "for await",
            "import() of a value",
            "prototype write",
            "tagged template",
            "new WeakRef",
        ];
        for (page, p) in &site.pages {
            let close = |dynamic: bool| {
                let mut seen: BTreeSet<String> = BTreeSet::new();
                let mut queue: Vec<String> = p.scripts.iter().cloned().collect();
                while let Some(k) = queue.pop() {
                    let Some(u) = uses.get(&k) else { continue };
                    if seen.insert(k.clone()) {
                        queue.extend(u.imports.iter().filter_map(|i| site::resolve(&k, i)));
                        if dynamic {
                            queue.extend(u.dynamic.iter().filter_map(|i| site::resolve(&k, i)));
                        }
                    }
                }
                seen
            };
            let (now, all) = (close(false), close(true));
            let size = |s: &BTreeSet<String>| {
                s.iter().map(|k| uses[k].bytes).sum::<usize>() as f64 / 1000.0
            };
            let mut notes: Vec<String> = p.remote.iter().map(|r| format!("remote {r}")).collect();
            for n in notable {
                let by: Vec<&str> = all
                    .iter()
                    .filter(|k| uses[*k].features.contains_key(n))
                    .map(|k| k.rsplit('/').next().unwrap_or(k))
                    .collect();
                if !by.is_empty() {
                    notes.push(format!("{n} ({})", by.join(", ")));
                }
            }
            println!(
                "| {page} | {} | {:.1} | {:.1} | {} |",
                all.len(),
                size(&now),
                size(&all),
                notes.join("; ")
            );
        }
    }
}
