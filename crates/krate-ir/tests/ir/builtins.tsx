import { Header } from "./header";
import * as UI from "@acme/ui";

export default function Page() {
  return (
    <>
      <Head><title>Hi</title><meta name="description" content="d" /></Head>
      <Header title="x"><b>kid</b></Header>
      <UI.Button size="sm">Go</UI.Button>
      <Link href="/about" prefetch={false} className="nav">About</Link>
      <Image src="/a.png" width={10} height={20} alt="A" />
      <Icon name="lucide:heart" />
      <Script src="/x.js" strategy="afterInteractive" />
      <Script>{"if (a</script>) {}"}</Script>
      <Style>{".a{}"}</Style>
      <Suspense fallback={<p>loading</p>}><p>done</p></Suspense>
      <SyntaxHighlight lang="ts">{"const a = 1 < 2;"}</SyntaxHighlight>
    </>
  );
}
