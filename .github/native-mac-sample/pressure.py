"""Measure synchronous redraw traffic within the existing AppKit opening check."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

root = Path("crates/krate-soft")
driver = root / "tests/it/mac.rs"
link = root / "src/mac/link.rs"
main = root / "src/lib.rs"
files = (driver, link, main)


def instrument():
    # This standalone diagnostic exercises opens() only. Its assertions, screen,
    # callback, round-trip and wall time are unchanged. No icon or dialog tests.
    before = driver.read_text()
    begin = before.index("    // Like the platform dialog suite")
    end = before.index("    ends.run(app)", begin)
    body = """
    let user = std::thread::spawn(move || {
        let user = User { ask, hears, heard, wake };
        let _ends = Ends(&user);
        user.opens();
    });
"""
    s = before[:begin] + body + before[end:]
    s = s.replace('println!("ok: windows, pictures, input, menus, messages and accessibility on macOS");',
                  'println!("opens diagnostic completed");')
    def change(old, new):
        nonlocal s
        assert s.count(old) == 1, old
        s = s.replace(old, new)
    change("self.drawn.set(self.drawn.get() + 1);",
           'self.drawn.set(self.drawn.get() + 1); krate_soft::stamp("paint");')
    change("let begun = Instant::now();\n        while begun.elapsed()",
           'krate_soft::stamp("start"); let begun = Instant::now();\n        while begun.elapsed()')
    change("self.on_app(|app| app.window().redraw());\n            rests(2);",
           """krate_soft::stamp("post");
            self.on_app(|app| { krate_soft::stamp("request"); app.window().redraw() });
            krate_soft::stamp("reply");
            rests(2);""")
    change('println!("  {more} pictures in a second");',
           'krate_soft::stamp("end"); krate_soft::dump(); println!("  {more} pictures in a second");')
    assert 'assert!((20..=250).contains(&more), "{more}");' in s
    driver.write_text(s)
    edge = "link.setPaused(!on);"
    l = link.read_text()
    assert l.count(edge) == 1
    link.write_text(l.replace(edge, 'crate::stamp(if on { "resume" } else { "pause" }); '+edge))
    with main.open("a") as out:
        out.write("""
static REDRAW: std::sync::Mutex<Vec<(std::time::Instant, &'static str)>> = std::sync::Mutex::new(Vec::new());
pub fn stamp(event: &'static str) {
    REDRAW.lock().unwrap().push((std::time::Instant::now(), event));
}
pub fn dump() {
    let mut rows = REDRAW.lock().unwrap();
    let start = rows.iter().find(|r| r.1 == "start").unwrap().0;
    for (t, name) in rows.drain(..).filter(|r| r.0 >= start) {
        println!("timing {} {}", t.duration_since(start).as_micros(), name);
    }
}
""")


def compile_probe(out, args):
    snapshot = [(p, p.read_bytes()) for p in files]
    try:
        instrument()
        raw = subprocess.check_output(["cargo", "test", "--offline", "--locked", "-p", "krate-soft",
                                       "--test", "it", "--no-run", "--message-format=json", *args])
        exe, = [record["executable"] for record in map(json.loads, raw.splitlines())
                if record.get("executable") and record["target"]["name"] == "it"]
        shutil.copy2(exe, out)
    finally:
        for p, content in snapshot:
            p.write_bytes(content)


def trial(binary, output):
    task = subprocess.run([str(binary.resolve())], env={**os.environ, "KRATE_NATIVE_GUI": "1"},
                          capture_output=True, timeout=90, text=True)
    output.with_suffix(".log").write_text(task.stdout + task.stderr)
    edges = [[int(t), event] for _, t, event in
             (line.split() for line in task.stdout.splitlines() if line.startswith("timing "))]
    count, = [int(line.split()[0]) for line in task.stdout.splitlines() if " pictures in a second" in line]
    counts = {k: sum(1 for _, v in edges if v == k) for k in ("post", "request", "reply", "paint", "pause", "resume")}
    assert edges[0] == [0, "start"] and edges[-1][1] == "end" and edges[-1][0] >= 1000000
    assert counts["post"] == counts["request"] == counts["reply"] > 0
    assert count == counts["paint"]
    assert (task.returncode == 0) == (20 <= count <= 250)
    record = dict(executable=binary.name, returncode=task.returncode, events_us=edges, counts=counts,
                  meets_opening_threshold=task.returncode == 0)
    output.write_text(json.dumps(record)+"\n")
    print(output, counts, task.returncode, flush=True)


if __name__ == "__main__":
    if sys.argv[1] == "build":
        compile_probe(Path(sys.argv[2]), sys.argv[3:])
    elif sys.argv[1] == "run":
        trial(Path(sys.argv[2]), Path(sys.argv[3]))
    else:
        sys.exit(2)
