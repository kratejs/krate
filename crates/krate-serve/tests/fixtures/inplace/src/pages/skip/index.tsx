import { SkipIn, SkipOut } from '../../components/skip';
async function A() { await Promise.resolve(); return <><p id="gone-a">server a</p><b>more a</b></>; }
async function B() { await Promise.resolve(); return <><p id="gone-b">server b</p><b>more b</b></>; }
export default async function Page() {
  await Promise.resolve();
  return <main id="main"><SkipIn><A /></SkipIn><SkipOut><B /></SkipOut><p id="kept">kept</p></main>;
}
