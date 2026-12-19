import { ModeProvider } from 'mode-kit';
import { Frame } from '../components/frame';
import { ModeToggle } from '../components/toggle';
const css = '@font-face{font-family:Fx;src:url(/fonts/fx.woff2) format("woff2");font-display:swap}body{margin:0;font:16px/1.4 sans-serif}#lead{font:22px/1.4 Fx,sans-serif;max-width:700px}.night{background:#111;color:#eee}';
export default async function Layout({ children }: any) {
  await Promise.resolve();
  return <ModeProvider initial="day"><style dangerouslySetInnerHTML={{ __html: css }} /><Frame>{children}<ModeToggle /></Frame></ModeProvider>;
}
