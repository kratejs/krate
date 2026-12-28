"""Private Windows desktop. Package and drive the same note with each presentation path."""

import contextlib
import ctypes as ct
from ctypes import wintypes as win
import importlib.util
import io
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import tempfile
import time

from PIL import Image, ImageChops, ImageGrab, ImageStat
from playwright.sync_api import sync_playwright

ROOT = Path(__file__).resolve().parents[3]
# Reuse this test against an extracted core-win32-x64 package and its SDK.
OUT = Path(os.environ.get('KRATE_GPUI_EVIDENCE', ROOT / 'evidence')).resolve()
PACKAGE = os.environ.get('KRATE_GPUI_BIN')
BIN = Path(PACKAGE).resolve() if PACKAGE else ROOT / 'target/debug'
PACKAGES = Path(os.environ.get('KRATE_GPUI_PACKAGES', ROOT / 'packages')).resolve()
CONTROL = Path(os.environ.get('KRATE_GPUI_CONTROL', ROOT / 'target/debug/without-gpui.exe')).resolve()
CLI = BIN / ('krate.exe' if PACKAGE else 'krate-rs.exe')
SHELL = BIN / 'krate-shell-native.exe'
SCALES = [100, 125, 150, 200]
NOTE = 'Café 🦀 abc'


def helper(name):
    spec = importlib.util.spec_from_file_location(name, ROOT / 'scripts' / (name + '.py'))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


install = helper('native-install')
install.EVIDENCE = OUT
keys = helper('note-input-win')
keys.KEYS.update({c: ord(c.upper()) for c in 'abc1234'})
check = install.check
user = ct.WinDLL('user32', use_last_error=True)
user.SetProcessDpiAwarenessContext(ct.c_void_p(-4))
user.ClientToScreen.argtypes = [win.HWND, ct.POINTER(win.POINT)]
user.GetClientRect.argtypes = [win.HWND, ct.POINTER(win.RECT)]
user.SetWindowPos.argtypes = [win.HWND, win.HWND, ct.c_int, ct.c_int, ct.c_int, ct.c_int, win.UINT]
user.GetDpiForWindow.argtypes = [win.HWND]


def selection(root):
    app = root / 'selection'
    (app / 'dist').mkdir(parents=True)
    (app / 'dist/index.html').write_text('<h1>Preview</h1>')
    for label, chosen, expected in [
            ('unavailable', {'renderer': 'native', 'rendererWindow': 'gpui'}, None),
            ('default', {}, 'webview window=system'),
            ('native-default', {'renderer': 'native'}, 'native window=cpu'),
            ('override', {'renderer': 'native', 'rendererWindow': 'cpu'}, 'native window=gpui')]:
        (app / 'app.json').write_text(json.dumps({'appId': 'org.krate.selection', **chosen}))
        if not expected and PACKAGE and not CONTROL.is_file():
            print('Stripped shell comparison unavailable in standalone package')
            continue
        shell = SHELL if expected else CONTROL
        env = install.environment(root / label)
        if label == 'override':
            env['KRATE_NATIVE_WINDOW'] = 'gpui'
        result = subprocess.run([shell, '--dev', app], env=env, input='quit\n', timeout=120,
                                encoding='utf-8', errors='replace', capture_output=True)
        log = result.stderr + result.stdout
        (OUT / f'{label}.log').write_text(log, encoding='utf-8')
        if expected:
            check(result.returncode == 0 and 'renderer=' + expected in log, log)
        else:
            check(result.returncode != 0 and 'gpui' in log and 'cpu' in log
                  and 'native.rendererWindow' in log and 'ready' not in result.stdout, log)
        print(label, log.strip())


def build(root, backend):
    project = root / ('project-' + backend)
    shutil.copytree(ROOT / 'scripts/fixtures/installed-note', project)
    for package in ('app', 'core', 'runtime'):
        source = PACKAGES / package
        dest = project / 'node_modules/@krate' / package
        shutil.copytree(source / 'dist', dest / 'dist')
        shutil.copyfile(source / 'package.json', dest / 'package.json')
    config = project / 'krate.config.ts'
    config.write_text(config.read_text().replace('native: {', "native: { renderer: 'native', "
                      f"rendererWindow: '{backend}', scripts: {{ compile: 'never' }},")
                      .replace("'window']", "'window', 'page']"), encoding='utf-8')
    # This disposable copy reports the effective zoom and paints a unique
    # marker after the page changed so a stale desktop frame cannot pass.
    page = project / 'src/pages/index.tsx'
    text = page.read_text(encoding='utf-8')
    text = "import { setZoom } from '@krate/app/page';\n" + text
    text = text.replace('        action,', '        action, dpr: devicePixelRatio,')
    text = text.replace("if (e.key === 'Escape') quit();", """
      if (e.key === 'Escape') quit();
      if (/^[1234]$/.test(e.key)) {
        const n = Number(e.key);
        setZoom([1, 1.25, 1.5, 2][n - 1]).then(() => {
          document.getElementById('marker')!.style.backgroundColor =
            ['#290fab', '#520fab', '#7b0fab', '#a40fab'][n - 1];
          record('zoom' + n);
        });
      }""")
    text = text.replace('<h1>', '<span id="marker" style="position:fixed;left:0;top:0;width:8px;height:8px"></span><h1>')
    page.write_text(text, encoding='utf-8')
    out = root / ('out-' + backend)
    install.run(CLI, 'native', 'build', '.', '--release', '--package', '--format', 'zip',
                '--shell', SHELL, '--out', out, cwd=project, log='build-' + backend + '.log')
    report = json.loads((out / 'report.json').read_text(encoding='utf-8'))
    [target] = report['targets']
    check(target['target'] == 'windows/amd64' and report['appId'] == install.APP, report)
    [archive] = out.rglob('*.zip')
    exe = install.extract(archive, 'zip', root / ('install-' + backend))
    check(install.digest(exe) == install.digest(out / target['binary']), 'archive changed binary')
    return exe, dict(binary=install.digest(exe), zip=install.digest(archive), source=install.digest(page))


def wait(proc, check_state, label):
    end = time.monotonic() + 60
    while time.monotonic() < end and proc.poll() is None:
        value = check_state()
        if value:
            return value
        time.sleep(.05)
    raise RuntimeError(f'{label}, exit={proc.poll()}')


def capture(proc, hwnd, n, path):
    origin, rect = win.POINT(), win.RECT()
    check(user.ClientToScreen(hwnd, ct.byref(origin)) and user.GetClientRect(hwnd, ct.byref(rect)),
          'could not get the client rectangle')
    bounds = (origin.x, origin.y, origin.x + rect.right, origin.y + rect.bottom)

    previous = None

    def frame():
        nonlocal previous
        # Sample across compositor frames, including when 100% zoom is a no-op.
        check(ct.windll.dwmapi.DwmFlush() == 0, 'DWM did not flush')
        image = ImageGrab.grab(bbox=bounds).convert('RGB')
        if image.getpixel((3, 3)) != (41 * n, 15, 171):
            previous = None
            return None
        # Require both the light blue note panel and ink from the heading.
        colors = image.getcolors(maxcolors=rect.right * rect.bottom)
        counts = {color: count for count, color in colors}
        if counts.get((241, 247, 250), 0) < 1000 or counts.get((21, 49, 70), 0) < 20:
            previous = None
            return None
        # At 100% the first key can coincide with initial layout and font loading.
        # The marker alone only proves that the key handler ran.
        last, previous = previous, image
        if last is None or ImageChops.difference(last, image).getbbox():
            return None
        image.save(path)
        return image

    try:
        return wait(proc, frame, 'no rendered note at ' + str(path))
    except RuntimeError:
        ImageGrab.grab(bbox=bounds).save(path.with_suffix('.failed.png'))
        raise


def accessibility(hwnd):
    script = f"""
    $ErrorActionPreference = 'Stop'
    Add-Type -AssemblyName UIAutomationClient
    $root = [System.Windows.Automation.AutomationElement]::FromHandle([IntPtr]{hwnd})
    $end = [datetime]::UtcNow.AddSeconds(60)
    do {{
      $nodes = $root.FindAll([System.Windows.Automation.TreeScope]::Descendants,
        [System.Windows.Automation.Condition]::TrueCondition)
      $tree = @($nodes | ForEach-Object {{
        [pscustomobject]@{{name=$_.Current.Name; role=$_.Current.ControlType.ProgrammaticName
                           focused=$_.Current.HasKeyboardFocus}}
      }})
      if (($tree.name -contains 'Note') -and ($tree.name -contains 'Save')) {{ break }}
      Start-Sleep -Milliseconds 100
    }} until ([datetime]::UtcNow -ge $end)
    ConvertTo-Json -InputObject $tree -Compress
    """
    return json.loads(install.run('powershell.exe', '-NoProfile', '-NonInteractive', '-Command', script))


def run(exe, backend, home, env, phase, row):
    label = f'{backend}-{phase}'
    log = OUT / (label + '.log')
    note = home / install.APP / 'note.txt'
    observation = note.with_name('page.json')
    observation.unlink(missing_ok=True)
    row.update(steps=[], frames=[])
    with log.open('wb') as output, subprocess.Popen(
            [exe], env=env, cwd=home, stdout=output, stderr=subprocess.STDOUT) as proc:
        def read(expected):
            def current():
                try:
                    state = json.loads(observation.read_text(encoding='utf-8'))
                except (OSError, json.JSONDecodeError):
                    return None
                return state if state['action'] == expected else None
            state = wait(proc, current, f'{label} {expected}')
            check(not state['errors'] and 'KrateNative/' in state['agent'], state)
            row['steps'].append(state)
            return state

        def press(key):
            for event in ('keydown', 'keyup'):
                keys.main(proc.pid, str(hwnd), event, key)

        try:
            initial = read('loaded')
            with contextlib.redirect_stdout(io.StringIO()) as handle:
                keys.main(proc.pid)
            hwnd = int(handle.getvalue())
            check(user.SetWindowPos(hwnd, -1, 50, 50, 0, 0, 1 | 0x40), 'position failed')
            row['display_scale'] = user.GetDpiForWindow(hwnd) / 96
            if phase == 'edit':
                check(not initial['displayed'], initial)
                press('Tab')
                check(read('Tab')['focus'] == 'text', 'Tab missed editor')
                row['uia'] = accessibility(hwnd)
                for key in ['ArrowRight', 'a', 'b', 'c']:
                    press(key)
                    state = read(key)
                check(state['value'] == NOTE, state)
                press('Tab')
                check(read('Tab')['focus'] == 'save', 'Tab missed Save')
                press('Enter')
                check(read('saved')['displayed'] == NOTE, 'save failed')
            else:
                check(initial['displayed'] == NOTE, initial)
                for n, scale in enumerate(SCALES, 1):
                    press(str(n))
                    state = read('zoom' + str(n))
                    check(abs(state['dpr'] - row['display_scale'] * scale / 100) < .01, state)
                    path = OUT / f'{backend}-{scale}.png'
                    image = capture(proc, hwnd, n, path)
                    row['frames'].append(dict(simulated_page_zoom=scale, dpr=state['dpr'],
                                              size=image.size, sha256=install.digest(path)))
            check(note.read_bytes() == NOTE.encode(), 'saved bytes differ')
            # Fixed observation interval for idle memory, never a readiness condition.
            try:
                proc.wait(timeout=5)
                raise RuntimeError('unexpected exit during idle')
            except subprocess.TimeoutExpired:
                pass
            row['idle_working_set_bytes'] = int(install.run('powershell.exe', '-NoProfile', '-Command',
                                               f'(Get-Process -Id {proc.pid}).WorkingSet64'))
            press('Escape')
            row['exit'] = proc.wait(timeout=60)
            check(row['exit'] == 0, label + ' failed to quit')
        finally:
            if proc.poll() is None:
                proc.kill()
    trace = log.read_text(encoding='utf-8', errors='replace')
    check(f'renderer=native window={backend}' in trace and 'panicked at' not in trace, trace)
    row['submit_us'] = list(map(int, re.findall(f'presented window={backend} submit_us=([0-9]+)', trace)))
    check(row['submit_us'], 'no successful presentation')
    if backend == 'gpui':
        row['adapter'] = next(line for line in trace.splitlines() if 'gpui d3d11 adapter=' in line)
        row['physical_gpu'] = 'unverified on hosted Windows'
        if 'Microsoft Basic Render Driver' in row['adapter'] or 'software=true' in row['adapter']:
            row['physical_gpu'] = 'unverified, software adapter'
    print(label, 'submit_us', row['submit_us'], 'idle', row['idle_working_set_bytes'])


def difference(a, b):
    check(a.size == b.size, f'frame sizes differ: {a.size} and {b.size}')
    diff = ImageChops.difference(a, b)
    red, green, blue = diff.split()
    peak = ImageChops.lighter(red, ImageChops.lighter(green, blue))
    histogram = peak.histogram()
    changed = sum(histogram[1:])
    return dict(changed_pixels=changed, mean_absolute_rgb=ImageStat.Stat(diff).mean,
                bounds=peak.getbbox(), max_channel_delta=peak.getextrema()[1],
                pixels_over_8=sum(histogram[9:]), pixels_over_32=sum(histogram[33:]),
                large_delta_share=sum(histogram[33:]) / (a.width * a.height))


def check_chromium(metrics):
    # Allow text antialiasing and native control differences. A shared layout
    # regression must still fail even when both native backends agree.
    cpu, gpu = metrics['cpu_chromium'], metrics['gpui_chromium']
    # 520 x 320 at 96 DPI, Chromium 145. Allow roughly two percentage
    # points and three channel levels above the observed per-zoom errors.
    limits = {100: (.055, 7.5), 125: (.095, 12.5), 150: (.085, 12), 200: (.035, 5.5)}
    share, mean = limits[metrics['simulated_page_zoom']]
    for sample in (cpu, gpu):
        check(sample['large_delta_share'] <= share and max(sample['mean_absolute_rgb']) <= mean,
              f'large Chromium mismatch: {metrics}')
    check(gpu['large_delta_share'] <= cpu['large_delta_share'] + .005,
          f'GPUI exceeds CPU Chromium mismatch by over 0.5 percentage points: {metrics}')


def compare(report):
    with sync_playwright() as pw:
        browser = pw.chromium.launch()
        report['chromium'] = browser.version
        for n, scale in enumerate(SCALES):
            cpu, gpu = [Image.open(OUT / f'{backend}-{scale}.png') for backend in ('cpu', 'gpui')]
            state = report['cpu']['reopen']['steps'][n + 1]
            check(state['dom'] == report['gpui']['reopen']['steps'][n + 1]['dom'], 'different DOM')
            page = browser.new_page(viewport=dict(width=cpu.width, height=cpu.height))
            page.set_content('<!doctype html>' + state['dom'])
            page.locator('#text').fill(state['value'])
            page.evaluate('scale => { document.activeElement.blur(); document.documentElement.style.zoom = scale; }',
                          str(state['dpr']))
            path = OUT / f'chromium-{scale}.png'
            page.screenshot(path=path)
            page.close()
            chrome = Image.open(path).convert('RGB')
            metrics = dict(simulated_page_zoom=scale, gpui_cpu=difference(gpu, cpu),
                           gpui_chromium=difference(gpu, chrome), cpu_chromium=difference(cpu, chrome))
            ImageChops.difference(gpu, cpu).save(OUT / f'gpui-cpu-diff-{scale}.png')
            print(metrics)
            report['comparisons'].append(metrics)
        browser.close()
    for metrics in report['comparisons']:
        check_chromium(metrics)
    check(all(max(m['gpui_cpu']['mean_absolute_rgb']) < 1 for m in report['comparisons']),
          'GPUI differs from CPU, inspect the captured frames')


def main():
    OUT.mkdir(exist_ok=True, parents=True)
    report = dict(sha=os.environ.get('KRATE_GPUI_SHA') or os.environ['GITHUB_SHA'],
                  os=platform.platform(), cli=install.digest(CLI),
                  stripped_control=install.digest(CONTROL) if CONTROL.is_file() else 'unavailable',
                  binary_source='supplied platform package' if PACKAGE else 'dev-profile Rust build',
                  shell=install.digest(SHELL), comparisons=[],
                  scope='Unsigned ZIP. Windows desktop client capture. '
                        'Page zoom versus Chromium CSS zoom of the same DOM. Submission latency '
                        'includes GPUI upload and draw or CPU copy, excludes scanout. '
                        'No physical DPI switch, IME candidate UI or screen reader speech test.')
    try:
        with tempfile.TemporaryDirectory() as temp:
            # Windows TEMP can contain an 8.3 alias. The extraction check
            # compares a resolved executable with its parent directory.
            root = Path(temp).resolve()
            selection(root)
            failures = []
            for backend in ['cpu', 'gpui']:
                try:
                    exe, row = build(root, backend)
                    report[backend] = row
                    home = root / ('profile-' + backend)
                    env = install.environment(home)
                    env['KRATE_PRESENT_TRACE'] = '1'
                    for phase in ('edit', 'reopen'):
                        row[phase] = {}
                        run(exe, backend, home, env, phase, row[phase])
                except Exception as exc:
                    report.setdefault(backend, {})['failure'] = str(exc)
                    failures.append(exc)
            if failures:
                raise ExceptionGroup('note package checks', failures)
            check(report['cpu']['source'] == report['gpui']['source'], 'fixture drift')
            compare(report)
            for backend in ['cpu', 'gpui']:
                tree = report[backend]['edit']['uia']
                for role, name in [('ControlType.Edit', 'Note'), ('ControlType.Button', 'Save')]:
                    check(any(node['name'] == name and node['role'] == role for node in tree), tree)
    finally:
        (OUT / 'results.json').write_text(json.dumps(report, indent=2), encoding='utf-8')


if __name__ == '__main__':
    main()
