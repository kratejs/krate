// What a page hears in Chromium while an input method composes, for the test
// `a_composition_is_told_as_in_a_browser` of krate-native-renderer.
//
//   node compose.mjs <playwright's index.mjs>
import { pathToFileURL } from 'node:url';

const { chromium } = await import(pathToFileURL(process.argv[2]));
const browser = await chromium.launch();
const page = await browser.newPage();
await page.setContent(`<input id=i value=ab><textarea id=t></textarea><button id=b>b</button><script>
const heard = [];
for (const type of ['keydown', 'compositionstart', 'beforeinput', 'compositionupdate', 'input', 'compositionend', 'keyup', 'change', 'blur'])
  addEventListener(type, (e) => heard.push([type, e.data ?? e.key ?? '', e.inputType ?? '', e.isComposing ?? '', e.keyCode ?? '', e.cancelable, e.target.value].join(' ')), true);
globalThis.take = () => heard.splice(0);
</script>`);
const client = await page.context().newCDPSession(page);
const told = async (what) => console.log(`${what}\n  ${(await page.evaluate('take()')).join('\n  ')}`);
const compose = (text) => client.send('Input.imeSetComposition', { text, selectionStart: text.length, selectionEnd: text.length });
const taken = () => client.send('Input.dispatchKeyEvent', { type: 'rawKeyDown', key: 'Process', windowsVirtualKeyCode: 229 });
for (const field of ['#i', '#t']) {
  await page.focus(field);
  await page.keyboard.press('End');
  await page.evaluate('take()');
  await taken();
  await compose('に');
  await taken();
  await compose('にほ');
  await told(`${field}: two texts`);
  await client.send('Input.insertText', { text: '日本' });
  await told('the result');
  await compose('x');
  await compose('');
  await told('given up');
  await client.send('Input.insertText', { text: 'é' });
  await told('text without a composition');
  await compose('y');
  await page.evaluate('take()');
  await page.click('#b');
  await told('a click elsewhere');
}
await browser.close();
